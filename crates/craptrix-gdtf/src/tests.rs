use std::{f32::consts::FRAC_PI_2, io::Write, path::Path};

use craptrix_core::{layout::Layout, patch::mode_problems, project::Profile};
use glam::Vec2;

use super::*;

const HEAD: &str = r#"<GDTF DataVersion="1.2"><FixtureType Name="Thing" Manufacturer="Maker">"#;

fn channel(at: &str, geometry: &str, attribute: &str, rest: &str, inside: &str) -> String {
    format!(
        r#"<DMXChannel Offset="{at}" Geometry="{geometry}" {rest}><LogicalChannel
        Attribute="{attribute}">{inside}</LogicalChannel></DMXChannel>"#
    )
}

fn rgb(first: usize, geometry: &str, rest: &str) -> String {
    ["R", "G", "B"]
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let at = (first + i).to_string();
            channel(&at, geometry, &format!("ColorAdd_{c}"), rest, "")
        })
        .collect()
}

fn file(models: &str, geometries: &str, channels: &str) -> String {
    format!(
        r#"{HEAD}<Models>{models}</Models><Geometries>{geometries}</Geometries>
        <DMXModes><DMXMode Name="One" Geometry="Base"><DMXChannels>{channels}</DMXChannels>
        </DMXMode></DMXModes></FixtureType></GDTF>"#
    )
}

fn only(xml: &str) -> Pixels {
    read_description(xml).unwrap().modes[0]
        .pixels
        .clone()
        .unwrap()
}

/// As the app would read it.
fn written(xml: &str) -> craptrix_core::project::Mode {
    let text = to_toml(&read_description(xml).unwrap(), &[0]);
    let profile = Profile::parse(&text, Path::new("test.toml"));
    let mode = profile.unwrap_or_else(|e| panic!("{e}\n{text}")).modes;
    assert!(mode_problems(&mode[0]).is_empty());
    mode[0].clone()
}

