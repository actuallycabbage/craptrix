//! The frame loop: video in, colours out, on a steady clock.
//!
//! Two threads share one clock. The engine starts each frame on the tick, and
//! the output thread sends whatever is ready `send_delay` later. A frame that
//! takes too long is replaced by a repeat of the last one, so a busy GPU never
//! makes the output uneven.

use std::{
    collections::BTreeMap,
    ops::Range,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc::Receiver,
    },
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use craptrix_core::{patch::Patch, project::Source};
use craptrix_gpu::{GpuContext, Ingest, Preview, PreviewRenderer, Sampler, ZoneDraw};
use craptrix_source::{FrameState, NdiSource, PatternSource, VideoSource};

use crate::{
    clock::{Ticker, make_thread_realtime},
    output::{self, Frame},
    show::Show,
};

/// Frames normally take 1 to 3 ms, so this absorbs most hiccups. The cost is
/// that the lights run this far behind the tick.
const MAX_SEND_DELAY: Duration = Duration::from_millis(10);
const FLASHES_PER_SECOND: f32 = 2.0;

/// Where the engine, the output thread and any user interface meet. Every
/// lock is held only long enough to swap or copy a value.
pub struct Shared {
    pub frame: Mutex<Frame>,
    /// Why output isn't getting through, if it isn't.
    pub problem: Mutex<Option<String>>,
    pub sent: AtomicU32,
    /// Pixels to flash over the video, to find a fixture in the room.
    pub identify: Mutex<Vec<Range<u32>>>,
    pub status: Mutex<Status>,
    /// Each source as last seen. Only kept up if `want_previews` is set.
    pub previews: Mutex<BTreeMap<String, Preview>>,
    pub want_previews: bool,
}

/// The status of a source that works.
pub const CONNECTED: &str = "connected";

#[derive(Clone, Default)]
pub struct Status {
    pub sources: BTreeMap<String, String>,
    /// The last performance summary.
    pub performance: String,
}

impl Shared {
    pub fn new(show: &Show, want_previews: bool) -> Self {
        Self {
            frame: Mutex::new(Frame::black(&show.patch)),
            problem: Mutex::new(None),
            sent: AtomicU32::new(0),
            identify: Mutex::new(Vec::new()),
            status: Mutex::new(Status::default()),
            previews: Mutex::new(BTreeMap::new()),
            want_previews,
        }
    }
}

/// The data is replaced whole, so it is sound even if a holder panicked.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub fn run(
    gpu: &GpuContext,
    show: Show,
    inbox: &Receiver<Show>,
    shared: &Shared,
    stop: &AtomicBool,
) -> Result<()> {
    let period = Duration::from_secs_f64(1.0 / show.fps);
    let send_delay = MAX_SEND_DELAY.min(period / 2);
    let start = Instant::now() + period;
    let finished = AtomicBool::new(false);
    thread::scope(|scope| {
        let output = thread::Builder::new()
            .name("output".into())
            .spawn_scoped(scope, || {
                let ticker = Ticker::new(start + send_delay, period);
                output::run(shared, ticker, period, &finished);
            })?;
        make_thread_realtime(period);
        let result = Engine::new(gpu, show, shared).and_then(|mut engine| {
            let mut ticker = Ticker::new(start, period);
            let mut report = Report::new(send_delay);
            while !stop.load(Ordering::Relaxed) {
                let due = ticker.wait();
                let update = inbox.try_iter().last();
                let new_video = engine.tick(update)?;
                report.tick(new_video, due.elapsed(), shared);
                engine.render_previews();
            }
            Ok(())
        });
        // Even after an error, the output thread still turns the lights off.
        finished.store(true, Ordering::Relaxed);
        if output.join().is_ok() {
            println!("Stopped, lights out.");
        }
        result
    })
}

struct Engine<'a> {
    gpu: &'a GpuContext,
    ingest: Ingest,
    sampler: Sampler,
    sources: BTreeMap<String, OpenSource>,
    patch: Arc<Patch>,
    generation: u64,
    shared: &'a Shared,
    started: Instant,
    was_identifying: bool,
}

struct OpenSource {
    spec: Source,
    video: Box<dyn VideoSource>,
    status: String,
    preview: Option<PreviewRenderer>,
    /// There is video that the preview doesn't show yet.
    preview_due: bool,
}

impl<'a> Engine<'a> {
    fn new(gpu: &'a GpuContext, show: Show, shared: &'a Shared) -> Result<Self> {
        let mut engine = Self {
            gpu,
            ingest: Ingest::new(gpu),
            sampler: Sampler::new(gpu),
            sources: BTreeMap::new(),
            patch: show.patch.clone(),
            generation: 0,
            shared,
            started: Instant::now(),
            was_identifying: false,
        };
        engine.install(show)?;
        Ok(engine)
    }

    fn install(&mut self, show: Show) -> Result<()> {
        // Sources that haven't changed stay connected.
        let mut old = std::mem::take(&mut self.sources);
        for (name, spec) in show.sources {
            let source = match old.remove(&name) {
                Some(open) if open.spec == spec => open,
                _ => OpenSource {
                    video: open_source(self.gpu, &spec),
                    spec,
                    status: String::new(),
                    preview_due: false,
                    preview: self
                        .shared
                        .want_previews
                        .then(|| PreviewRenderer::new(self.gpu)),
                },
            };
            self.sources.insert(name, source);
        }
        // Forget everything about sources that are gone.
        let current = |name: &String| self.sources.contains_key(name);
        lock(&self.shared.previews).retain(|name, _| current(name));
        lock(&self.shared.status)
            .sources
            .retain(|name, _| current(name));
        self.generation += 1;
        self.sampler
            .set_pixels(self.generation, &show.patch.pixels)?;
        self.patch = show.patch;
        Ok(())
    }

