//! These need a real GPU, and fail rather than skip without one.

use craptrix_core::{BlendMode, Pixel, Rect, Rgba8Image, Zone, image::srgb_to_linear, reference};
use craptrix_gpu::{
    Encoding, GpuContext, GpuError, Ingest, InputOptions, SampledFrame, Sampler, SourceTexture,
    Submission, ZoneDraw,
};
use glam::{Vec2, Vec3, Vec4};

struct Rig {
    gpu: GpuContext,
    ingest: Ingest,
    sampler: Sampler,
}

impl Rig {
    fn new() -> Self {
        let gpu = GpuContext::headless().expect("these tests need a GPU");
        Self {
            ingest: Ingest::new(&gpu),
            sampler: Sampler::new(&gpu),
            gpu,
        }
    }

    fn load(&self, image: &Rgba8Image, options: InputOptions) -> SourceTexture {
        let target = self
            .ingest
            .create_target(image.width, image.height)
            .unwrap();
        let frame = self.gpu.upload(image).unwrap();
        self.ingest.run(&frame, options, &target).unwrap();
        target
    }

    fn sample(&mut self, draws: &[ZoneDraw], pixels: &[Pixel]) -> Vec<Vec4> {
        self.sampler.set_pixels(0, pixels).unwrap();
        self.sampler.submit(draws).unwrap();
        let frame = self.sampler.wait_latest().unwrap().expect("a frame");
        frame.colors.into_iter().map(Vec4::from_array).collect()
    }
}

/// One metre per 100 texels, centred on the origin.
fn zone_for(image: &Rgba8Image) -> Zone {
    let size = Vec2::new(image.width as f32, image.height as f32) / 100.0;
    Zone::front_facing(Vec3::ZERO, size)
}

fn pixel(x: f32, z: f32, w: f32, h: f32, degrees: f32) -> Pixel {
    Pixel::front_facing(
        Vec3::new(x, 0.0, z),
        Vec2::new(w, h) / 100.0,
        degrees.to_radians(),
    )
}

fn assert_close(got: Vec4, want: Vec4, tolerance: f32) {
    assert!(
        got.abs_diff_eq(want, tolerance),
        "got {got}, wanted {want} within {tolerance}"
    );
}

/// Worst error over many positions, as a fraction of full brightness.
fn worst_error(rig: &mut Rig, image: &Rgba8Image, w: f32, h: f32) -> f32 {
    let zone = zone_for(image);
    let source = rig.load(image, InputOptions::default());
    let linear = image.to_linear();
    let pixels: Vec<Pixel> = (0..32)
        .map(|i| {
            let t = i as f32;
            pixel((t * 2.39).sin() * 2.0, (t * 1.71).cos(), w, h, t * 11.25)
        })
        .collect();
    let draws = [ZoneDraw {
        zone: &zone,
        source: &source,
    }];
    rig.sample(&draws, &pixels)
        .iter()
        .zip(&pixels)
        .map(|(got, p)| {
            let want = reference::average(&linear, &zone, p);
            (*got - want).abs().max_element()
        })
        .fold(0.0, f32::max)
}

#[test]
fn matches_the_reference_at_every_shape_and_angle() {
    let mut rig = Rig::new();
    // Odd sizes, so that mips don't halve cleanly.
    let (w, h) = (811, 457);
    let images = [
        ("gradient", Rgba8Image::gradient(w, h), 0.005),
        ("checker", Rgba8Image::checker(w, h, 40), 0.03),
        ("noise", Rgba8Image::noise(w, h), 0.03),
    ];
    let shapes = [
        (1.0, 1.0),
        (4.0, 4.0),
        (16.0, 16.0),
        (100.0, 100.0),
        (64.0, 4.0),
        (4.0, 64.0),
        (200.0, 5.0),
    ];
    let mut failures = Vec::new();
    for (name, image, tolerance) in &images {
        for (pw, ph) in shapes {
            let error = worst_error(&mut rig, image, pw, ph);
            println!("{name} {pw}x{ph}: {error:.4}");
            if error > *tolerance {
                failures.push(format!("{name} {pw}x{ph}: {error:.4} > {tolerance}"));
            }
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn smallest_mip_is_the_mean_of_an_odd_sized_image() {
    let rig = Rig::new();
    let image = Rgba8Image::noise(135, 67);
    let source = rig.load(&image, InputOptions::default());
    let texture = source.texture();
    let buffer = rig.gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 8,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = rig.gpu.device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            mip_level: texture.mip_level_count() - 1,
            ..texture.as_image_copy()
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: Default::default(),
        },
        wgpu::Extent3d::default(),
    );
    rig.gpu.queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    rig.gpu
        .device
        .poll(wgpu::PollType::wait_indefinitely())
        .unwrap();
    let view = buffer.get_mapped_range(..).unwrap();
    let texel: Vec<f32> = view
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| half::f16::from_le_bytes([b[0], b[1]]).to_f32())
        .collect();
    assert_close(
        Vec4::from_slice(&texel),
        image.to_linear().mean().extend(1.0),
        0.002,
    );
}

