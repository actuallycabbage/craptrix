//! Times what the engine does for every frame, on frames from a sender.
//!
//! cargo run --release -p craptrix-source --example bench PROJECT SENDER [ndi]

#[cfg(target_os = "macos")]
fn main() {
    use std::{path::PathBuf, sync::mpsc, thread, time::Duration};

    use craptrix_source::syphon::run_main_loop;

    let mut arguments = std::env::args().skip(1);
    let project = PathBuf::from(arguments.next().expect("a project"));
    let sender = arguments.next().expect("the name of a sender");
    let ndi = arguments.next().is_some_and(|kind| kind == "ndi");
    let (done, finished) = mpsc::channel::<()>();
    let work = thread::spawn(move || {
        let _done = done;
        bench::run(&project, &sender, ndi);
    });
    // Syphon needs the main thread's event loop.
    while finished.try_recv() == Err(mpsc::TryRecvError::Empty) {
        run_main_loop(Duration::from_millis(50));
    }
    work.join().unwrap();
}

#[cfg(target_os = "macos")]
mod bench {
    use std::{
        path::Path,
        thread,
        time::{Duration, Instant},
    };

    use craptrix_core::{Rgba8Image, patch::compile, project::Project};
    use craptrix_gpu::{GpuContext, Ingest, InputOptions, PreviewRenderer, Sampler, ZoneDraw};
    use craptrix_source::{FrameState, NdiSource, VideoSource, syphon::SyphonSource};

    const TICKS: u32 = 800;
    const WARM_UP: u32 = 80;

    fn report(what: &str, mut times: Vec<Duration>) {
        times.sort_unstable();
        let at = |part: f64| {
            let i = ((times.len() - 1) as f64 * part) as usize;
            times[i].as_secs_f64() * 1000.0
        };
        println!(
            "{what:<34} median {:6.2}  99% {:6.2}  worst {:6.2} ms  ({} frames)",
            at(0.5),
            at(0.99),
            at(1.0),
            times.len()
        );
    }

    pub fn run(project: &Path, sender: &str, ndi: bool) {
        let project = Project::load(project).1.unwrap();
        let patch = compile(&project).unwrap();
        let gpu = GpuContext::headless().unwrap();
        let ingest = Ingest::new(&gpu);
        let mut sampler = Sampler::new(&gpu);
        sampler.set_pixels(1, &patch.pixels).unwrap();
        let wanted = Some(sender.to_owned());
        let mut video: Box<dyn VideoSource> = if ndi {
            Box::new(NdiSource::new(&gpu, wanted))
        } else {
            Box::new(SyphonSource::new(&gpu, wanted, InputOptions::default()))
        };
        while video.update(&ingest).unwrap() != FrameState::New {
            thread::sleep(Duration::from_millis(10));
        }
        let (width, height) = video.texture().unwrap().size();
        println!(
            "{width}x{height}, {} pixels at {} fps",
            patch.pixels.len(),
            project.fps
        );

        let wait = |gpu: &GpuContext| {
            let everything = wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            };
            gpu.device.poll(everything).unwrap();
        };
        let period = Duration::from_secs_f64(1.0 / project.fps);
        let mut preview = PreviewRenderer::new(&gpu);
        // As `run` does it, as `edit` does it, and with each half waited for,
        // which shows where the time goes but adds a little.
        for (mode, split, with_preview) in [
            ("whole frame", false, false),
            ("whole frame, with editor preview", false, true),
            ("split", true, false),
        ] {
            let (mut whole, mut first, mut second) = (Vec::new(), Vec::new(), Vec::new());
            let started = Instant::now();
            for tick in 0..TICKS {
                let next = started + period * tick;
                thread::sleep(next.saturating_duration_since(Instant::now()));
                let start = Instant::now();
                if with_preview {
                    preview.finished().unwrap();
                }
                if video.update(&ingest).unwrap() != FrameState::New {
                    continue;
                }
                let texture = video.texture().unwrap();
                if with_preview {
                    preview.render(texture);
                }
                if split {
                    wait(&gpu);
                }
                let middle = Instant::now();
                let zones: Vec<ZoneDraw> = patch
                    .zones
                    .iter()
                    .map(|(_, zone)| ZoneDraw {
                        zone,
                        source: texture,
                    })
                    .collect();
                sampler.submit(&zones).unwrap();
                let sampled = sampler.wait_latest().unwrap().unwrap();
                patch.pack(&sampled.colors);
                if tick >= WARM_UP {
                    whole.push(start.elapsed());
                    first.push(middle - start);
                    second.push(middle.elapsed());
                }
            }
            if split {
                report("  taking in the frame, and mips", first);
                report("  sampling, reading back, packing", second);
            } else {
                report(mode, whole);
            }
        }

        // Without waiting for the next tick or for Syphon.
        let input = gpu
            .upload(&Rgba8Image::rainbow(width, height, 0.3))
            .unwrap();
        let target = ingest.create_target(width, height).unwrap();
        let (_, zone) = &patch.zones[0];
        let started = Instant::now();
        let mut frames = 0;
        while started.elapsed() < Duration::from_secs(4) {
            ingest
                .run(&input, InputOptions::default(), &target)
                .unwrap();
            let source = &target;
            sampler.submit(&[ZoneDraw { zone, source }]).unwrap();
            patch.pack(&sampler.wait_latest().unwrap().unwrap().colors);
            frames += 1;
        }
        let each = started.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        println!("flat out: {each:.2} ms a frame, {:.0} fps", 1000.0 / each);
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Syphon is only available on macOS.");
}
