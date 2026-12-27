//! Changes to groups and addresses, checked by what they do to the rig.

use std::{collections::BTreeMap, path::Path};

use craptrix_core::address::Address;
use glam::{Vec2, Vec3};

use super::{
    addressing::{beginning, clashes, in_a_row, moved, next_free, next_universe},
    document::Document,
    groups::{Draft, like, on_spots},
    place::Target,
};

fn rig() -> Document {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../craptrix-core/tests/rig");
    Document::open(&path.join("project.toml")).unwrap()
}

const BURST: usize = 0;
const PAR: usize = 10;

fn index(doc: &Document, name: &str) -> usize {
    let mut fixtures = doc.project.fixtures.iter();
    fixtures
        .position(|f| f.name == name)
        .unwrap_or_else(|| panic!("no {name}"))
}

/// Makes a change, and checks that the copy of the project it worked on is
/// what the new text says.
fn change(doc: &mut Document, change: impl FnOnce(&mut Draft)) {
    let project = doc.project.clone();
    let mut after = None;
    doc.edit(None, |d| {
        let mut draft = Draft::new(d, &project);
        change(&mut draft);
        after = Some(draft.project);
    });
    assert_eq!(doc.error, None, "{}", doc.text());
    let after = after.unwrap();
    let spots = craptrix_core::arrange::spots;
    assert_eq!(spots(&after).len(), spots(&doc.project).len());
    for (a, b) in spots(&after).iter().zip(spots(&doc.project)) {
        assert_eq!(a.map(|s| s.number), b.map(|s| s.number), "{}", doc.text());
    }
}

fn centers(doc: &Document) -> BTreeMap<String, Vec3> {
    let fixtures = doc.build.fixtures.iter();
    fixtures
        .map(|f| (f.name.clone(), (f.corners[0] + f.corners[2]) / 2.0))
        .collect()
}

/// Every fixture's first and last channel, for comparing.
fn addresses(doc: &Document) -> BTreeMap<String, (Address, Address)> {
    let segments = doc.build.segments.iter();
    segments
        .map(|s| (s.fixture.clone(), (s.first, s.last)))
        .collect()
}

fn assert_unmoved(before: &BTreeMap<String, Vec3>, doc: &Document) {
    for (name, now) in centers(doc) {
        let then = before[&name];
        assert!(now.abs_diff_eq(then, 1e-3), "{name}: {then} became {now}");
    }
}

fn order(doc: &Document, group: &str) -> Vec<(String, u32)> {
    let mut spots = on_spots(&doc.project, group);
    spots.sort_by_key(|(_, n)| *n);
    let name = |i: usize| doc.project.fixtures[i].name.clone();
    spots.into_iter().map(|(i, n)| (name(i), n)).collect()
}

fn names(order: &[(String, u32)]) -> Vec<&str> {
    order.iter().map(|(name, _)| name.as_str()).collect()
}

#[test]
fn nudges_outlast_changes_to_the_arrangement() {
    let mut doc = rig();
    let nudged = Target::Fixture(1);
    doc.edit(None, |d| {
        let pose = super::place::Pose::new([0.5, 0.25], 10.0);
        nudged.set(d, pose);
    });
    doc.edit(None, |d| {
        super::edit::set(d, &super::edit::arrangement(BURST), "radius", 4);
    });
    let at = nudged.world(&doc.project).at;
    // Spot 2 of 8 is at 135 degrees.
    let spot = Vec2::from_angle(135f32.to_radians()) * 4.0;
    assert!(at.abs_diff_eq(spot + Vec2::new(0.5, 0.25), 1e-4), "{at}");
    let center = centers(&doc)["burst 2"];
    assert!(center.abs_diff_eq(Vec3::new(at.x, 0.0, at.y), 1e-3));
}

