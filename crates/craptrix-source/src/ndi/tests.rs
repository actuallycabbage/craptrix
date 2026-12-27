//! Runs the source against a stand-in for NDI's library, which can't be
//! assumed to be installed.

use std::{
    ffi::{CStr, c_int, c_void},
    ptr::{null, null_mut},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicI32, AtomicU32},
    },
};

use craptrix_core::{Pixel, Zone};
use craptrix_gpu::{Sampler, ZoneDraw};
use glam::{Vec2, Vec3};

use super::{
    library::{BGRX_OR_BGRA, FindSettings, Finder, RawFrame, ReceiveSettings, Source},
    *,
};

const WIDTH: usize = 64;
const HEIGHT: usize = 36;
/// Wider than the picture, as NDI allows.
const BYTES_PER_ROW: usize = WIDTH * 4 + 32;

static ONLINE: AtomicBool = AtomicBool::new(false);
static RECEIVERS: AtomicI32 = AtomicI32::new(0);
static FRAMES_OUT: AtomicI32 = AtomicI32::new(0);
static MOST_FRAMES_OUT: AtomicI32 = AtomicI32::new(0);
static CAPTURED: AtomicU32 = AtomicU32::new(0);

struct List([Source; 2]);
// SAFETY: it points at constants.
unsafe impl Sync for List {}
static SOURCES: List = List([
    Source {
        name: c"STUDIO (Camera)".as_ptr(),
        address: null(),
    },
    Source {
        name: c"LAPTOP (Arena)".as_ptr(),
        address: null(),
    },
]);

unsafe extern "C" fn find_create(settings: *const FindSettings) -> *mut c_void {
    assert!(unsafe { (*settings).show_local });
    1 as _
}

unsafe extern "C" fn find_sources(_: *mut c_void, count: *mut u32) -> *const Source {
    unsafe { *count = if ONLINE.load(Ordering::SeqCst) { 2 } else { 0 } };
    SOURCES.0.as_ptr()
}

unsafe extern "C" fn receive_create(settings: *const ReceiveSettings) -> *mut c_void {
    let settings = unsafe { &*settings };
    let name = unsafe { CStr::from_ptr(settings.source.name) };
    assert_eq!(name, c"LAPTOP (Arena)");
    assert_eq!(settings.color_format, BGRX_OR_BGRA);
    assert!(!settings.allow_fields);
    RECEIVERS.fetch_add(1, Ordering::SeqCst);
    1 as _
}

unsafe extern "C" fn receive_destroy(_: *mut c_void) {
    assert_eq!(FRAMES_OUT.load(Ordering::SeqCst), 0);
    RECEIVERS.fetch_sub(1, Ordering::SeqCst);
}

unsafe extern "C" fn capture(
    _: *mut c_void,
    frame: *mut RawFrame,
    _: *mut c_void,
    _: *mut c_void,
    timeout: u32,
) -> FrameType {
    if !ONLINE.load(Ordering::SeqCst) {
        thread::sleep(Duration::from_millis(timeout.into()));
        return FrameType(0);
    }
    thread::sleep(Duration::from_millis(5));
    // Orange, as blue, green, red. The padding is white, to be noticed.
    let mut data = vec![255u8; BYTES_PER_ROW * HEIGHT];
    for row in data.chunks_mut(BYTES_PER_ROW) {
        for texel in row[..WIDTH * 4].chunks_mut(4) {
            texel.copy_from_slice(&[0, 128, 255, 255]);
        }
    }
    unsafe {
        (*frame).width = WIDTH as c_int;
        (*frame).height = HEIGHT as c_int;
        (*frame).four_cc = *b"BGRX";
        (*frame).bytes_per_row = BYTES_PER_ROW as c_int;
        (*frame).data = Box::into_raw(data.into_boxed_slice()).cast();
    }
    let out = FRAMES_OUT.fetch_add(1, Ordering::SeqCst) + 1;
    MOST_FRAMES_OUT.fetch_max(out, Ordering::SeqCst);
    CAPTURED.fetch_add(1, Ordering::SeqCst);
    FrameType::VIDEO
}

unsafe extern "C" fn free(_: *mut c_void, frame: *const RawFrame) {
    let data = std::ptr::slice_from_raw_parts_mut(unsafe { (*frame).data }, BYTES_PER_ROW * HEIGHT);
    drop(unsafe { Box::from_raw(data) });
    FRAMES_OUT.fetch_sub(1, Ordering::SeqCst);
}

