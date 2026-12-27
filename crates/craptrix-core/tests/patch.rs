use std::{collections::BTreeMap, path::Path, sync::Arc};

use craptrix_core::{
    address::Address,
    patch::{Patch, Subject, build, compile},
    project::Project,
};
use glam::Vec3;

/// Profiles: `dot` is one RGB pixel, `strip` ten, `par` a dimmer then RGBW.
const PROFILES: &str = r#"
[sources.main]
type = "pattern"

[[zones]]
source = "main"
size = [16, 9]

[[profiles.dot.modes]]
components = ["r", "g", "b"]
layout = { type = "line", count = 1, pitch = 100 }

[[profiles.strip.modes]]
components = ["r", "g", "b"]
layout = { type = "line", count = 10, pitch = 100 }

[[profiles.par.modes]]
components = ["r", "g", "b", "w"]
before = [255]
after = [7]
layout = { type = "line", count = 1, pitch = 100 }
"#;

fn parse(text: &str) -> Project {
    toml::from_str(text).unwrap_or_else(|e| panic!("{e}\nin {text}"))
}

fn rig() -> Project {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rig/project.toml");
    Project::load(&path).1.unwrap()
}

fn patch(text: &str) -> Arc<Patch> {
    let project = parse(&format!("{text}\n{PROFILES}"));
    compile(&project).unwrap_or_else(|e| panic!("{e:#?}"))
}

fn errors(text: &str) -> String {
    let project = parse(&format!("{text}\n{PROFILES}"));
    let problems = compile(&project).expect_err("should not compile");
    let lines: Vec<String> = problems.iter().map(|d| d.to_string()).collect();
    lines.join("\n")
}

/// `fixture first last`, one line for each that is patched.
fn table(patch: &Patch) -> Vec<String> {
    let segments = patch.segments.iter();
    segments
        .map(|s| format!("{} {} {}", s.fixture, s.first, s.last))
        .collect()
}

/// What a node gets, in our numbers and in those on the network.
fn feeds(patch: &Patch, node: usize) -> Vec<(u16, u16)> {
    let feeds = patch.outputs[node].feeds.iter();
    feeds.map(|f| (f.universe, f.sent_as)).collect()
}

/// Strips of ten pixels, each with some more to say about it.
fn strips(each: &[&str]) -> String {
    let strip = |(i, more): (usize, &&str)| {
        format!("{{ name = 's {}', profile = 'strip', {more} }}", i + 1)
    };
    let strips: Vec<String> = each.iter().enumerate().map(strip).collect();
    format!(
        "nodes = [{{ name = 'node' }}]\nfixtures = [{}]",
        strips.join(", ")
    )
}

#[test]
fn pixels_stay_whole_across_universes_unless_told_otherwise() {
    let whole = patch(&strips(&["address = '3.511'"]));
    assert_eq!(table(&whole), ["s 1 4.1 4.30"]);
    let split = patch(&strips(&["address = '3.511', split_pixels = true"]));
    assert_eq!(table(&split), ["s 1 3.511 4.28"]);
    // The split pixel's bytes land on both sides of the boundary.
    let mut colors = vec![[0.0; 4]; 10];
    colors[0] = [1.0; 4];
    let universes = split.pack(&colors);
    assert_eq!(universes[0].data[509..], [0, 255, 255]);
    assert_eq!(universes[1].data[..2], [255, 0]);
    let universes = whole.pack(&colors);
    assert_eq!((universes.len(), universes[0].number), (1, 4));
    assert_eq!(universes[0].data[..4], [255, 255, 255, 0]);
}