#[test]
fn others_make_room_and_close_up() {
    let mut doc = rig();
    // In at spot 2, from the end of the list.
    change(&mut doc, |d| {
        let new = d.add("bar-60-rgbw", Some("burst"), Vec2::ZERO);
        d.move_to_spot(new, 2);
    });
    let now = order(&doc, "burst");
    assert_eq!(names(&now)[..3], ["burst 1", "bar-60-rgbw", "burst 2"]);
    assert_eq!(now.last().unwrap(), &("burst 8".into(), 9));
    // In the first gap that it fits in, with nobody else moved.
    let added = addresses(&doc)["bar-60-rgbw"];
    assert_eq!(added.0.to_string(), "5.1");
    assert_eq!(addresses(&doc)["burst 2"], addresses(&rig())["burst 2"]);

    // Out again, first leaving its spot empty and then not.
    let new = index(&doc, "bar-60-rgbw");
    change(&mut doc, |d| d.delete(&[new], true));
    let gap = order(&doc, "burst");
    assert_eq!(gap[1], ("burst 2".into(), 3));
    assert_eq!(gap.last().unwrap().1, 9);
    doc.undo();
    change(&mut doc, |d| d.delete(&[new], false));
    let mut parsed = rig().parsed();
    super::edit::write_ids(&mut parsed);
    let text = parsed.to_string();
    assert_eq!(doc.text(), text, "as if nothing had happened");

    // A gap at the end has to be written down.
    change(&mut doc, |d| d.delete(&[7], true));
    assert_eq!(doc.project.groups[BURST].spots, Some(8));
    let left = centers(&doc)["burst 7"];
    assert!(left.abs_diff_eq(centers(&rig())["burst 7"], 1e-4));

    let mut doc = rig();
    change(&mut doc, |d| d.move_to_spot(1, 4));
    let want = ["burst 1", "burst 3", "burst 4", "burst 2", "burst 5"];
    assert_eq!(names(&order(&doc, "burst"))[..5], want);
    change(&mut doc, |d| d.move_to_spot(1, 2));
    assert_eq!(doc.text(), text);

    change(&mut doc, |d| d.set_count("burst", 10));
    assert_eq!(names(&order(&doc, "burst"))[8..], ["burst 9", "burst 10"]);
    change(&mut doc, |d| d.set_count("burst", 8));
    assert_eq!(doc.text(), text);
}

#[test]
fn leaves_and_joins_groups() {
    let mut doc = rig();
    let before = centers(&doc);
    // Two at once, and nothing may move.
    let patched = addresses(&doc);
    let targets = [Target::Fixture(0), Target::Fixture(3)];
    change(&mut doc, |d| d.regroup(&targets, None));
    assert_eq!(addresses(&doc), patched, "addresses are kept");
    assert_unmoved(&before, &doc);
    // Nor when the last one goes.
    change(&mut doc, |d| d.regroup(&[Target::Fixture(7)], None));
    assert_unmoved(&before, &doc);
    assert_eq!(doc.project.groups[BURST].spots, Some(8));
    doc.undo();
    assert_eq!(order(&doc, "burst")[0], ("burst 2".into(), 2));
    change(&mut doc, |d| d.close_gaps("burst"));
    let closed = order(&doc, "burst");
    assert!(closed.iter().map(|(_, n)| *n).eq(1..=6), "{closed:?}");

    change(&mut doc, |d| d.regroup(&targets, Some("burst")));
    let back = order(&doc, "burst");
    assert_eq!(names(&back)[6..], ["burst 1", "burst 4"]);
    assert_eq!(doc.project.fixtures[0].position, [0.0, 0.0]);
    assert_eq!(addresses(&doc), patched);

    let mut doc = rig();
    change(&mut doc, |d| {
        d.regroup(&[Target::Fixture(PAR)], Some("burst"))
    });
    assert_eq!(addresses(&doc), patched);
    assert_eq!(doc.build.patch.as_ref().unwrap().warnings, []);
}

#[test]
fn freezing_and_ungrouping_change_nothing_else() {
    let mut start = rig();
    // Out of order, so that addresses can't just follow the list.
    change(&mut start, |d| d.move_to_spot(1, 4));
    let (before, patched) = (centers(&start), addresses(&start));
    for freeze in [true, false] {
        let mut doc = rig();
        change(&mut doc, |d| d.move_to_spot(1, 4));
        change(&mut doc, |d| {
            if freeze {
                d.arrange(BURST, None);
            } else {
                d.dissolve(BURST);
            }
        });
        assert_unmoved(&before, &doc);
        assert_eq!(addresses(&doc), patched, "{}", doc.text());
        assert!(doc.build.patch.is_ok());
    }

    // One inside another.
    let mut doc = rig();
    let (before, patched) = (centers(&doc), addresses(&doc));
    for name in ["sides", "panel"] {
        let i = doc.project.groups.iter().position(|g| g.name == name);
        change(&mut doc, |d| d.dissolve(i.unwrap()));
        assert_unmoved(&before, &doc);
        assert_eq!(addresses(&doc), patched);
    }
}