#[test]
fn decodes_and_flips_input() {
    let mut rig = Rig::new();
    // Top half mid grey, bottom half black.
    let image = Rgba8Image::from_fn(64, 64, |_, y| [if y < 32 { 128 } else { 0 }; 3]);
    let zone = zone_for(&image);
    let encoded = 128.0 / 255.0;
    let cases = [
        (Encoding::Srgb, srgb_to_linear(encoded)),
        (Encoding::Gamma(2.0), encoded * encoded),
        (Encoding::Linear, encoded),
    ];
    for (encoding, lit) in cases {
        for flip_y in [false, true] {
            let source = rig.load(&image, InputOptions { encoding, flip_y });
            let draws = [ZoneDraw {
                zone: &zone,
                source: &source,
            }];
            let z = if flip_y { -0.16 } else { 0.16 };
            let pixels = [pixel(0.0, z, 8.0, 8.0, 0.0), pixel(0.0, -z, 8.0, 8.0, 0.0)];
            let got = rig.sample(&draws, &pixels);
            assert_close(got[0], Vec3::splat(lit).extend(1.0), 0.002);
            assert_close(got[1], Vec4::W, 0.002);
        }
    }
}

#[test]
fn fades_at_zone_edges_and_ignores_pixels_outside() {
    let mut rig = Rig::new();
    let image = Rgba8Image::solid(64, 64, [255; 3]);
    let zone = zone_for(&image);
    let source = rig.load(&image, InputOptions::default());
    let draws = [ZoneDraw {
        zone: &zone,
        source: &source,
    }];
    let pixels = [
        pixel(0.0, 0.0, 16.0, 16.0, 0.0),
        pixel(0.32, 0.0, 16.0, 16.0, 0.0),
        pixel(2.0, 0.0, 16.0, 16.0, 0.0),
    ];
    let got = rig.sample(&draws, &pixels);
    assert_close(got[0], Vec4::ONE, 0.001);
    assert_close(got[1], Vec4::splat(0.5), 0.001);
    assert_close(got[2], Vec4::ZERO, 0.0);
}

#[test]
fn crop_does_not_leak_neighbouring_video() {
    let mut rig = Rig::new();
    // Red on the left, green on the right; the zone shows only the red half.
    let image = Rgba8Image::from_fn(
        256,
        128,
        |x, _| if x < 128 { [255, 0, 0] } else { [0, 255, 0] },
    );
    let source = rig.load(&image, InputOptions::default());
    let mut zone = zone_for(&image);
    zone.crop = Rect {
        min: Vec2::ZERO,
        max: Vec2::new(0.5, 1.0),
    };
    let draws = [ZoneDraw {
        zone: &zone,
        source: &source,
    }];
    let pixels = [
        pixel(1.2, 0.0, 16.0, 16.0, 0.0),
        pixel(0.0, 0.0, 256.0, 128.0, 0.0),
    ];
    for got in rig.sample(&draws, &pixels) {
        assert_close(got, Vec4::new(1.0, 0.0, 0.0, 1.0), 0.001);
    }
}

#[test]
fn blends_zones_in_order() {
    let mut rig = Rig::new();
    let red = Rgba8Image::solid(64, 64, [255, 0, 0]);
    let blue = Rgba8Image::solid(32, 32, [0, 0, 255]);
    let (red_source, blue_source) = (
        rig.load(&red, InputOptions::default()),
        rig.load(&blue, InputOptions::default()),
    );
    let bottom = zone_for(&red);
    let mut top = Zone {
        opacity: 0.25,
        ..bottom
    };
    let pixels = [pixel(0.0, 0.0, 10.0, 10.0, 30.0)];
    for (blend, want) in [
        (BlendMode::Over, Vec4::new(0.75, 0.0, 0.25, 1.0)),
        (BlendMode::Add, Vec4::new(1.0, 0.0, 0.25, 1.0)),
    ] {
        top.blend = blend;
        let draws = [
            ZoneDraw {
                zone: &bottom,
                source: &red_source,
            },
            ZoneDraw {
                zone: &top,
                source: &blue_source,
            },
        ];
        assert_close(rig.sample(&draws, &pixels)[0], want, 0.001);
    }
}

#[test]
fn readback_keeps_only_the_newest_frame_and_its_generation() {
    let mut rig = Rig::new();
    let image = Rgba8Image::solid(16, 16, [255; 3]);
    let zone = zone_for(&image);
    let source = rig.load(&image, InputOptions::default());
    let draws = [ZoneDraw {
        zone: &zone,
        source: &source,
    }];
    let one = pixel(0.0, 0.0, 2.0, 2.0, 0.0);
    let sampler = &mut rig.sampler;
    assert!(matches!(sampler.submit(&draws), Err(GpuError::NoPixels)));

    sampler.set_pixels(7, &[one]).unwrap();
    assert_eq!(sampler.submit(&draws).unwrap(), Submission::Submitted(0));
    assert_eq!(sampler.submit(&draws).unwrap(), Submission::Submitted(1));
    // Repatching with frames in flight must not disturb them.
    sampler.set_pixels(8, &[one; 3]).unwrap();
    let old = sampler.wait_latest().unwrap().unwrap();
    assert_eq!((old.frame, old.generation, old.colors.len()), (1, 7, 1));

    for frame in 2..5 {
        assert_eq!(
            sampler.submit(&draws).unwrap(),
            Submission::Submitted(frame)
        );
    }
    assert_eq!(sampler.submit(&draws).unwrap(), Submission::Busy);
    let SampledFrame {
        frame,
        generation,
        colors,
    } = sampler.wait_latest().unwrap().unwrap();
    assert_eq!((frame, generation, colors.len()), (4, 8, 3));
    assert!(sampler.poll_latest().unwrap().is_none());
}