#[test]
fn fixtures_go_where_their_address_says() {
    let p = patch(&strips(&[
        "address = '9.101'",
        "address = '1.1', flip_horizontal = true",
        "",
        "address = '1', id = 7, flip_vertical = false, split_pixels = true"
            .replace('1', "2")
            .as_str(),
    ]));
    assert_eq!(
        table(&p),
        ["s 1 9.101 9.130", "s 2 1.1 1.30", "s 4 2.1 2.30"]
    );
    // Data reaches the far end of a flipped fixture first.
    let mut colors = vec![[0.0; 4]; 40];
    colors[10] = [1.0; 4];
    assert_eq!(p.pack(&colors)[0].data[..4], [255, 255, 255, 0]);
    let along = |i: usize| p.pixels[i].center.x;
    assert!(along(0) < along(9) && along(10) > along(19));
    assert_eq!(feeds(&p, 0), [(1, 0), (2, 1), (9, 8)]);
    let ids: Vec<u32> = p.segments.iter().map(|s| s.id).collect();
    assert_eq!(ids, [8, 9, 7], "those without one follow the highest");
    let warnings: Vec<String> = p.warnings.iter().map(|w| w.to_string()).collect();
    assert_eq!(warnings, ["warning: not patched: s 3"]);
}

#[test]
fn packs_white_constants_gain_and_brightness() {
    let p = patch(&format!(
        "brightness = 0.5\n{}",
        r#"fixtures = [{ name = "p", profile = "par", gain = [1, 1, 0.5], address = "1.11" }]"#
    ));
    let universe = &p.pack(&[[1.0, 0.8, 0.8, 1.0]])[0];
    // Light is (0.5, 0.4, 0.2), of which 0.2 is white.
    assert_eq!(universe.data[9..17], [0, 255, 77, 51, 0, 51, 7, 0]);
}

#[test]
fn packs_sixteen_bit_and_single_colour() {
    let p = patch(
        r#"
        fixtures = [{ name = "x", profile = "fine", address = "1.1" }]
        [[profiles.fine.modes]]
        components = ["i", "off", "g"]
        bit_depth = 16
        response = { gamma = 2 }
        layout = { type = "line", count = 1, pitch = 1 }
        "#,
    );
    let universe = &p.pack(&[[0.25, 0.25, 0.25, 1.0]])[0];
    assert_eq!(universe.data[..7], [128, 0, 0, 0, 128, 0, 0]);
}

#[test]
fn places_groups_arrangements_and_nudges() {
    let p = patch(
        r#"
        groups = [
            { name = "truss", position = [0, 3], rotation = 90 },
            { name = "arm", group = "truss", position = [2, 0] },
            { name = "row", arrangement = { type = "line", step = [2, 0] } },
            { name = "ring", arrangement = { type = "circle", radius = 1, arc = -360 } },
            { name = "grid", arrangement = { type = "grid", columns = 2, spacing = [2, 4] } },
            { name = "burst", arrangement = { type = "circle", radius = 1 }, member_rotation = 90 },
        ]
        fixtures = [
            { name = "one", profile = "dot", group = "arm", position = [1, 0] },
            { name = "row 1", profile = "dot", group = "row" },
            { name = "row 2", profile = "dot", group = "row", position = [0, 0.5], rotation = 90 },
            { name = "row 3", profile = "dot", group = "row" },
            { name = "ring 1", profile = "dot", group = "ring" },
            { name = "ring 2", profile = "dot", group = "ring" },
            { name = "ring 3", profile = "dot", group = "ring" },
            { name = "ring 4", profile = "dot", group = "ring" },
            { name = "grid 1", profile = "dot", group = "grid" },
            { name = "grid 2", profile = "dot", group = "grid" },
            { name = "grid 3", profile = "dot", group = "grid" },
            { name = "grid 4", profile = "dot", group = "grid" },
            { name = "burst 1", profile = "dot", group = "burst" },
            { name = "burst 2", profile = "dot", group = "burst" },
            { name = "burst 3", profile = "dot", group = "burst" },
            { name = "burst 4", profile = "dot", group = "burst" },
        ]
        "#,
    );
    let want = [
        (0.0, 6.0), // 1 + 2 along an arm that points straight up from 3.
        (-2.0, 0.0),
        (0.0, 0.5),
        (2.0, 0.0),
        (0.0, 1.0),
        (1.0, 0.0),
        (0.0, -1.0),
        (-1.0, 0.0),
        (-1.0, 2.0),
        (1.0, 2.0),
        (-1.0, -2.0),
        (1.0, -2.0),
        (0.0, 1.0),
        (-1.0, 0.0),
        (0.0, -1.0),
        (1.0, 0.0),
    ];
    assert_eq!(p.pixels.len(), want.len());
    for (i, (pixel, (x, up))) in p.pixels.iter().zip(want).enumerate() {
        let want = Vec3::new(x, 0.0, up);
        let got = pixel.center;
        assert!(got.abs_diff_eq(want, 1e-5), "pixel {i}: {got}, not {want}");
    }
    // Rotation carries through to the pixels' own edges.
    let points = |edge: Vec3, way: Vec3| edge.abs_diff_eq(way * 0.05, 1e-6);
    assert!(points(p.pixels[0].half_u, Vec3::Z));
    assert!(points(p.pixels[2].half_u, Vec3::Z));
    assert!(points(p.pixels[5].half_v, Vec3::X));
    // The burst's left member runs outwards, which is to the left.
    assert!(points(p.pixels[13].half_u, Vec3::NEG_X));
}

