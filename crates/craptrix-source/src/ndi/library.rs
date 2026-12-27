//! The few parts of NDI's C interface that we use, as declared in the headers
//! of version 6 of its SDK. Version 5 has the same ones.

use std::{
    ffi::{CStr, c_char, c_int, c_void},
    mem::{offset_of, size_of},
    path::PathBuf,
    ptr::{null, null_mut},
    sync::{Mutex, PoisonError},
    time::Duration,
};

use craptrix_gpu::VideoFrame;
use libloading::Library;

use super::NdiError;

pub const DOWNLOAD: &str = if cfg!(target_os = "macos") {
    "http://ndi.link/NDIRedistV6Apple"
} else if cfg!(windows) {
    "http://ndi.link/NDIRedistV6"
} else {
    "https://ndi.video"
};

#[repr(C)]
pub struct Source {
    pub name: *const c_char,
    pub address: *const c_char,
}

#[repr(C)]
pub struct FindSettings {
    pub show_local: bool,
    pub groups: *const c_char,
    pub extra_addresses: *const c_char,
}

#[repr(C)]
pub struct ReceiveSettings {
    pub source: Source,
    pub color_format: c_int,
    pub bandwidth: c_int,
    pub allow_fields: bool,
    pub name: *const c_char,
}

#[repr(C)]
pub struct RawFrame {
    pub width: c_int,
    pub height: c_int,
    pub four_cc: [u8; 4],
    pub rate: [c_int; 2],
    pub aspect: f32,
    pub fields: c_int,
    pub timecode: i64,
    pub data: *mut u8,
    pub bytes_per_row: c_int,
    pub metadata: *const c_char,
    pub timestamp: i64,
}

// What a C compiler makes of the headers on every 64-bit system.
#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Source>() == 16);
    assert!(size_of::<FindSettings>() == 24);
    assert!(size_of::<ReceiveSettings>() == 40);
    assert!(offset_of!(ReceiveSettings, name) == 32);
    assert!(size_of::<RawFrame>() == 72);
    assert!(offset_of!(RawFrame, timecode) == 32);
    assert!(offset_of!(RawFrame, data) == 40);
    assert!(offset_of!(RawFrame, bytes_per_row) == 48);
    assert!(offset_of!(RawFrame, timestamp) == 64);
};

/// Not an enum, since the library may return values we don't know.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct FrameType(pub c_int);

impl FrameType {
    pub const VIDEO: Self = Self(1);
    pub const ERROR: Self = Self(4);
}

/// NDI's own conversion to RGB. Its YUV would be less to copy, but which kind
/// of YUV depends on the size of the picture and isn't fully documented.
pub const BGRX_OR_BGRA: c_int = 0;
const FULL_BANDWIDTH: c_int = 100;

/// An NDI object. Its functions may be called from any thread.
type Instance = *mut c_void;

/// The library, or something that behaves like it.
pub struct Api {
    pub find_create: unsafe extern "C" fn(*const FindSettings) -> Instance,
    pub find_sources: unsafe extern "C" fn(Instance, *mut u32) -> *const Source,
    pub receive_create: unsafe extern "C" fn(*const ReceiveSettings) -> Instance,
    pub receive_destroy: unsafe extern "C" fn(Instance),
    pub receive_capture:
        unsafe extern "C" fn(Instance, *mut RawFrame, *mut c_void, *mut c_void, u32) -> FrameType,
    pub receive_free: unsafe extern "C" fn(Instance, *const RawFrame),
    pub receive_connections: unsafe extern "C" fn(Instance) -> c_int,
    pub finder: Mutex<Finder>,
}

/// Started once and kept, as finding everyone takes a while.
pub struct Finder(pub Instance);

// SAFETY: NDI objects aren't tied to a thread. The one restriction, that lists
// of senders are read one at a time, is what the mutex around this is for.
unsafe impl Send for Finder {}

/// Finds the library, the first time that works, and keeps it for good.
pub fn load() -> Result<&'static Api, NdiError> {
    static LOADED: Mutex<Option<&'static Api>> = Mutex::new(None);
    let mut loaded = LOADED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(api) = *loaded {
        return Ok(api);
    }
    let path = places()
        .into_iter()
        .find(|path| path.is_file())
        .ok_or(NdiError::NotInstalled)?;
    let failed = |e: libloading::Error| NdiError::Load(e.to_string());
    // SAFETY: loading NDI has no requirements, and `Api` gives its functions
    // the types that the headers do. It is leaked, so they stay valid.
    let api = unsafe {
        let library = Box::leak(Box::new(Library::new(path).map_err(failed)?));
        let initialize = library
            .get::<unsafe extern "C" fn() -> bool>(b"NDIlib_initialize\0")
            .map_err(failed)?;
        if !initialize() {
            return Err(NdiError::Start("on this computer"));
        }
        macro_rules! function {
            ($name:literal) => {
                *library
                    .get(concat!($name, "\0").as_bytes())
                    .map_err(failed)?
            };
        }
        Api {
            find_create: function!("NDIlib_find_create_v2"),
            find_sources: function!("NDIlib_find_get_current_sources"),
            receive_create: function!("NDIlib_recv_create_v3"),
            receive_destroy: function!("NDIlib_recv_destroy"),
            receive_capture: function!("NDIlib_recv_capture_v3"),
            receive_free: function!("NDIlib_recv_free_video_v2"),
            receive_connections: function!("NDIlib_recv_get_no_connections"),
            finder: Mutex::new(Finder(null_mut())),
        }
    };
    Ok(*loaded.insert(Box::leak(Box::new(api))))
}