#[test]
fn arranges_what_is_there() {
    let mut doc = rig();
    let patched = addresses(&doc);
    // Loose pars, back into a line.
    change(&mut doc, |d| d.dissolve(3));
    let pars: Vec<usize> = (PAR..PAR + 6).collect();
    let before = centers(&doc);
    change(&mut doc, |d| {
        d.arrange_fixtures(&pars, "Line");
    });
    assert_unmoved(&before, &doc);
    assert_eq!(addresses(&doc), patched);
    assert_eq!(doc.project.groups[3].name, "par");

    // One becomes four, each with an address.
    let mut doc = rig();
    change(&mut doc, |d| {
        d.regroup(&[Target::Fixture(PAR)], None);
        d.arrange_fixtures(&[PAR], "Circle");
    });
    let name = &doc.project.groups.last().unwrap().name;
    assert_eq!(order(&doc, name).len(), 4, "{}", doc.text());
    assert!(doc.build.patch.is_ok(), "{:?}", doc.build.patch);
    assert_eq!(doc.build.patch.as_ref().unwrap().warnings, []);

    // From one kind to another, everyone stays on their spot.
    let mut doc = rig();
    let was = order(&doc, "burst");
    change(&mut doc, |d| d.arrange(BURST, like("Grid", 8, &[])));
    assert_eq!(order(&doc, "burst"), was);
    assert!(doc.build.patch.is_ok());
}

#[test]
fn names_dont_matter_to_the_patch() {
    let mut doc = rig();
    let patched = addresses(&doc);
    change(&mut doc, |d| {
        d.rename_group(BURST, "sun");
        d.rename_fixture(PAR + 5, "wash");
    });
    assert_eq!(addresses(&doc)["wash"], patched["par 6"]);
    assert_eq!(addresses(&doc)["burst 2"], patched["burst 2"]);
    change(&mut doc, |d| d.delete(&[PAR + 5], false));
    assert!(!doc.text().contains("wash"));
    assert!(doc.build.patch.is_ok());
}

fn written(addresses: &[Option<Address>]) -> Vec<String> {
    let text = |a: &Option<Address>| a.map_or("none".into(), |a| a.to_string());
    addresses.iter().map(text).collect()
}

#[test]
fn addresses_follow_one_another() {
    let doc = rig();
    let project = &doc.project;
    let [bar, panel] = ["burst 1", "panel 1"].map(|name| index(&doc, name));
    let row = |fixtures: &[usize], first: &str| {
        written(&in_a_row(project, fixtures, first.parse().unwrap()))
    };
    // Bars have 240 channels, and aren't cut by the end of a universe.
    assert_eq!(row(&[bar, bar, bar], "7.11"), ["7.11", "7.251", "8.1"]);
    // Except for the first, which goes exactly where it was told.
    assert_eq!(row(&[bar, bar], "7.400"), ["7.400", "8.129"]);
    // Panels are 768, and get a universe to start on.
    assert_eq!(row(&[bar, panel, bar], "7.1"), ["7.1", "8.1", "9.259"]);
    assert_eq!(row(&[bar, bar, bar], "63999.1")[2], "none");
}

#[test]
fn finds_room() {
    let doc = rig();
    let mut project = (*doc.project).clone();
    let [bar, par] = ["burst 1", "par 1"].map(|name| index(&doc, name));
    // Its own channels count as free. Bars leave 32 at the end of a universe.
    assert_eq!(written(&next_free(&project, &[bar], beginning())), ["1.1"]);
    let pars: Vec<usize> = (par..par + 6).collect();
    let free = next_free(&project, &pars, beginning());
    let want = ["1.481", "1.489", "1.497", "1.505", "2.481", "2.489"];
    assert_eq!(written(&free), want);
    assert_eq!(
        written(&next_universe(&project, &pars))[..2],
        ["5.1", "5.9"]
    );

    // Nothing that is found may clash.
    for i in &pars {
        project.fixtures[*i].address = None;
    }
    let all: Vec<usize> = (0..project.fixtures.len()).rev().collect();
    for (n, _) in all.iter().enumerate() {
        for found in [
            next_free(&project, &all[..n], beginning()),
            next_universe(&project, &all[..n]),
        ] {
            let mut after = project.clone();
            for (i, address) in all.iter().zip(found) {
                assert!(address.is_some());
                after.fixtures[*i].address = address;
            }
            assert!(clashes(&after).is_empty(), "{n}");
        }
    }
}