#[test]
fn reports_every_mistake_at_once() {
    let text = errors(
        r#"
        fps = 0
        fixtures = [
            { name = "", profile = "dot" },
            { name = "a", profile = "dot", spot = 2 },
            { name = "a", profile = "dot" },
            { name = "b", profile = "nope" },
            { name = "c", profile = "dot", mode = "nope" },
            { name = "d", profile = "dot", group = "nope" },
            { name = "e", profile = "dot", group = "line", spot = 0 },
            { name = "f", profile = "big" },
        ]
        groups = [{ name = "g", group = "h" }, { name = "h", group = "g" }, { name = "line", arrangement = { type = "grid", columns = 0, spacing = [1, 1] } }]
        [[profiles.big.modes]]
        components = ["r"]
        layout = { type = "line", count = 2000000, pitch = 1 }
        "#,
    );
    for expected in [
        "fps must be between 1 and 240, not 0",
        "a fixture has no name",
        "a has a spot, but isn't in an arranged group",
        "two fixtures are called \"a\"",
        "b uses unknown profile \"nope\"",
        "profile \"dot\" has no such mode",
        "d is in unknown group \"nope\"",
        "e: spots count from 1",
        "group line needs columns",
        "f takes the rig past 1000000 pixels",
        "group \"g\" ends up inside itself",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
}

#[test]
fn rejects_bad_addresses() {
    let overlap = errors(&strips(&["address = '1.1'", "address = '1.28'"]));
    assert_eq!(overlap, "error: s 2 overlaps s 1 at 1.28");
    let end = errors(&strips(&["address = '63999.500'"]));
    assert!(end.contains("s 1 doesn't fit before the end of universe 63999"));
    let p = patch(&strips(&["address = '1.1', id = 5", "id = 5"]));
    assert_eq!(
        p.warnings[0].to_string(),
        "warning: s 1 and s 2 both have ID 5"
    );

    let same = ["3.101", "3/101", " 3 101 ", "3. 101"].map(|t| t.parse::<Address>().unwrap());
    assert!(same.iter().all(|a| a.to_string() == "3.101"));
    assert_eq!("3".parse::<Address>().unwrap().to_string(), "3.1");
    for bad in ["", "x", "0.1", "3.0", "3.513", "64000.1", "3.1.1"] {
        assert!(bad.parse::<Address>().is_err(), "{bad}");
    }
}

/// Three dots on universes 1, 2 and 40, sent by `nodes`.
fn three(nodes: &str) -> String {
    let dot = |(name, at)| format!("{{ name = '{name}', profile = 'dot', address = '{at}.1' }}");
    let dots = [("a", 1), ("b", 2), ("c", 40)].map(dot).join(", ");
    format!("fixtures = [{dots}]\nnodes = [{nodes}]")
}

#[test]
fn patching_comes_before_nodes() {
    let p = patch(&three(""));
    assert_eq!(p.universes, [1, 2, 40]);
    assert_eq!(p.segments[2].first.to_string(), "40.1");
    assert_eq!(
        p.warnings[0].to_string(),
        "warning: there are no nodes yet, so nothing is sent"
    );

    // One without ports gets everything.
    let p = patch(&three(
        "{ name = 'art' }, { name = 'acn', protocol = 'sacn' }",
    ));
    assert_eq!(p.warnings, []);
    assert_eq!(feeds(&p, 0), [(1, 0), (2, 1), (40, 39)]);
    assert_eq!(feeds(&p, 1), [(1, 1), (2, 2), (40, 40)]);
    let p = patch(&three("{ name = 'art', offset = 100 }"));
    assert_eq!(feeds(&p, 0), [(1, 100), (2, 101), (40, 139)]);
    // Either way, for either protocol. What drops off the end isn't sent.
    let p = patch(&three("{ name = 'acn', protocol = 'sacn', offset = -1 }"));
    assert_eq!(feeds(&p, 0), [(2, 1), (40, 39)]);
    assert_eq!(
        p.warnings[0].to_string(),
        "warning: acn: universe 1 can't be sent, as sACN only goes from 1 to 63999"
    );
}

#[test]
fn nodes_have_any_ports_you_like() {
    // Both nodes use the same numbers, as they would out of the box. Universe 2
    // goes to both, and nothing is patched to 7.
    let p = patch(&three(
        "{ name = 'x', address = '10.0.0.1', ports = [1, 2, { universe = 7, sent_as = 5 }] }, \
         { name = 'y', address = '10.0.0.2', ports = [\
         { universe = 40, sent_as = 0 }, { universe = 2, sent_as = 1 }, \
         { universe = 2, sent_as = 9 }] }",
    ));
    assert_eq!(p.warnings, []);
    assert_eq!(feeds(&p, 0), [(1, 0), (2, 1), (7, 5)]);
    assert_eq!(feeds(&p, 1), [(40, 0), (2, 1), (2, 9)]);
    let colors = [[1.0; 4], [0.0; 4], [1.0, 0.0, 0.0, 1.0]];
    let packed = p.pack(&colors);
    let first = |node: usize| -> Vec<(u16, u8)> {
        let sent = &p.select(&packed)[node];
        sent.iter().map(|u| (u.number, u.data[0])).collect()
    };
    assert_eq!(first(0), [(0, 255), (1, 0), (5, 0)]);
    assert_eq!(first(1), [(0, 255), (1, 0), (9, 0)]);

    let many: Vec<String> = (1..=300).map(|n| n.to_string()).collect();
    let p = patch(&three(&format!(
        "{{ name = 'big', ports = [{}] }}",
        many.join(", ")
    )));
    assert_eq!(p.outputs[0].feeds.len(), 300);

    let p = patch(&three("{ name = 'x', ports = [2] }"));
    assert_eq!(
        p.warnings[0].to_string(),
        "warning: no node gets universe 1, 40"
    );
}

#[test]
fn overlaps_are_merged() {
    // Only the first and the last are lit, on universes 1 and 40.
    let colors = [[1.0, 0.0, 0.0, 1.0], [0.0; 4], [0.0, 1.0, 0.0, 1.0]];
    let sent = |nodes: &str| {
        let p = patch(&three(nodes));
        let warnings: Vec<String> = p.warnings.iter().map(|w| w.to_string()).collect();
        let first = |u: &craptrix_core::dmx::Universe| (u.number, u.data[0], u.data[1]);
        let sent = p.select(&p.pack(&colors));
        let sent: Vec<Vec<_>> = sent
            .iter()
            .map(|all| all.iter().map(first).collect())
            .collect();
        (sent, warnings)
    };
    let (all, warnings) = sent("{ name = 'x', ports = [1, 2, 2, { universe = 40, sent_as = 0 }] }");
    assert_eq!(all, [[(0, 255, 255), (1, 0, 0)]]);
    let expected = "warning: x: several universes are sent as Art-Net 0, so the highest level wins";
    assert_eq!(warnings, [expected], "the same port twice is fine");

    // Also between nodes, unless one is off.
    let two = |more: &str| {
        format!(
            "{{ name = 'one', address = '10.0.0.1' }}, {{ name = 'two', address = '10.0.0.1', \
             ports = [{{ universe = 40, sent_as = 0 }}]{more} }}"
        )
    };
    let (all, warnings) = sent(&two(""));
    assert_eq!((all[0][0], all[1][0]), ((0, 255, 255), (0, 255, 255)));
    assert_eq!(
        warnings,
        [
            "warning: one and two both send Art-Net universe 0 to 10.0.0.1, so the highest level wins"
        ]
    );
    let (all, warnings) = sent(&two(", enabled = false"));
    assert_eq!(all[0][0], (0, 255, 0));
    assert_eq!(warnings, [""; 0]);
}

#[test]
fn rejects_nodes_that_cannot_work() {
    let errors = |nodes: &str| errors(&three(nodes));
    let at = "address = '10.0.0.1'";
    // It is the number on the network that counts.
    let apart = "{ name = 'one', ports = [1] }, { name = 'two', ports = [1] }";
    let warning = patch(&three(apart)).warnings[0].to_string();
    assert!(warning.contains("both send Art-Net universe 0 to everyone"));
    for fine in [
        "{ name = 'one', ports = [1] }, { name = 'two', ports = [{ universe = 1, sent_as = 5 }] }",
        "{ name = 'one' }, { name = 'two', enabled = false }",
        "{ name = 'one' }, { name = 'two', protocol = 'sacn' }",
    ] {
        patch(&three(fine));
    }
    let p = patch(&three(&format!(
        "{{ name = 'one' }}, {{ name = 'two', {at} }}"
    )));
    assert_eq!(p.warnings.len(), 1, "might be on purpose");

    for (node, expected) in [
        (
            "protocol = 'sacn', ports = [{ universe = 1, sent_as = 0 }]",
            "x: universe 1 needs a number from 1 to 63999 for sACN",
        ),
        ("ports = [0]", "x: there is no universe 0, only 1 to 63999"),
        ("priority = 201", "x: sACN priority goes up to 200"),
    ] {
        let text = errors(&format!("{{ name = 'x', {node} }}"));
        assert!(text.contains(expected), "missing {expected:?} in:\n{text}");
    }
}

#[test]
fn typos_are_explained() {
    for (text, expected) in [
        ("fsp = 30", "unknown field `fsp`"),
        (
            "fixtures = [{ name = 'a', profile = 'b', adress = '1.1' }]",
            "unknown field `adress`",
        ),
        (
            "fixtures = [{ name = 'a', profile = 'b', address = 3.10 }]",
            "expected an address in quotes, like \"3.101\"",
        ),
        (
            "fixtures = [{ name = 'a', profile = 'b', address = '3.600' }]",
            "\"3.600\" isn't an address",
        ),
        (
            "nodes = [{ name = 'x', ports = [{ universe = 1, sentas = 2 }] }]",
            "unknown field `sentas`",
        ),
        (
            "nodes = [{ name = 'x', ports = ['a'] }]",
            "expected a universe or a table",
        ),
        (
            "[[groups]]\nname = 'x'\n\
             arrangement = { type = 'line', setp = [1, 0] }",
            "unknown field `setp`",
        ),
    ] {
        let error = toml::from_str::<Project>(text).unwrap_err().to_string();
        assert!(error.contains(expected), "{error}");
    }
}

/// Checks packing and unpacking against each other over the whole demo rig,
/// with its mix of formats, constants, flipped runs and fixed addresses.
#[test]
fn unpacking_recovers_every_pixel() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rig/project.toml");
    let patch = compile(&Project::load(&path).1.unwrap()).unwrap();
    let count = patch.pixels.len();
    let light = |i: usize, k: usize| ((i * (k + 3) * 37) % 256) as f32 / 255.0;
    let colors: Vec<[f32; 4]> = (0..count)
        .map(|i| [light(i, 0), light(i, 1), light(i, 2), 1.0])
        .collect();
    let mut seen = vec![Vec3::NAN; count];
    // By way of a node, as it would be on the network.
    let node = &patch.outputs[0];
    let sent = patch.select(&patch.pack(&colors)).remove(0);
    let heard = sent.into_iter().map(|u| (u.number, u.data)).collect();
    let mut universes = BTreeMap::new();
    node.restore(&heard, &mut universes);
    patch.unpack(&universes, &mut seen);
    for (i, (got, [r, g, b, _])) in seen.iter().zip(&colors).enumerate() {
        let want = Vec3::new(*r, *g, *b);
        assert!(got.abs_diff_eq(want, 0.005), "pixel {i}: {got}, not {want}");
    }
}