    /// Returns whether any source had a new frame.
    fn tick(&mut self, update: Option<Show>) -> Result<bool> {
        let repatched = update.is_some();
        if let Some(show) = update {
            self.install(show)?;
        }
        let mut new_video = false;
        for (name, source) in &mut self.sources {
            if let Some(preview) = &mut source.preview
                && let Some(finished) = preview.finished()?
            {
                lock(&self.shared.previews).insert(name.clone(), finished);
            }
            // One bad source shouldn't take the rest of the show down.
            let status = match source.video.update(&self.ingest) {
                Ok(state) => {
                    if state == FrameState::New {
                        new_video = true;
                        source.preview_due = true;
                    }
                    match state {
                        FrameState::Disconnected => "waiting for video".into(),
                        _ => CONNECTED.into(),
                    }
                }
                Err(e) => e.to_string(),
            };
            if status != source.status {
                println!("Source {name}: {status}");
                lock(&self.shared.status)
                    .sources
                    .insert(name.clone(), status.clone());
                source.status = status;
            }
        }
        // If a sender disappears, its fixtures hold their last look.
        let identifying = !lock(&self.shared.identify).is_empty();
        if new_video || repatched || identifying || self.was_identifying {
            self.sample()?;
        }
        self.was_identifying = identifying;
        Ok(new_video)
    }

    /// For the editor only, so it comes after the lights.
    fn render_previews(&mut self) {
        for source in self.sources.values_mut() {
            if std::mem::take(&mut source.preview_due)
                && let (Some(preview), Some(texture)) =
                    (&mut source.preview, source.video.texture())
            {
                preview.render(texture);
            }
        }
    }

    fn sample(&mut self) -> Result<()> {
        if self.patch.pixels.is_empty() {
            *lock(&self.shared.frame) = Frame::black(&self.patch);
            return Ok(());
        }
        let draws: Vec<ZoneDraw> = self
            .patch
            .zones
            .iter()
            .filter_map(|(source, zone)| {
                let source = self.sources.get(source)?.video.texture()?;
                Some(ZoneDraw { zone, source })
            })
            .collect();
        self.sampler.submit(&draws)?;
        // Colours only make sense with the patch they were sampled for.
        if let Some(sampled) = self.sampler.wait_latest()?
            && sampled.generation == self.generation
        {
            let mut colors = sampled.colors;
            self.flash_identified(&mut colors);
            let frame = Frame::new(&self.patch, colors);
            *lock(&self.shared.frame) = frame;
        }
        Ok(())
    }

    fn flash_identified(&self, colors: &mut [[f32; 4]]) {
        let on = (self.started.elapsed().as_secs_f32() * FLASHES_PER_SECOND).fract() < 0.5;
        let color = if on { [1.0; 4] } else { [0.0, 0.0, 0.0, 1.0] };
        for range in lock(&self.shared.identify).iter() {
            // The list may be for a patch that is just about to arrive.
            if let Some(pixels) = colors.get_mut(range.start as usize..range.end as usize) {
                pixels.fill(color);
            }
        }
    }
}

fn open_source(gpu: &GpuContext, spec: &Source) -> Box<dyn VideoSource> {
    match spec {
        Source::Pattern { look } => Box::new(PatternSource::new(gpu, *look)),
        Source::Ndi { name } => Box::new(NdiSource::new(gpu, name.clone())),
        #[cfg(target_os = "macos")]
        Source::Syphon { name, flip } => Box::new(craptrix_source::syphon::SyphonSource::new(
            gpu,
            name.clone(),
            craptrix_gpu::InputOptions {
                flip_y: *flip,
                ..Default::default()
            },
        )),
        #[cfg(not(target_os = "macos"))]
        Source::Syphon { .. } => Box::new(PatternSource::new(gpu, Default::default())),
    }
}

/// Prints output problems as they come and go, and a summary now and then.
struct Report {
    since: Instant,
    new_frames: u32,
    late: u32,
    slowest: Duration,
    deadline: Duration,
    problem: Option<String>,
}

impl Report {
    const INTERVAL: Duration = Duration::from_secs(5);

    fn new(deadline: Duration) -> Self {
        Self {
            since: Instant::now(),
            new_frames: 0,
            late: 0,
            slowest: Duration::ZERO,
            deadline,
            problem: None,
        }
    }

    fn tick(&mut self, new_video: bool, took: Duration, shared: &Shared) {
        let problem = lock(&shared.problem).clone();
        if problem != self.problem {
            match &problem {
                Some(message) => eprintln!("Output problem: {message}"),
                None => println!("Output is working again."),
            }
            self.problem = problem;
        }
        self.new_frames += new_video as u32;
        self.late += (took > self.deadline) as u32;
        self.slowest = self.slowest.max(took);
        let elapsed = self.since.elapsed();
        if elapsed >= Self::INTERVAL {
            let sent = shared.sent.swap(0, Ordering::Relaxed);
            let summary = format!(
                "{:.1} fps out, {:.1} fps new video, slowest frame {:.1} ms, {} late",
                sent as f64 / elapsed.as_secs_f64(),
                self.new_frames as f64 / elapsed.as_secs_f64(),
                self.slowest.as_secs_f64() * 1000.0,
                self.late
            );
            println!("{summary}");
            lock(&shared.status).performance = summary;
            *self = Self {
                problem: self.problem.take(),
                ..Self::new(self.deadline)
            };
        }
    }
}
