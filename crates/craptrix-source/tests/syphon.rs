//! Receives real Syphon frames from a separate process: this binary, started
//! again as a sender. Needs a GPU and a logged-in desktop session.

#[cfg(target_os = "macos")]
mod support;

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--sender") => macos::sender(&args[1..]),
        // Test runners probe binaries with --list; there is nothing to list.
        Some("--list") => {}
        _ => macos::receives_resizes_and_reconnects(),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
mod macos {
    use std::{
        io::Read,
        process::{Child, Command, Stdio},
        sync::atomic::{AtomicBool, Ordering},
        time::{Duration, Instant},
    };

    use craptrix_core::{Pixel, Rgba8Image, Zone};
    use craptrix_gpu::{GpuContext, Ingest, InputOptions, Sampler, ZoneDraw};
    use craptrix_source::{
        FrameState, VideoSource,
        syphon::{SyphonSource, run_main_loop, servers},
    };
    use glam::{Vec2, Vec3};

    use super::support::Sender;

    const RED: [u8; 3] = [255, 0, 0];
    const GREEN: [u8; 3] = [0, 255, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255, 255, 255];

    /// Top left, top right, bottom left, bottom right.
    type Quadrants = [[u8; 3]; 4];
    const FIRST: Quadrants = [RED, GREEN, BLUE, WHITE];
    const SECOND: Quadrants = [WHITE, BLUE, GREEN, RED];

    pub fn sender(args: &[String]) {
        let name = &args[0];
        let (width, height) = (args[1].parse().unwrap(), args[2].parse().unwrap());
        let colors = if args[3] == "first" { FIRST } else { SECOND };
        let image = Rgba8Image::from_fn(width, height, |x, y| {
            colors[(y >= height / 2) as usize * 2 + (x >= width / 2) as usize]
        });
        // Quit cleanly once our standard input closes.
        static QUIT: AtomicBool = AtomicBool::new(false);
        std::thread::spawn(|| {
            let _ = std::io::stdin().read_to_end(&mut Vec::new());
            QUIT.store(true, Ordering::Relaxed);
        });
        let sender = Sender::new(name, width, height);
        while !QUIT.load(Ordering::Relaxed) {
            sender.publish(&image);
            run_main_loop(Duration::from_millis(16));
        }
    }

    /// Kills the sender outright, as a crash would, including on test failure.
    struct Process(Child);

    impl Process {
        fn start(name: &str, width: u32, height: u32, colors: &str) -> Self {
            let child = Command::new(std::env::current_exe().unwrap())
                .args(["--sender", name])
                .args([width.to_string(), height.to_string()])
                .arg(colors)
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            Self(child)
        }

        fn quit(mut self) {
            drop(self.0.stdin.take());
            assert!(self.0.wait().unwrap().success());
        }
    }

    impl Drop for Process {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn wait_for(
        what: &str,
        source: &mut SyphonSource,
        ingest: &Ingest,
        done: impl Fn(FrameState, &SyphonSource) -> bool,
    ) {
        let start = Instant::now();
        loop {
            let state = source.update(ingest).unwrap();
            if done(state, source) {
                println!("{what}: {:?}", start.elapsed());
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "timed out: {what} (state {state:?}, servers {:?})",
                servers()
            );
            run_main_loop(Duration::from_millis(10));
        }
    }

    fn check(source: &SyphonSource, sampler: &mut Sampler, expected: Quadrants) {
        let zone = Zone::front_facing(Vec3::ZERO, Vec2::splat(2.0));
        let draws = [ZoneDraw {
            zone: &zone,
            source: source.texture().unwrap(),
        }];
        sampler.submit(&draws).unwrap();
        let colors = sampler.wait_latest().unwrap().unwrap().colors;
        let got = colors
            .iter()
            .map(|c| [c[0], c[1], c[2]].map(|v| (v * 255.0).round() as u8));
        assert!(
            got.clone().eq(expected),
            "wrong colours or orientation: {:?}",
            got.collect::<Vec<_>>()
        );
    }

    pub fn receives_resizes_and_reconnects() {
        let gpu = GpuContext::headless().expect("this test needs a GPU");
        let ingest = Ingest::new(&gpu);
        let mut sampler = Sampler::new(&gpu);
        let quadrants = [(-0.5, 0.5), (0.5, 0.5), (-0.5, -0.5), (0.5, -0.5)];
        let pixels = quadrants
            .map(|(x, z)| Pixel::front_facing(Vec3::new(x, 0.0, z), Vec2::splat(0.5), 0.0));
        sampler.set_pixels(0, &pixels).unwrap();

        let name = format!("craptrix-test-{}", std::process::id());
        let mut source = SyphonSource::new(&gpu, Some(name.clone()), InputOptions::default());
        assert_eq!(source.update(&ingest).unwrap(), FrameState::Disconnected);
        assert!(source.texture().is_none());

        let process = Process::start(&name, 640, 360, "first");
        wait_for("connected", &mut source, &ingest, |s, _| {
            s == FrameState::New
        });
        assert_eq!(source.texture().unwrap().size(), (640, 360));
        check(&source, &mut sampler, FIRST);

        // Long enough to expose surfaces being recycled or leaked.
        let mut frames = 0;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(2) {
            if source.update(&ingest).unwrap() == FrameState::New {
                frames += 1;
                check(&source, &mut sampler, FIRST);
            }
            run_main_loop(Duration::from_millis(4));
        }
        println!("received {frames} frames in 2 s");
        assert!(frames > 60, "only {frames} frames");

        drop(process);
        // The sender died without saying goodbye, so nothing may announce it.
        // Either way, the last frame has to stay usable.
        run_main_loop(Duration::from_millis(500));
        println!("after the crash: {:?}", source.update(&ingest).unwrap());
        check(&source, &mut sampler, FIRST);

        let process = Process::start(&name, 801, 455, "second");
        wait_for("reconnected", &mut source, &ingest, |s, source| {
            s == FrameState::New && source.texture().unwrap().size() == (801, 455)
        });
        check(&source, &mut sampler, SECOND);

        process.quit();
        wait_for("noticed a clean quit", &mut source, &ingest, |s, _| {
            s == FrameState::Disconnected
        });
        check(&source, &mut sampler, SECOND);
        println!("ok");
    }
}
