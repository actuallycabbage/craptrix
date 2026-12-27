//! Compares the GPU sampler with the brute-force reference, and times it.
//!
//! cargo run --release -p craptrix-gpu --example accuracy

use std::time::Instant;

use craptrix_core::{Pixel, Rgba8Image, Zone, reference};
use craptrix_gpu::{GpuContext, Ingest, Sampler, ZoneDraw};
use glam::{Vec2, Vec3};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let gpu = GpuContext::headless()?;
    println!("GPU: {:?}\n", gpu.adapter.get_info().name);
    let ingest = Ingest::new(&gpu);
    let mut sampler = Sampler::new(&gpu);
    let target = ingest.create_target(WIDTH, HEIGHT)?;
    // One metre per 100 video pixels.
    let zone = Zone::front_facing(Vec3::ZERO, Vec2::new(WIDTH as f32, HEIGHT as f32) / 100.0);
    let draw = [ZoneDraw {
        zone: &zone,
        source: &target,
    }];

    let shapes = [
        ("4x4", 4.0, 4.0),
        ("16x16", 16.0, 16.0),
        ("64x64", 64.0, 64.0),
        ("300x300", 300.0, 300.0),
        ("64x4", 64.0, 4.0),
        ("400x5", 400.0, 5.0),
        ("800x3", 800.0, 3.0),
    ];
    let images = [
        ("gradient", Rgba8Image::gradient(WIDTH, HEIGHT)),
        ("checker 40px", Rgba8Image::checker(WIDTH, HEIGHT, 40)),
        ("noise", Rgba8Image::noise(WIDTH, HEIGHT)),
    ];
    let tap_limits = [16, 64, 256];

    println!("Error against the reference, as % of full brightness: mean / worst");
    print!("{:<14}{:<9}{:>5}", "image", "shape", "angle");
    for taps in tap_limits {
        print!("{:>16}", format!("{taps} taps"));
    }
    println!();
    for (image_name, image) in &images {
        ingest.run(&gpu.upload(image)?, Default::default(), &target)?;
        let linear = image.to_linear();
        for (shape_name, w, h) in shapes {
            for degrees in [0.0f32, 45.0] {
                let pixels: Vec<Pixel> = (0..24)
                    .map(|i| {
                        let t = i as f32;
                        let center = Vec3::new((t * 2.39).sin() * 6.5, 0.0, (t * 1.71).cos() * 2.9);
                        Pixel::front_facing(center, Vec2::new(w, h) / 100.0, degrees.to_radians())
                    })
                    .collect();
                let expected: Vec<_> = pixels
                    .iter()
                    .map(|p| reference::average(&linear, &zone, p))
                    .collect();
                sampler.set_pixels(0, &pixels)?;
                print!("{image_name:<14}{shape_name:<9}{degrees:>5}");
                for max_taps in tap_limits {
                    sampler.max_taps = max_taps;
                    sampler.submit(&draw)?;
                    let frame = sampler.wait_latest()?.ok_or("no frame")?;
                    let errors: Vec<f32> = frame
                        .colors
                        .iter()
                        .zip(&expected)
                        .map(|(got, want)| {
                            (glam::Vec4::from_array(*got) - *want).abs().max_element() * 100.0
                        })
                        .collect();
                    let mean = errors.iter().sum::<f32>() / errors.len() as f32;
                    let worst = errors.iter().copied().fold(0.0, f32::max);
                    print!("{:>16}", format!("{mean:.2} / {worst:.2}"));
                }
                println!();
            }
        }
    }

    println!("\nFull frame (ingest, mips, sample, readback), waiting for each one:");
    let frame = gpu.upload(&images[2].1)?;
    let mut sampler = Sampler::new(&gpu);
    for count in [680usize, 17_000, 170_000] {
        let pixels: Vec<Pixel> = (0..count)
            .map(|i| {
                let t = i as f32;
                let center = Vec3::new((t * 0.37).sin() * 9.0, 0.0, (t * 0.53).cos() * 5.0);
                Pixel::front_facing(center, Vec2::splat(0.16), t)
            })
            .collect();
        sampler.set_pixels(0, &pixels)?;
        let mut times = Vec::new();
        for _ in 0..200 {
            let start = Instant::now();
            ingest.run(&frame, Default::default(), &target)?;
            sampler.submit(&draw)?;
            sampler.wait_latest()?.ok_or("no frame")?;
            times.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(f64::total_cmp);
        println!(
            "{count:>8} pixels: median {:.2} ms, 99th percentile {:.2} ms",
            times[100], times[198]
        );
    }
    Ok(())
}