unsafe extern "C" fn connections(_: *mut c_void) -> c_int {
    ONLINE.load(Ordering::SeqCst) as c_int
}

fn stand_in() -> Result<&'static Api, NdiError> {
    static API: OnceLock<Api> = OnceLock::new();
    Ok(API.get_or_init(|| Api {
        find_create,
        find_sources,
        receive_create,
        receive_destroy,
        receive_capture: capture,
        receive_free: free,
        receive_connections: connections,
        finder: Mutex::new(Finder(null_mut())),
    }))
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(10), "no {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn follows_a_sender() {
    let gpu = GpuContext::headless().unwrap();
    let ingest = Ingest::new(&gpu);
    let mut source = NdiSource::with_library(&gpu, Some("Arena".into()), stand_in);
    assert_eq!(source.update(&ingest).unwrap(), FrameState::Disconnected);

    ONLINE.store(true, Ordering::SeqCst);
    wait_for("video", || {
        source.update(&ingest).unwrap() == FrameState::New
    });
    let texture = source.texture().unwrap();
    assert_eq!(texture.size(), (WIDTH as u32, HEIGHT as u32));

    // One pixel over the whole picture, so padding would show.
    let zone = Zone::front_facing(Vec3::ZERO, Vec2::new(16.0, 9.0));
    let pixel = Pixel {
        center: Vec3::ZERO,
        half_u: Vec3::X * 8.0,
        half_v: Vec3::Y * 4.5,
    };
    let mut sampler = Sampler::new(&gpu);
    sampler.set_pixels(1, &[pixel]).unwrap();
    sampler
        .submit(&[ZoneDraw {
            zone: &zone,
            source: texture,
        }])
        .unwrap();
    let color = sampler.wait_latest().unwrap().unwrap().colors[0];
    for (got, wanted) in color.into_iter().zip([1.0, 0.2159, 0.0, 1.0]) {
        assert!((got - wanted).abs() < 0.005, "{color:?}");
    }

    // An engine that is busy misses frames; it doesn't pile them up.
    let before = CAPTURED.load(Ordering::SeqCst);
    wait_for("frames", || CAPTURED.load(Ordering::SeqCst) > before + 20);
    assert_eq!(MOST_FRAMES_OUT.load(Ordering::SeqCst), 1);
    assert!(source.shared.inbox().spare.len() <= 3);

    // The last picture is kept while the sender is away.
    ONLINE.store(false, Ordering::SeqCst);
    wait_for("disconnection", || {
        source.update(&ingest).unwrap() == FrameState::Disconnected
    });
    assert!(source.texture().is_some());
    ONLINE.store(true, Ordering::SeqCst);
    wait_for("video again", || {
        source.update(&ingest).unwrap() == FrameState::New
    });

    drop(source);
    wait_for("clean end", || {
        FRAMES_OUT.load(Ordering::SeqCst) == 0 && RECEIVERS.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn says_when_ndi_is_missing() {
    let gpu = GpuContext::headless().unwrap();
    let ingest = Ingest::new(&gpu);
    let mut source = NdiSource::with_library(&gpu, None, || Err(NdiError::NotInstalled));
    wait_for("problem", || source.update(&ingest).is_err());
    let problem = source.update(&ingest).unwrap_err().to_string();
    assert!(problem.contains("isn't installed"), "{problem}");
}

#[test]
fn either_half_of_a_name_will_do() {
    for wanted in ["LAPTOP (Arena (2))", "LAPTOP", "Arena (2)"] {
        assert!(matches("LAPTOP (Arena (2))", wanted), "{wanted}");
    }
    assert!(!matches("LAPTOP (Arena (2))", "Arena"));
    assert!(!matches("odd name", "odd"));
}

#[test]
fn stays_out_of_the_engines_way() {
    let ms = Duration::from_millis;
    let start = Instant::now();
    let mut ticks = Ticks::default();
    assert_eq!(ticks.hold(start, ms(6)), ms(0), "not running yet");
    ticks.note(start);
    ticks.note(start + ms(25));
    let hold = |after: u64| ticks.hold(start + ms(25 + after), ms(6));
    assert_eq!(hold(0), Ticks::SETTLE);
    assert_eq!(hold(2), ms(0));
    assert_eq!(hold(18), ms(0));
    assert_eq!(hold(20), ms(5) + Ticks::SETTLE, "past the next tick");
    assert_eq!(hold(100), ms(0), "the engine has stopped");
}