#[test]
fn copies_get_addresses_and_ids_of_their_own() {
    let mut doc = rig();
    const NEXT: u32 = 103;
    change(&mut doc, |d| d.number(&[PAR, PAR + 1], 101));
    change(&mut doc, |d| {
        d.duplicate(&[PAR, PAR + 1]);
    });
    let copies = &doc.project.fixtures[doc.project.fixtures.len() - 2..];
    let ids: Vec<_> = copies.iter().map(|f| f.id).collect();
    assert_eq!(ids, [NEXT, NEXT + 1]);
    assert!(copies.iter().all(|f| f.address.is_some()));
    let patch = doc.build.patch.as_ref().unwrap();
    assert_eq!(patch.warnings, []);

    // An ID that is taken is swapped.
    let old = doc.project.fixtures[PAR + 2].id;
    change(&mut doc, |d| d.number(&[PAR + 2], 101));
    let id = |i: usize| doc.project.fixtures[i].id;
    assert_eq!((id(PAR + 2), id(PAR)), (101, old));
    // Without an address, neither has the copy.
    change(&mut doc, |d| d.patch(&[PAR], &[None]));
    change(&mut doc, |d| {
        d.duplicate(&[PAR]);
    });
    assert_eq!(doc.project.fixtures.last().unwrap().address, None);
}

#[test]
fn dragging_keeps_fixtures_apart_and_whole() {
    let doc = rig();
    let project = &doc.project;
    let first_of = |to: &str| to.parse::<Address>().unwrap().position();
    let go = |fixtures: &[usize], held: usize, to: &str| -> Vec<String> {
        let moved = moved(project, fixtures, held, first_of(to), 0);
        let moved = moved.map_or(Vec::new(), |all| {
            all.into_iter().map(|(_, a)| Some(a)).collect()
        });
        written(&moved)
    };
    // Bars at 1.1, 1.241 and 2.1. The second would be cut, so it and the third
    // move up.
    assert_eq!(go(&[0, 1, 2], 0, "7.101"), ["7.101", "8.1", "8.273"]);
    // Held by the last, the first can't go below where universes start.
    assert_eq!(go(&[0, 1, 2], 2, "1.1"), ["1.1", "1.241", "2.1"]);
    // No room at the end.
    assert!(go(&[0, 1, 2], 0, "63999.1").is_empty());
    // One too big for a universe can start anywhere.
    let panel = index(&doc, "panel 1");
    assert_eq!(go(&[panel], panel, "12.100"), ["12.100"]);
}

#[test]
fn ids_are_written_down_and_stay_put() {
    use super::edit;
    let mut doc = rig();
    let ids = |doc: &Document| -> Vec<(String, u32)> {
        let fixtures = doc.project.fixtures.iter();
        fixtures.map(|f| (f.name.clone(), f.id)).collect()
    };
    let before = ids(&doc);
    let text = doc.text().to_owned();
    assert!(!text.contains("\nid = "));
    assert_eq!(before[2].1, 3, "from the first on");
    doc.edit(None, |_| {});
    assert!(!doc.can_undo(), "nothing changed");

    // The others don't move up.
    change(&mut doc, |d| d.delete(&[0], false));
    assert_eq!(ids(&doc), before[1..]);
    let written = doc.text().matches("\nid = ").count() + doc.text().matches(" id = ").count();
    assert_eq!(written, before.len() - 1);
    doc.undo();
    assert_eq!((doc.text(), ids(&doc)), (&*text, before));

    // Not even something that knows nothing of IDs can leave one out.
    doc.edit(None, |d| {
        let fixture = [("name", "new".into()), ("profile", "par-rgbw".into())];
        edit::append(
            d,
            &[],
            "fixtures",
            toml_edit::Table::from_iter::<[(&str, toml_edit::Value); 2]>(fixture),
        );
    });
    assert_eq!(ids(&doc).last(), Some(&("new".to_owned(), 17)));
    let last = edit::table(&mut doc.parsed(), &edit::fixture(16)).unwrap();
    assert_eq!(last["id"].as_integer(), Some(17));
}