/// A head with two lenses, one of them on its side, next to a separate light.
fn moving_head() -> String {
    let geometries = r#"
        <Geometry Name="Base"><Axis Name="Head">
          <GeometryReference Name="A" Geometry="Lens" Position="{1,0,0,0}{0,1,0,0.1}{0,0,1,-1}{0,0,0,1}">
            <Break DMXBreak="1" DMXOffset="50"/><Break DMXBreak="1" DMXOffset="1"/></GeometryReference>
          <GeometryReference Name="B" Geometry="Lens" Position="{0,1,0,-0.1}{-1,0,0,0}{0,0,1,-1}{0,0,0,1}">
            <Break DMXBreak="1" DMXOffset="60"/><Break DMXBreak="1" DMXOffset="4"/></GeometryReference>
        </Axis><Beam Name="Halo" BeamRadius="0.5"/></Geometry>
        <Beam Name="Lens" Model="Glass" BeamRadius="0.05"/>"#;
    let models = r#"<Model Name="Glass" Length="0.06" Width="0.03" Height="0.001"/>"#;
    let set = |name: &str, from: u8| format!(r#"<ChannelSet Name="{name}" DMXFrom="{from}/1"/>"#);
    let sets = set("Closed", 0) + &set("Open", 32) + &set("Strobe", 64);
    let shutter = format!(
        r#"<ChannelFunction Name="S" DMXFrom="0/1" Default="0/1">{sets}</ChannelFunction>"#
    );
    let sets = set("Global", 0) + &set("Add", 40) + &set("Pixel colors", 255);
    let mix = format!(r#"<ChannelFunction Name="M" Default="45/1">{sets}</ChannelFunction>"#);
    let pan = r#"<ChannelFunction Name="P" DMXFrom="0/1" Default="128/1s"/>"#;
    let channels = [
        channel("1,2", "Head", "Pan", "", pan),
        channel("3,4", "Head", "Dimmer", "", ""),
        channel("5", "Head", "Shutter1", "", &shutter),
        channel("6", "Base", "ColorMixMode", "", &mix),
        rgb(7, "Lens", r#"DMXBreak="Overwrite""#),
        channel("None", "Lens", "Dimmer", "", ""),
        channel("14", "Halo", "Dimmer", r#"Highlight="255/1""#, ""),
    ];
    file(models, geometries, &channels.concat())
}

#[test]
fn finds_the_pixels_and_holds_the_rest() {
    let pixels = only(&moving_head());
    let values = |all: &[FixedChannel]| all.iter().map(|f| f.value).collect::<Vec<_>>();
    assert_eq!(values(&pixels.before), [128, 0, 255, 255, 32, 255]);
    assert_eq!(pixels.before[1].name, "Head Pan (fine)");
    assert_eq!(pixels.before[4].name, "Head Shutter1: Open");
    assert_eq!(pixels.before[5].name, "Base ColorMixMode: Pixel colors");
    assert_eq!(pixels.after[0].name, "Not used");
    assert_eq!(values(&pixels.after), [0, 0], "the halo isn't a pixel");
    assert_eq!(pixels.notes, ["Kept dark: Halo."]);
}

#[test]
fn sees_the_fixture_from_the_front() {
    let mode = written(&moving_head());
    let cells = mode.layout.cells();
    // It hangs, so its light goes down. From below, what was on the left is on
    // the right. Everything is around the middle of the pixels.
    assert!(cells[0].center.abs_diff_eq(Vec2::new(-50.0, 50.0), 0.02));
    assert!(cells[1].center.abs_diff_eq(Vec2::new(50.0, -50.0), 0.02));
    assert_eq!(cells[0].size, Vec2::new(60.0, 30.0));
    assert_eq!(cells[0].angle, 0.0);
    assert!((cells[1].angle.abs() - FRAC_PI_2).abs() < 1e-3);
    assert_eq!((mode.before.len(), mode.after.len()), (6, 2));
}

#[test]
fn turns_go_the_way_of_the_official_library() {
    // The top of this lens faces the way that it is off centre: 45 degrees
    // anticlockwise from above, so clockwise from below.
    let half = 0.5_f32.sqrt();
    let geometries = format!(
        r#"<Geometry Name="Base"><Beam Name="Lens" Position="{{{half},{half},0,-0.1}}{{-{half},{half},0,0.1}}{{0,0,1,0}}{{0,0,0,1}}"
        BeamType="Rectangle" BeamRadius="0.02" RectangleRatio="2"/></Geometry>"#
    );
    let cells = only(&file("", &geometries, &rgb(1, "Lens", ""))).cells;
    assert!((cells[0].angle.to_degrees() + 45.0).abs() < 0.01);
    assert!(cells[0].size.abs_diff_eq(Vec2::new(40.0, 20.0), 1e-3));
}

#[test]
fn recognises_a_matrix() {
    // Facing the audience, and wired back and forth from the bottom left.
    let mut geometries = String::from(r#"<Geometry Name="Base">"#);
    let order = [(0, 0), (1, 0), (2, 0), (2, 1), (1, 1), (0, 1)];
    for (i, (x, z)) in order.into_iter().enumerate() {
        let (x, z, first) = (x as f32 * 0.02, z as f32 * 0.03, i * 6 + 1);
        geometries += &format!(
            r#"<GeometryReference Name="P{i}" Geometry="Pixel" Position="{{1,0,0,{x}}}{{0,0,-1,0}}{{0,1,0,{z}}}{{0,0,0,1}}">
            <Break DMXBreak="1" DMXOffset="{first}"/></GeometryReference>"#
        );
    }
    geometries += r#"</Geometry><Beam Name="Pixel" BeamRadius="0.01"/>"#;
    let wide = ["R", "G", "B"].iter().enumerate().map(|(i, c)| {
        let at = format!("{},{}", i * 2 + 1, i * 2 + 2);
        channel(&at, "Pixel", &format!("ColorAdd_{c}"), "", "")
    });
    let xml = file("", &geometries, &wide.collect::<String>());
    let mode = written(&xml);
    assert_eq!(
        (mode.bit_depth, mode.pixel_channels()),
        (BitDepth::Sixteen, 6)
    );
    assert!(
        matches!(
            mode.layout,
            Layout::Matrix {
                columns: 3,
                rows: 2,
                serpentine: true,
                ..
            }
        ),
        "{:?}",
        mode.layout
    );
    let first = mode.layout.cells()[0].center;
    assert!(first.abs_diff_eq(Vec2::new(-20.0, -15.0), 0.02), "{first}");
}

#[test]
fn says_why_a_mode_cant_be_used() {
    let geometries = r#"<Geometry Name="Base">
        <GeometryReference Name="A" Geometry="L"><Break DMXOffset="1"/></GeometryReference>
        <GeometryReference Name="B" Geometry="L"><Break DMXOffset="5"/></GeometryReference>
        </Geometry><Beam Name="L"/>"#;
    let problem = |channels: &str| {
        let fixture = read_description(&file("", geometries, channels)).unwrap();
        fixture.modes[0].pixels.clone().unwrap_err()
    };
    let gap = rgb(1, "L", "") + &channel("4", "L", "Dimmer", "", "");
    assert!(problem(&gap).contains("in between"));
    let split = rgb(1, "L", "") + &channel("1", "Base", "Pan", r#"DMXBreak="2""#, "");
    assert!(problem(&split).contains("more than one address"));
    assert!(problem(&channel("1", "Base", "Pan", "", "")).contains("no channels for colour"));

    let endless =
        r#"<Geometry Name="Base"><GeometryReference Name="A" Geometry="Base"/></Geometry>"#;
    let fixture = read_description(&file("", endless, "")).unwrap();
    assert!(fixture.modes[0].pixels.is_err());
}

#[test]
fn names_cant_break_the_profile() {
    let xml = moving_head()
        .replace("Name=\"One\"", "Name=\"A &quot;b&quot;&#10;[c]\"")
        .replace("Maker", "M&#10;x = 1")
        .replace("\"Open\"", "\"Open&#10;]\"");
    assert_eq!(written(&xml).name, "A \"b\" [c]");
}

#[test]
fn reads_the_archive() {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    writer.start_file("description.xml", options).unwrap();
    writer.write_all(moving_head().as_bytes()).unwrap();
    let file = writer.finish().unwrap().into_inner();
    let fixture = read(&file).unwrap();
    assert_eq!((&*fixture.manufacturer, &*fixture.name), ("Maker", "Thing"));
    assert!(matches!(read(b"nonsense"), Err(GdtfError::Zip(_))));
}

#[test]
fn points_out_likely_mistakes() {
    let reference = |name: &str, x: f32, first: usize| {
        format!(
            r#"<GeometryReference Name="{name}" Geometry="{name}" Position="{{1,0,0,{x}}}{{0,1,0,0}}{{0,0,1,0}}{{0,0,0,1}}">
            <Break DMXOffset="{first}"/></GeometryReference>"#
        )
    };
    let inside: String = (0..3)
        .map(|i| reference(&format!("L{i}"), i as f32 * 0.1, 1))
        .collect();
    let beams = r#"<Beam Name="L0"/><Beam Name="L1"/><Beam Name="L2"/>"#;
    let geometries = format!(r#"<Geometry Name="Base">{inside}</Geometry>{beams}"#);
    let mode = |order: [&str; 3]| {
        let pixels = order.iter().enumerate();
        pixels
            .map(|(i, l)| rgb(i * 3 + 1, l, ""))
            .collect::<String>()
    };
    let (usual, other) = (mode(["L0", "L1", "L2"]), mode(["L1", "L0", "L2"]));
    // Red and green the other way around, in just one of the pixels.
    let swapped = usual
        .replace(r#"Offset="7""#, r#"Offset="x""#)
        .replace(r#"Offset="8""#, r#"Offset="7""#)
        .replace(r#"Offset="x""#, r#"Offset="8""#);
    let more = |name: &str, channels: &str| {
        format!(
            r#"<DMXMode Name="{name}" Geometry="Base"><DMXChannels>{channels}</DMXChannels></DMXMode>"#
        )
    };
    let extra = String::from("</DMXMode>") + &more("Two", &other) + &more("Three", &swapped);
    let xml = file("", &geometries, &usual).replacen("</DMXMode>", &extra, 1);
    let modes = read_description(&xml).unwrap().modes;
    let notes = |i: usize| modes[i].pixels.as_ref().unwrap().notes.join(" ");
    assert_eq!(notes(0), "");
    assert!(notes(1).contains("another order than in the other modes"));
    assert!(notes(2).starts_with("The colours of some pixels"));
    let third = modes[2].pixels.as_ref().unwrap();
    assert_eq!(third.cells.len(), 3);
    assert_eq!(third.components[0], Component::Red);
}