#[test]
fn demo_project_compiles_cleanly() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/rig/project.toml");
    let (paths, project) = Project::load(&path);
    let patch = compile(&project.unwrap_or_else(|e| panic!("{e}"))).unwrap();
    assert_eq!(patch.warnings, []);
    assert!(paths.len() > 1, "profiles should be watched too: {paths:?}");
}

#[test]
fn fixtures_stay_placed_when_the_patch_is_broken() {
    let project = parse(&format!(
        "{}\n{PROFILES}",
        strips(&["address = '1.1'", "address = '1.1', position = [0, 2]"])
    ));
    let built = build(&project);
    assert!(built.patch.is_err());
    assert_eq!(built.fixtures.len(), 2);
    let second = &built.fixtures[1];
    assert_eq!((second.name.as_str(), second.entry), ("s 2", 1));
    assert_eq!(second.pixels, 10..20);
    // Ten 100 mm pixels in a row, the second one two metres up.
    let [bottom_left, _, top_right, _] = second.corners;
    assert!(bottom_left.abs_diff_eq(Vec3::new(-0.5, 0.0, 1.95), 1e-5));
    assert!(top_right.abs_diff_eq(Vec3::new(0.5, 0.0, 2.05), 1e-5));
}

#[test]
fn arranged_groups_take_changes_in_their_stride() {
    let ups = |fixtures: &str, group: &str| -> Vec<f32> {
        let p = patch(&format!(
            "fixtures = [{fixtures}]\n[[groups]]\nname = 'g'\n\
             arrangement = {{ type = 'line', step = [0, 1] }}\n{group}"
        ));
        p.pixels.iter().map(|p| p.center.z).collect()
    };
    let dot = "{ name = 'NAME', profile = 'dot', group = 'g' MORE }";
    let dots = |all: &[(&str, &str)]| -> String {
        let one = |(name, more): &(&str, &str)| dot.replace("NAME", name).replace("MORE", more);
        all.iter().map(one).collect::<Vec<_>>().join(", ")
    };
    let three = dots(&[("a", ""), ("b", ", position = [0, 0.25]"), ("c", "")]);
    assert_eq!(ups(&three, ""), [-1.0, 0.25, 1.0]);
    // A gap in the middle, then one at the end.
    let gap = dots(&[("a", ""), ("c", ", spot = 3")]);
    assert_eq!(ups(&gap, ""), [-1.0, 1.0]);
    assert_eq!(ups(&gap, "spots = 5"), [-2.0, 0.0]);
    // Listed out of order, and the last one follows on.
    let mixed = dots(&[("c", ", spot = 2"), ("d", ""), ("a", ", spot = 1")]);
    assert_eq!(ups(&mixed, ""), [0.0, 1.0, -1.0]);
}