fn places() -> Vec<PathBuf> {
    let (names, folders): (&[&str], &[&str]) = if cfg!(target_os = "macos") {
        (
            &["libndi.dylib"],
            &["/usr/local/lib", "/Library/NDI SDK for Apple/lib/macOS"],
        )
    } else if cfg!(windows) {
        (&["Processing.NDI.Lib.x64.dll"], &[])
    } else {
        (
            &["libndi.so.6", "libndi.so.5"],
            &["/usr/local/lib", "/usr/lib", "/usr/lib/x86_64-linux-gnu"],
        )
    };
    // Set by NDI's installer on Windows, and by hand anywhere else.
    ["NDI_RUNTIME_DIR_V6", "NDI_RUNTIME_DIR_V5"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .chain(folders.iter().map(PathBuf::from))
        .flat_map(|folder| names.iter().map(move |name| folder.join(name)))
        .collect()
}

impl Api {
    pub fn senders(&self) -> Result<Vec<String>, NdiError> {
        let mut finder = self.finder.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: the settings outlive the call. The list and its names stay
        // valid until the next call, which the lock keeps from happening.
        unsafe {
            if finder.0.is_null() {
                finder.0 = (self.find_create)(&FindSettings {
                    show_local: true,
                    groups: null(),
                    extra_addresses: null(),
                });
                if finder.0.is_null() {
                    return Err(NdiError::Start("looking for senders"));
                }
            }
            let mut count = 0;
            let list = (self.find_sources)(finder.0, &mut count);
            if list.is_null() {
                return Ok(Vec::new());
            }
            Ok(std::slice::from_raw_parts(list, count as usize)
                .iter()
                .filter(|source| !source.name.is_null())
                .map(|source| CStr::from_ptr(source.name).to_string_lossy().into_owned())
                .collect())
        }
    }

    pub fn receive(&'static self, sender: &CStr) -> Result<Receiver, NdiError> {
        let settings = ReceiveSettings {
            source: Source {
                name: sender.as_ptr(),
                // Looked up by NDI, which also notices when it changes.
                address: null(),
            },
            color_format: BGRX_OR_BGRA,
            bandwidth: FULL_BANDWIDTH,
            allow_fields: false,
            name: c"Craptrix".as_ptr(),
        };
        // SAFETY: the settings and their strings outlive the call.
        let instance = unsafe { (self.receive_create)(&settings) };
        if instance.is_null() {
            return Err(NdiError::Start("a receiver"));
        }
        Ok(Receiver {
            api: self,
            instance,
        })
    }
}

pub struct Receiver {
    api: &'static Api,
    instance: Instance,
}

impl Receiver {
    pub fn is_connected(&self) -> bool {
        // SAFETY: the instance lives as long as we do.
        unsafe { (self.api.receive_connections)(self.instance) > 0 }
    }

    /// Waits for the next frame, of video only.
    pub fn capture(&self, timeout: Duration) -> (FrameType, Option<ReceivedFrame<'_>>) {
        let mut raw = RawFrame {
            width: 0,
            height: 0,
            four_cc: [0; 4],
            rate: [0; 2],
            aspect: 0.0,
            fields: 0,
            timecode: 0,
            data: null_mut(),
            bytes_per_row: 0,
            metadata: null(),
            timestamp: 0,
        };
        // SAFETY: the instance is alive, and sound and metadata may be null.
        let kind = unsafe {
            (self.api.receive_capture)(
                self.instance,
                &mut raw,
                null_mut(),
                null_mut(),
                timeout.as_millis() as u32,
            )
        };
        let frame = (kind == FrameType::VIDEO).then(|| ReceivedFrame {
            receiver: self,
            raw,
        });
        (kind, frame)
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        // SAFETY: frames borrow their receiver, so none are left.
        unsafe { (self.api.receive_destroy)(self.instance) }
    }
}

/// A frame that still belongs to NDI, and goes back when dropped.
pub struct ReceivedFrame<'a> {
    receiver: &'a Receiver,
    raw: RawFrame,
}

impl ReceivedFrame<'_> {
    pub fn picture(&self) -> Result<VideoFrame<'_>, String> {
        let raw = &self.raw;
        let format = match &raw.four_cc {
            b"BGRX" | b"BGRA" => wgpu::TextureFormat::Bgra8Unorm,
            b"RGBX" | b"RGBA" => wgpu::TextureFormat::Rgba8Unorm,
            other => {
                let name = String::from_utf8_lossy(other);
                return Err(format!("NDI sent an unsupported pixel format ({name})"));
            }
        };
        let bad = || "NDI sent a damaged frame".to_owned();
        let size = |n: c_int| u32::try_from(n).ok().filter(|n| *n > 0).ok_or_else(bad);
        let (width, height) = (size(raw.width)?, size(raw.height)?);
        let bytes_per_row = size(raw.bytes_per_row)?;
        if raw.data.is_null() || u64::from(bytes_per_row) < u64::from(width) * 4 {
            return Err(bad());
        }
        // The last row may stop where the picture does.
        let length = bytes_per_row as usize * (height as usize - 1) + width as usize * 4;
        // SAFETY: NDI provides this many bytes, and they stay put until the
        // frame is handed back, which needs `self` to be dropped.
        let data = unsafe { std::slice::from_raw_parts(raw.data, length) };
        Ok(VideoFrame {
            width,
            height,
            bytes_per_row,
            format,
            data,
        })
    }
}

impl Drop for ReceivedFrame<'_> {
    fn drop(&mut self) {
        // SAFETY: captured from this receiver, and handed back only once.
        unsafe { (self.receiver.api.receive_free)(self.receiver.instance, &self.raw) }
    }
}
