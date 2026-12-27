//! NDI® input, on any platform.
//!
//! NDI is video over the network. Its library isn't ours to ship and isn't
//! needed by anyone who doesn't use it, so it is looked for when a project
//! first asks for NDI. NDI® is a registered trademark of Vizrt NDI AB.

use std::{
    ffi::CString,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use craptrix_gpu::{GpuContext, Ingest, InputOptions, SourceTexture};

use crate::{FrameState, SourceError, VideoSource, target_for};

mod library;

use library::{Api, FrameType, Receiver};

#[derive(Clone, Debug, thiserror::Error)]
pub enum NdiError {
    #[error("NDI isn't installed. Get it from {}", library::DOWNLOAD)]
    NotInstalled,
    #[error("could not load NDI: {0}")]
    Load(String),
    #[error("NDI could not start {0}")]
    Start(&'static str),
}

const SEARCH_INTERVAL: Duration = Duration::from_millis(250);
/// How long a sender may be gone before we look for another that fits.
const LOST_TIME: Duration = Duration::from_secs(2);
/// Also how long closing a source can take, on its own thread.
const CAPTURE_TIMEOUT: Duration = Duration::from_millis(100);

/// The full names of every sender seen so far. The first call only starts
/// looking, so expect nothing for a second or two.
pub fn senders() -> Result<Vec<String>, NdiError> {
    library::load()?.senders()
}

/// Names look like `MACHINE (Sender)`. Either half will do, so that a project
/// still works when the sender moves to another computer.
fn matches(full: &str, wanted: &str) -> bool {
    let halves = full.strip_suffix(')').and_then(|n| n.split_once(" ("));
    full == wanted || halves.is_some_and(|(machine, name)| machine == wanted || name == wanted)
}

/// Follows a sender by name, reconnecting if it goes away and comes back.
///
/// A thread of its own waits for frames, prepares them on the GPU and keeps
/// only the newest. The engine just picks that up, since preparing a 4K frame
/// takes longer than it has.
pub struct NdiSource {
    shared: Arc<Shared>,
    target: Option<SourceTexture>,
}

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    inbox: Mutex<Inbox>,
}

#[derive(Default)]
struct Inbox {
    frame: Option<SourceTexture>,
    /// Textures to use again.
    spare: Vec<SourceTexture>,
    ticks: Ticks,
    connected: bool,
    problem: Option<String>,
}

/// When the engine comes by, to stay out of its way.
#[derive(Clone, Copy, Default)]
struct Ticks {
    last: Option<Instant>,
    period: Duration,
}

impl Ticks {
    /// Long enough for the engine to do its own work.
    const SETTLE: Duration = Duration::from_micros(1500);

    fn note(&mut self, now: Instant) {
        if let Some(last) = self.last {
            self.period = now - last;
        }
        self.last = Some(now);
    }

    /// How long to hold a frame back so that the GPU isn't busy with it when
    /// the engine needs it. The GPU does one thing after another, so a frame
    /// that can't be ready for the next tick would only make that tick late.
    fn hold(&self, now: Instant, preparation: Duration) -> Duration {
        let Some(last) = self.last else {
            return Duration::ZERO;
        };
        let since = now.saturating_duration_since(last);
        let settled = Self::SETTLE.min(self.period / 4);
        if since < settled {
            settled - since
        } else if since < self.period && self.period - since < preparation.min(self.period / 3) {
            self.period - since + settled
        } else {
            Duration::ZERO
        }
    }
}

/// Roughly how long the GPU takes over a frame, erring on the long side:
/// 6 ms at 4K and 2 ms at 1080p, on an M3 Pro.
fn preparation_time(width: u32, height: u32) -> Duration {
    Duration::from_micros(1000 + u64::from(width) * u64::from(height) * 6 / 10_000)
}

impl Shared {
    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl NdiSource {
    pub fn new(gpu: &GpuContext, wanted: Option<String>) -> Self {
        Self::with_library(gpu, wanted, library::load)
    }

    fn with_library(
        gpu: &GpuContext,
        wanted: Option<String>,
        load: fn() -> Result<&'static Api, NdiError>,
    ) -> Self {
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        let gpu = gpu.clone();
        thread::spawn(move || {
            while !theirs.stop.load(Ordering::Relaxed) {
                if let Err(problem) = receive(&gpu, &theirs, wanted.as_deref(), load) {
                    *theirs.inbox() = Inbox {
                        problem: Some(problem.to_string()),
                        ..Default::default()
                    };
                    // It may be installed while we run.
                    thread::sleep(LOST_TIME);
                }
            }
        });
        Self {
            shared,
            target: None,
        }
    }
}

impl Drop for NdiSource {
    fn drop(&mut self) {
        // Not waited for: the engine drops sources in the middle of a show.
        self.shared.stop.store(true, Ordering::Relaxed);
    }
}

/// Runs until told to stop, or until something fails.
fn receive(
    gpu: &GpuContext,
    shared: &Shared,
    wanted: Option<&str>,
    load: fn() -> Result<&'static Api, NdiError>,
) -> Result<(), NdiError> {
    let api = load()?;
    let mut receiver: Option<(String, Receiver)> = None;
    let ingest = Ingest::new(gpu);
    let mut upload = None;
    let mut last_seen = Instant::now();
    while !shared.stop.load(Ordering::Relaxed) {
        if receiver.is_none() || last_seen.elapsed() > LOST_TIME {
            let found = api
                .senders()?
                .into_iter()
                .find(|name| wanted.is_none_or(|wanted| matches(name, wanted)));
            // NDI reconnects to the same sender by itself.
            if let Some(name) = found
                && receiver.as_ref().is_none_or(|(old, _)| *old != name)
            {
                let address = CString::new(name.as_str())
                    .map_err(|_| NdiError::Start("a receiver with that name"))?;
                receiver = Some((name, api.receive(&address)?));
                last_seen = Instant::now();
            }
        }
        let Some((_, receiver)) = &receiver else {
            *shared.inbox() = Inbox::default();
            thread::sleep(SEARCH_INTERVAL);
            continue;
        };

        let started = Instant::now();
        let (kind, frame) = receiver.capture(CAPTURE_TIMEOUT);
        let connected = frame.is_some() || receiver.is_connected();
        if connected {
            last_seen = Instant::now();
        }
        let prepared = frame.map(|frame| {
            let picture = frame.picture()?;
            let (width, height) = (picture.width, picture.height);
            let ticks = shared.inbox().ticks;
            thread::sleep(ticks.hold(Instant::now(), preparation_time(width, height)));

            let mut target = shared.inbox().spare.pop();
            let input = gpu.upload_into(&mut upload, &picture);
            input
                .and_then(|input| {
                    let target = target_for(&mut target, &ingest, width, height)?;
                    ingest.run(input, InputOptions::default(), target)
                })
                .map_err(|e| e.to_string())?;
            Ok(target)
        });
        let mut inbox = shared.inbox();
        inbox.connected = connected;
        match prepared {
            Some(Ok(target)) => {
                let missed = std::mem::replace(&mut inbox.frame, target);
                inbox.spare.extend(missed);
                inbox.problem = None;
            }
            // Stays until a frame is fine, so it can be read.
            Some(Err(problem)) => inbox.problem = Some(problem),
            None => {}
        }
        drop(inbox);
        if kind == FrameType::ERROR {
            // Says so at once instead of using up the timeout.
            thread::sleep(CAPTURE_TIMEOUT.saturating_sub(started.elapsed()));
        }
    }
    Ok(())
}

impl VideoSource for NdiSource {
    fn update(&mut self, _: &Ingest) -> Result<FrameState, SourceError> {
        let mut inbox = self.shared.inbox();
        inbox.ticks.note(Instant::now());
        if let Some(problem) = &inbox.problem {
            return Err(SourceError::Unsupported(problem.clone()));
        }
        if let Some(frame) = inbox.frame.take() {
            // The GPU does things in the order they are asked for, so whatever
            // still reads the old one does so before it is written again.
            inbox.spare.extend(self.target.replace(frame));
            Ok(FrameState::New)
        } else if inbox.connected {
            Ok(FrameState::Unchanged)
        } else {
            Ok(FrameState::Disconnected)
        }
    }

    fn texture(&self) -> Option<&SourceTexture> {
        self.target.as_ref()
    }
}

#[cfg(test)]
mod tests;