#[test]
fn problems_say_what_they_are_about() {
    let about = |change: &dyn Fn(&mut Project)| {
        let mut project = rig();
        change(&mut project);
        let found = match compile(&project) {
            Ok(patch) => patch.warnings.clone(),
            Err(problems) => problems,
        };
        found.into_iter().map(|d| d.about).collect::<Vec<_>>()
    };
    assert_eq!(about(&|_| {}), []);
    let overlap = about(&|p| p.fixtures[5].address = p.fixtures[2].address);
    assert_eq!(overlap, [Subject::Fixtures(vec![2, 5])]);
    let unpatched = about(&|p| {
        p.fixtures[3].address = None;
        p.fixtures[1].address = None;
    });
    assert_eq!(unpatched, [Subject::Fixtures(vec![1, 3])]);
    let lost = about(&|p| p.fixtures[4].group = Some("nowhere".into()));
    assert!(lost.contains(&Subject::Placing(vec![4])), "{lost:?}");
    assert_eq!(about(&|p| p.zones[0].opacity = 2.0), [Subject::Zone(0)]);
    assert_eq!(about(&|p| p.nodes[0].priority = 201), [Subject::Node(0)]);
    assert_eq!(about(&|p| p.nodes.clear()), [Subject::Nodes]);
}

#[test]
fn a_blackout_leaves_only_constant_channels() {
    let patch = compile(&rig()).unwrap();
    let white = vec![[1.0; 4]; patch.pixels.len()];
    let dark = patch.blacked_out().pack(&white);
    assert_eq!(dark, patch.pack(&vec![[0.0; 4]; patch.pixels.len()]));
    assert_ne!(dark, patch.pack(&white));
}

