//! Publishes a scrolling rainbow over Syphon, to test without video software.
//!
//! cargo run --release -p craptrix-source --example syphon_sender [WIDTH HEIGHT [NAME]]

#[cfg(target_os = "macos")]
#[path = "../tests/support/mod.rs"]
mod support;

#[cfg(target_os = "macos")]
fn main() {
    use std::time::{Duration, Instant};

    use craptrix_core::Rgba8Image;
    use craptrix_source::syphon::run_main_loop;

    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let number = |i: usize, usual: u32| {
        let given = arguments.get(i);
        given.map_or(usual, |a| a.parse().expect("a width and a height"))
    };
    let (width, height) = (number(0, 1280), number(1, 720));
    let name = arguments.get(2).map_or("Craptrix Test", String::as_str);
    // Drawing this for every frame would be too slow at large sizes, but it
    // goes all the way around, so moving it along looks the same.
    let still = Rgba8Image::rainbow(width, height, 0.0);
    let mut image = still.clone();
    let row = width as usize * 4;
    let sender = support::Sender::new(name, width, height);
    println!("Publishing \"{name}\" at {width}x{height}, 60 fps. Ctrl-C to stop.");
    let started = Instant::now();
    for frame in 1..=u32::MAX {
        // Once around every 8 seconds.
        let turn = (started.elapsed().as_secs_f32() / 8.0).fract();
        let gone = (turn * width as f32) as usize * 4;
        let rows = image.data.chunks_exact_mut(row);
        for (to, from) in rows.zip(still.data.chunks_exact(row)) {
            to[..row - gone].copy_from_slice(&from[gone..]);
            to[row - gone..].copy_from_slice(&from[..gone]);
        }
        sender.publish(&image);
        let next = started + Duration::from_secs_f64(frame as f64 / 60.0);
        run_main_loop(next.saturating_duration_since(Instant::now()));
        if frame.is_multiple_of(600) {
            let rate = frame as f64 / started.elapsed().as_secs_f64();
            println!("{rate:.1} fps");
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("Syphon is only available on macOS.");
}