#[test]
fn flips_mirror_pixels_within_the_fixture() {
    // Two rows of three, all the way along one before the next.
    let centers = |flips: &str| {
        let text = format!(
            "[[fixtures]]\nname = 'a'\nprofile = 'grid'\naddress = '1.1'\n{flips}\n\
             [[profiles.grid.modes]]\ncomponents = ['r', 'g', 'b']\n\
             layout = {{ type = 'matrix', columns = 3, rows = 2, pitch = [100, 100] }}"
        );
        let patch = patch(&text);
        let at = |v: f32| (v * 100.0).round() as i32;
        let pixels = patch.pixels.iter();
        let centers = pixels.map(|p| (at(p.center.x), at(p.center.z)));
        centers.collect::<Vec<_>>()
    };
    let plain = centers("");
    assert_eq!(
        plain,
        [(-10, 5), (0, 5), (10, 5), (-10, -5), (0, -5), (10, -5)]
    );
    let mirrored =
        |x: i32, up: i32| -> Vec<_> { plain.iter().map(|(a, b)| (a * x, b * up)).collect() };
    assert_eq!(centers("flip_horizontal = true"), mirrored(-1, 1));
    assert_eq!(centers("flip_vertical = true"), mirrored(1, -1));
    let both = centers("flip_horizontal = true\nflip_vertical = true");
    assert_eq!(both, mirrored(-1, -1));
    // Which is the same as hanging it upside down.
    assert_eq!(both, centers("rotation = 180"));
    // It comes before rotation, so it stays along the fixture's own width.
    assert_eq!(
        centers("flip_horizontal = true\nrotation = 90")[0],
        (-5, 10)
    );
}

#[test]
fn a_fixture_can_have_its_own_size() {
    let place = |extra: &str| {
        let text = format!(
            "[[fixtures]]\nname = 'a'\nprofile = 'grid'\naddress = '1.1'\n{extra}\n\
             [[profiles.grid.modes]]\ncomponents = ['r', 'g', 'b']\n\
             layout = {{ type = 'matrix', columns = 2, rows = 1, pitch = [100, 100] }}"
        );
        patch(&text)
    };
    let near = |a: glam::Vec3, b: [f32; 3]| assert!(a.abs_diff_eq(b.into(), 1e-5), "{a} {b:?}");
    let first = |extra: &str| place(extra).pixels[0];
    near(first("").center, [-0.05, 0.0, 0.0]);
    let wide = first("size = [1.0, 0.3]");
    near(wide.center, [-0.25, 0.0, 0.0]);
    near(wide.half_u, [0.25, 0.0, 0.0]);
    assert!((wide.half_v.length() - 0.15).abs() < 1e-5);
    // Its width stays its width when it is turned.
    near(
        first("size = [1.0, 0.3]\nrotation = 90").center,
        [0.0, 0.0, -0.25],
    );
}

#[test]
fn sizes_have_to_be_sizes() {
    for size in ["[0, 1]", "[1, -1]", "[nan, 1]"] {
        let mut project = rig();
        let part = format!("[[fixtures]]\nname = 'a'\nprofile = 'b'\nsize = {size}");
        project.fixtures[0].size = Project::parse_part(&part).unwrap().fixtures[0].size;
        let errors = format!("{:?}", compile(&project).unwrap_err());
        assert!(errors.contains("size"), "{errors}");
    }
}

#[test]
fn projects_from_before_still_load() {
    let p = patch(&three("{ name = 'x', sync = true, artnet_start = 5 }"));
    assert_eq!(p.warnings, []);
    assert_eq!(feeds(&p, 0)[0], (1, 5));
}

#[test]
fn every_fixture_gets_an_id() {
    use craptrix_core::project::fill_ids;
    let filled = |ids: &[u32]| {
        let mut ids = ids.to_vec();
        fill_ids(&mut ids);
        ids
    };
    assert_eq!(filled(&[0, 0]), [1, 2]);
    assert_eq!(filled(&[0, 5, 0]), [6, 5, 7]);
    assert_eq!(filled(&[1, u32::MAX, 0, 0]), [1, u32::MAX, 2, 3]);
}
