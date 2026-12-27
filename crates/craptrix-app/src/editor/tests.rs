//! Drives the real editor with a simulated mouse and keyboard, with the real
//! engine running a test pattern behind it.
//!
//! Set `CRAPTRIX_SCREENSHOTS` to a directory to see what it looked like.

use std::path::PathBuf;

use craptrix_core::{
    layout::Layout,
    patch::Subject,
    project::{Arrangement, BitDepth, FixedChannel, Look, Mode, Port, Source},
};
use eframe::egui_wgpu::{WgpuSetup, WgpuSetupExisting};
use egui_kittest::{Harness, kittest::Queryable};

use super::*;

struct Setup {
    harness: Harness<'static, Editor>,
    dir: PathBuf,
}

impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Opens a copy of the demo, showing a pattern instead of Syphon.
fn open(name: &str) -> Setup {
    let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../craptrix-core/tests/rig");
    let dir = std::env::temp_dir().join(format!("craptrix-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("profiles")).unwrap();
    for file in std::fs::read_dir(demo.join("profiles")).unwrap().flatten() {
        std::fs::copy(file.path(), dir.join("profiles").join(file.file_name())).unwrap();
    }
    let text = std::fs::read_to_string(demo.join("project.toml")).unwrap();
    let path = dir.join("project.toml");
    std::fs::write(
        &path,
        text.replace("type = \"syphon\"", "type = \"pattern\""),
    )
    .unwrap();
    start(dir, &path)
}

fn start(dir: PathBuf, path: &Path) -> Setup {
    start_scaled(dir, path, 1.0)
}

fn start_scaled(dir: PathBuf, path: &Path, scale: f32) -> Setup {
    let gpu = GpuContext::headless().unwrap();
    let document = Document::open(path).unwrap();
    let engine = Engine::start(&gpu, &document, false).unwrap();
    let gpu = GpuContext::headless().unwrap();
    let setup = WgpuSetup::Existing(WgpuSetupExisting {
        instance: gpu.instance,
        adapter: gpu.adapter,
        device: gpu.device,
        queue: gpu.queue,
    });
    let mut harness = Harness::builder()
        .with_size([1360.0, 860.0])
        .with_pixels_per_point(scale)
        .with_step_dt(1.0 / 60.0)
        .wgpu_setup(setup)
        .build_eframe(|cc| {
            style::apply(&cc.egui_ctx);
            Editor::new(document, engine, false, Arc::default())
        });
    harness.run_steps(3);
    Setup { harness, dir }
}

impl Setup {
    fn editor(&self) -> &Editor {
        self.harness.state()
    }

    fn click(&mut self, x: f32, up: f32, modifiers: Modifiers) {
        self.quick_click(x, up, modifiers);
        // Long enough that the next click isn't taken for a double click.
        self.harness.run_steps(40);
    }

    fn quick_click(&mut self, x: f32, up: f32, modifiers: Modifiers) {
        let pos = self.editor().screen_position(x, up);
        self.harness.hover_at(pos);
        self.harness.run_steps(1);
        for pressed in [true, false] {
            let button = egui::PointerButton::Primary;
            self.harness.event_modifiers(
                egui::Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                },
                modifiers,
            );
        }
        self.harness.run_steps(1);
    }

    fn drag(&mut self, from: egui::Pos2, to: egui::Pos2) {
        self.harness.hover_at(from);
        self.harness.run_steps(1);
        self.harness.drag_at(from);
        self.harness.run_steps(1);
        for step in 1..=5 {
            self.harness.hover_at(from.lerp(to, step as f32 / 5.0));
            self.harness.run_steps(1);
        }
        self.harness.drop_at(to);
        self.harness.run_steps(40);
    }

    fn drag_world(&mut self, from: [f32; 2], to: [f32; 2]) {
        let [from, to] = [from, to].map(|[x, up]| self.editor().screen_position(x, up));
        self.drag(from, to);
    }

    fn click_first(&mut self, role: egui::accesskit::Role, label: &str) {
        let mut found = self.harness.get_all_by_role_and_label(role, label);
        found.next().unwrap().click();
    }

    /// Waits for a project to be read.
    fn opened(&mut self) {
        for _ in 0..500 {
            self.harness.run_steps(1);
            if self.editor().opening.is_none() {
                return self.harness.run_steps(3);
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("it should have been opened by now");
    }

    fn press(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.run_steps(3);
    }

    /// Panels may have buttons of the same name, but the menu is where the
    /// pointer is.
    fn press_in_menu(&mut self, label: &str) {
        let pointer = self.harness.ctx.pointer_latest_pos().unwrap();
        let screen = self.harness.ctx.content_rect();
        let all = self.harness.get_all_by_label_contains(label);
        // Those with shortcuts say so as well.
        let keys = ["Ctrl+", "Shift+", "Delete", "A"];
        let is_it = |text: &str| {
            let rest = text.strip_prefix(label);
            rest.is_some_and(|r| r.is_empty() || keys.iter().any(|k| r.trim().starts_with(k)))
        };
        let all = all.filter(|n| {
            is_it(
                &egui_kittest::kittest::NodeT::accesskit_node(n)
                    .label()
                    .unwrap_or_default(),
            )
        });
        let all = all.filter(|n| screen.contains_rect(n.rect()));
        let away = |r: egui::Rect| r.distance_to_pos(pointer);
        let nearest = all.min_by(|a, b| away(a.rect()).total_cmp(&away(b.rect())));
        nearest.unwrap().click();
        self.harness.run_steps(3);
    }

    /// Lets the engine catch up, then renders.
    fn screenshot(&mut self, name: &str) -> image::RgbaImage {
        thread::sleep(Duration::from_millis(400));
        self.harness.run_steps(3);
        let picture = self.harness.render().unwrap();
        if let Some(dir) = std::env::var_os("CRAPTRIX_SCREENSHOTS") {
            picture
                .save(Path::new(&dir).join(format!("{name}.png")))
                .unwrap();
        }
        picture
    }
}

/// The third par.
const PAR: usize = 12;
/// Their group.
const PARS: usize = 3;

#[test]
fn drags_fixtures_and_undoes() {
    let mut s = open("drag");
    let before = s.editor().document.text().to_owned();
    // The third par is at x = -1.2. Only it moves, by a distance from its spot.
    s.drag_world([-1.2, -4.0], [-0.17, -2.96]);
    assert_eq!(s.editor().selection, Selection::fixture(PAR));
    let position = |s: &Setup| s.editor().document.project.fixtures[PAR].position;
    assert_eq!(position(&s), [1.0, 1.0], "it should snap to 0.1 m");
    s.screenshot("dragged");

    s.harness.key_press(Key::ArrowLeft);
    s.harness.run_steps(2);
    assert_eq!(position(&s), [0.9, 1.0]);

    for _ in 0..2 {
        s.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
        s.harness.run_steps(2);
    }
    assert_eq!(s.editor().document.text(), before);
    s.harness
        .key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z);
    s.harness.run_steps(2);
    assert_eq!(position(&s), [1.0, 1.0]);
}

#[test]
fn moves_whole_groups() {
    let mut s = open("whole");
    s.quick_click(-1.2, -4.0, Modifiers::NONE);
    s.quick_click(-1.2, -4.0, Modifiers::NONE);
    assert_eq!(s.editor().selection, Selection::Group(PARS));
    s.harness.run_steps(40);
    s.drag_world([-1.2, -4.0], [-1.2, -3.0]);
    let up = |s: &Setup| s.editor().document.project.groups[PARS].position;
    assert_eq!(up(&s), [0.0, -3.0]);

    // Selecting all of them one by one comes to the same.
    s.harness.state_mut().selection = Selection::Fixtures((10..16).collect());
    s.harness.key_press(Key::ArrowDown);
    s.harness.run_steps(2);
    assert_eq!(up(&s), [0.0, -3.1]);
    assert_eq!(s.editor().document.project.fixtures[PAR].position, [0.0; 2]);
}

/// Anticlockwise, on screen.
fn quarter_turn(center: egui::Pos2, from: egui::Pos2) -> egui::Pos2 {
    let away = from - center;
    center + egui::vec2(away.y, -away.x)
}

#[test]
fn rotates_from_outside_a_corner() {
    let mut s = open("rotate");
    s.click(-1.2, -4.0, Modifiers::NONE);
    let center = s.editor().screen_position(-1.2, -4.0);
    let handle = s.editor().rotate_handle().unwrap();
    s.harness.hover_at(handle);
    s.harness.run_steps(1);
    s.screenshot("turning");
    s.drag(handle, quarter_turn(center, handle));
    let fixture = &s.editor().document.project.fixtures[PAR];
    assert_eq!((fixture.rotation, fixture.position), (90.0, [0.0; 2]));
}

#[test]
fn groups_without_moving_anything() {
    let mut s = open("group");
    s.click(-6.0, 1.0, Modifiers::NONE);
    s.click(-1.2, -4.0, Modifiers::SHIFT);
    assert_eq!(
        s.editor().selection,
        Selection::Fixtures(BTreeSet::from([8, PAR]))
    );
    let corners = |s: &Setup| -> Vec<glam::Vec3> {
        let build = &s.editor().document.build;
        build.fixtures.iter().flat_map(|f| f.corners).collect()
    };
    let before = corners(&s);
    s.harness.state_mut().add_group();
    s.harness.run_steps(3);
    assert_eq!(s.editor().selection, Selection::Group(4));
    s.screenshot("group");
    let check = |s: &Setup| {
        for i in [8, PAR] {
            for (a, b) in before[i * 4..i * 4 + 4].iter().zip(&corners(s)[i * 4..]) {
                assert!(a.abs_diff_eq(*b, 1e-3), "{a} became {b}");
            }
        }
    };
    check(&s);
    s.harness.state_mut().ungroup();
    let project = &s.editor().document.project;
    assert_eq!(
        (project.groups.len(), &project.fixtures[8].group),
        (4, &None)
    );
    check(&s);
}

#[test]
fn builds_and_patches_a_fixture() {
    let mut s = open("build");
    s.harness.state_mut().add_fixture("par-rgbw");
    s.harness.run_steps(3);
    s.press("Circle");
    s.harness.run_steps(3);
    let document = &s.editor().document;
    assert!(matches!(
        document.project.groups[4].arrangement,
        Some(Arrangement::Circle { .. })
    ));
    assert_eq!(document.project.fixtures.len(), 20);
    assert!(document.build.patch.is_ok());
    assert!(document.is_dirty());

    // All four of them are patched already, but could go elsewhere.
    assert_eq!(document.build.patch.as_ref().unwrap().warnings, []);
    s.press("Patch");
    s.press("Next free universe");
    let first = |s: &Setup| {
        let fixtures = &s.editor().document.project.fixtures;
        fixtures[PAR + 4].address.map(|a| a.to_string())
    };
    assert_eq!(first(&s).as_deref(), Some("5.1"));
    s.press("Unpatch");
    assert_eq!(first(&s), None);
    s.press("Next free address");
    assert_eq!(first(&s).as_deref(), Some("1.481"));

    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    s.harness.run_steps(3);
    assert!(!s.editor().document.is_dirty());
    let saved = std::fs::read_to_string(s.dir.join("project.toml")).unwrap();
    assert!(saved.contains("# LED panels on either side"));
    assert!(saved.contains("name = \"par-rgbw\""));
}

#[test]
fn typing_doesnt_trigger_shortcuts() {
    let mut s = open("typing");
    s.click(-1.2, -4.0, Modifiers::NONE);
    // The sheet has one too, but the inspector is further right.
    let names = s
        .harness
        .get_all_by_role_and_label(egui::accesskit::Role::TextInput, "Name");
    let field = names.max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()));
    let field = field.unwrap();
    field.click();
    s.harness.run_steps(3);
    s.harness.key_press(Key::End);
    s.harness.key_press(Key::Backspace);
    s.harness.event(egui::Event::Text("if".into()));
    s.harness.run_steps(3);
    assert!(!s.editor().identify);
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    let document = &s.editor().document;
    assert_eq!(document.project.fixtures[PAR].name, "par if");
    assert!(document.build.patch.is_ok());
}

#[test]
fn shows_video_and_identifies() {
    let mut s = open("video");
    let picture = s.screenshot("overview");
    let at = |s: &Setup, picture: &image::RgbaImage, x: f32, up: f32| {
        let p = s.editor().screen_position(x, up);
        picture.get_pixel(p.x as u32, p.y as u32).0
    };
    // The pattern is colourful behind the fixtures as well as on them.
    let colorful = |p: [u8; 4]| p[..3].iter().max().unwrap() - p[..3].iter().min().unwrap() > 30;
    assert!(colorful(at(&s, &picture, -5.0, 3.5)));
    assert!(colorful(at(&s, &picture, 6.03, 1.03)));

    s.click(6.0, 1.0, Modifiers::NONE);
    s.press("Identify");
    let mut seen = BTreeSet::new();
    let started = Instant::now();
    while seen.len() < 2 && started.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(30));
        s.harness.run_steps(1);
        let editor = s.editor();
        let pixels = editor.document.build.fixtures[9].pixels.clone();
        let frame = lock(&editor.shared.frame).clone();
        let colors = &frame.colors[pixels.start as usize..pixels.end as usize];
        for flash in [0.0, 1.0] {
            if colors.iter().all(|c| c[..3] == [flash; 3]) {
                seen.insert(flash as u8);
            }
        }
        assert!(frame.universes.is_empty(), "output is off");
    }
    assert_eq!(seen, BTreeSet::from([0, 1]));
}

#[test]
fn asks_before_losing_edits() {
    let mut s = open("closing");
    s.harness.state_mut().add_fixture("nothing-like-this");
    s.harness.run_steps(2);
    s.press("1 error, 1 warning");
    s.harness
        .get_all_by_label_contains("nothing-like-this")
        .next()
        .unwrap();
    s.press("1 error, 1 warning");
    let commands = |s: &Setup| {
        let viewports = &s.harness.output().viewport_output;
        viewports[&egui::ViewportId::ROOT].commands.clone()
    };
    // One event at a time, as only the last frame's commands can be seen.
    s.harness.event(egui::Event::Key {
        key: Key::Q,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::COMMAND,
    });
    s.harness.step();
    let sent = commands(&s);
    assert!(sent.contains(&ViewportCommand::Close), "{sent:?}");
    // Which the window system answers with a request to close.
    let viewports = &mut s.harness.input_mut().viewports;
    let window = viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    window.events.push(egui::ViewportEvent::Close);
    s.harness.step();
    let sent = commands(&s);
    assert!(sent.contains(&ViewportCommand::CancelClose), "{sent:?}");
    let viewports = &mut s.harness.input_mut().viewports;
    let window = viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
    window.events.clear();
    s.harness.run_steps(3);
    s.screenshot("closing");
    s.press("Cancel");
    assert!(!s.editor().may_close && !s.editor().asking.is_some());
    // Forced to quit.
    eframe::App::on_exit(s.harness.state_mut());
    let rescued = std::fs::read_to_string(s.dir.join("project.toml.unsaved")).unwrap();
    assert!(rescued.contains("nothing-like-this"));
}

fn mode<'a>(s: &'a Setup, profile: &str) -> &'a Mode {
    &s.editor().document.profiles[profile]
        .as_ref()
        .unwrap()
        .modes[0]
}

impl Setup {
    /// Picks from a drop-down list.
    fn choose(&mut self, field: &str, option: &str) {
        let role = egui::accesskit::Role::ComboBox;
        self.harness.get_by_role_and_label(role, field).click();
        self.harness.run_steps(3);
        self.press(option);
    }
}

#[test]
fn makes_a_profile_from_scratch() {
    let mut s = open("new-profile");
    s.press("Profiles");
    s.harness.get_by_label("Add").click();
    s.harness.run_steps(3);
    s.press("Single light");
    assert_eq!(s.editor().selection, Selection::Profile("light".into()));

    // An RGBWA and UV light with a dimmer first, in 16 bit.
    s.harness.get_by_label("Order").scroll_to_me();
    s.harness.run_steps(40);
    s.harness.get_by_label("Order").click();
    s.harness.run_steps(3);
    s.press("RGBWA + UV");
    s.choose("Resolution", "16 bit");
    let width = s.editor().profile_area().width();
    for name in ["White", "Amber", "UV"] {
        let button = s.harness.get_all_by_label(name).next().unwrap().rect();
        assert!(button.right() < 1360.0 && button.height() < 30.0, "{name}");
    }
    s.press("Add channel before");
    s.press("Dimmer, at full");
    assert_eq!(s.editor().profile_area().width(), width);
    let light = mode(&s, "light");
    assert_eq!(light.components.len(), 6);
    assert_eq!(light.bit_depth, BitDepth::Sixteen);
    assert_eq!(
        (light.before[0].value, &*light.before[0].name),
        (255, "Dimmer")
    );
    s.harness.get_by_label("Channels: 13");
    s.screenshot("profile-light");

    assert!(width >= 840.0, "the inspector was pushed wider");
    s.harness.get_by_label("Add to rig").scroll_to_me();
    s.harness.run_steps(40);
    s.press("Add to rig");
    assert_eq!(s.editor().workspace, Workspace::Patch);
    s.press("Add");
    let document = &s.editor().document;
    assert_eq!(document.project.fixtures[16].profile, "light");
    assert!(document.build.patch.is_ok());
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    s.harness.run_steps(3);
    assert!(s.dir.join("profiles/light.toml").exists());
}

#[test]
fn draws_a_profile_by_hand() {
    let mut s = open("points");
    s.harness.state_mut().open_profile("bar-60-rgbw", 0);
    s.harness.run_steps(3);
    s.screenshot("profile-bar");
    s.harness.state_mut().open_profile("panel-16x16", 0);
    s.harness.run_steps(3);
    s.screenshot("profile-panel");
    assert!(!s.editor().document.is_dirty(), "looking changes nothing");

    s.harness.get_by_label("Add").click();
    s.harness.run_steps(3);
    s.press("Ring");
    s.choose("Layout", "Points");
    let points = |s: &Setup| match &mode(s, "ring").layout {
        Layout::Points { points, .. } => points.iter().map(|p| p.at).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(points(&s).len(), 24);
    assert_eq!(points(&s)[0], [0.0, 50.0]);

    // Millimetres, but the canvas works in metres.
    let place = |s: &Setup, x: f32, up: f32| s.editor().profile_position(x, up);
    let (from, to) = (place(&s, 0.0, 50.0), place(&s, 20.3, 9.6));
    s.drag(from, to);
    assert_eq!(points(&s)[0], [20.0, 10.0]);
    s.harness.key_press(Key::ArrowUp);
    s.harness.run_steps(2);
    assert_eq!(points(&s)[0], [20.0, 11.0]);
    let layout = &mode(&s, "ring").layout;
    let sixth = layout.cells()[6];
    assert!(sixth.angle.abs() > 1.5, "it still faces outwards");
    s.screenshot("profile-points");
    s.harness.key_press(Key::Delete);
    s.harness.run_steps(2);
    assert_eq!(points(&s).len(), 23);

    let pos = place(&s, -10.0, -10.0);
    for _ in 0..2 {
        for pressed in [true, false] {
            let button = egui::PointerButton::Primary;
            s.harness.hover_at(pos);
            s.harness.event(egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
    }
    s.harness.run_steps(3);
    assert_eq!(points(&s).last(), Some(&[-10.0, -10.0]));

    for (kind, count) in [("Matrix", 25), ("Line", 25), ("Ring", 25)] {
        s.choose("Layout", kind);
        assert_eq!(mode(&s, "ring").layout.count(), count, "{kind}");
        assert!(s.editor().document.error.is_none());
    }
    s.screenshot("profile-ring");
}

#[test]
fn modes_are_followed_by_their_fixtures() {
    let mut s = open("modes");
    s.click(-1.2, -4.0, Modifiers::NONE);
    s.press("Patch");
    s.press("Universes");
    s.choose("Mode", "4 channel");
    s.press("Edit");
    assert_eq!(s.editor().selection, Selection::Profile("par-rgbw".into()));
    s.press("Add mode");
    s.press("Delete mode");
    let modes = &s.editor().document.profiles["par-rgbw"];
    assert_eq!(modes.as_ref().unwrap().modes.len(), 2);
    let used = |s: &Setup| s.editor().document.project.fixtures[PAR].mode.clone();
    assert_eq!(used(&s).as_deref(), Some("4 channel"));
    s.harness.state_mut().open_profile("par-rgbw", 1);
    s.harness.run_steps(3);
    s.press("Delete mode");
    assert_eq!(used(&s), None, "back to the first");
    assert!(s.editor().document.build.patch.is_ok());
}

#[test]
fn patches_a_rig_without_touching_a_file() {
    let dir = std::env::temp_dir().join(format!("craptrix-scratch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("mine.toml");
    let mut s = start(dir, &path);
    let menu = |s: &mut Setup, button: &str, item: &str| {
        s.harness.get_by_label(button).click();
        s.harness.run_steps(3);
        s.press(item);
    };
    s.press("Profiles");
    menu(&mut s, "Add", "Pixel bar");
    s.press("Add to rig");
    assert_eq!(s.editor().workspace, Workspace::Patch);
    s.press("Add");
    // The patch stands on its own, and where it goes can wait.
    let patch = s.editor().document.build.patch.clone().unwrap();
    assert_eq!((&patch.universes[..], patch.outputs.len()), (&[1][..], 0));
    s.press("Patch");
    s.press("Nodes");
    menu(&mut s, "Add", "sACN");
    assert_eq!(s.editor().titled, "Craptrix - mine.toml — Edited");
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::S);
    s.harness.run_steps(3);
    assert!(!s.editor().document.is_dirty());
    assert_eq!(s.editor().titled, "Craptrix - mine.toml");

    // As `run` would load it.
    let mut watcher = crate::show::Watcher::new(path, Default::default());
    let show = watcher.load().unwrap();
    assert_eq!(show.patch.pixels.len(), 60);
    assert_eq!(show.patch.outputs[0].feeds[0].sent_as, 1);
    assert_eq!(show.patch.outputs[0].route.address, None);
    assert!(show.patch.warnings.is_empty(), "{:?}", show.patch.warnings);
}

#[test]
fn edits_many_at_once_in_the_sheet() {
    let mut s = open("sheet");
    s.press("Patch");
    s.press("Fixture sheet");
    let filter = s.harness.get_by_role(egui::accesskit::Role::TextInput);
    filter.click();
    s.harness.run_steps(2);
    s.harness.event(egui::Event::Text("par-rgbw".into()));
    s.harness.run_steps(2);
    s.press("Select all");
    let pars: BTreeSet<usize> = (10..16).collect();
    assert_eq!(s.editor().selection, Selection::Fixtures(pars.clone()));
    s.screenshot("sheet");

    // The same field in every row, of which any will do.
    let role = egui::accesskit::Role::ComboBox;
    let sheet = |s: &mut Setup, column: &str, option: &str| {
        s.click_first(role, column);
        s.harness.run_steps(3);
        s.press(option);
    };
    sheet(&mut s, "Mode", "4 channel");
    let project = s.editor().document.project.clone();
    for (i, fixture) in project.fixtures.iter().enumerate() {
        let want = pars.contains(&i).then_some("4 channel");
        assert_eq!(fixture.mode.as_deref(), want);
    }
    // Groups are for the stage, which has a sheet too.
    s.press("Stage");
    s.press("Position sheet");
    s.screenshot("stage-sheet");
    sheet(&mut s, "Group", "burst");
    let document = &s.editor().document;
    assert_eq!(groups::on_spots(&document.project, "burst").len(), 14);
    s.press("Patch");

    // Typing an address for all of them.
    let role = egui::accesskit::Role::TextInput;
    s.click_first(role, "Address");
    s.harness.run_steps(2);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.harness.event(egui::Event::Text("50/1".into()));
    s.harness.run_steps(2);
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    let build = &s.editor().document.build;
    let first = |name: &str| {
        let mut segments = build.segments.iter();
        segments
            .find(|s| s.fixture == name)
            .unwrap()
            .first
            .to_string()
    };
    assert_eq!([first("par 1"), first("par 2")], ["50.1", "50.5"]);
    assert_eq!(first("burst 8"), "4.241");
    assert!(build.patch.is_ok(), "{:?}", build.patch);
    s.screenshot("sheet-patched");
}

#[test]
fn sheet_and_canvas_share_the_selection() {
    let mut s = open("select");
    s.press("Position sheet");
    let row = |s: &mut Setup, name: &str, modifiers: Modifiers| {
        // The sheet is below the list of the rig, and further right.
        let nodes = s.harness.get_all_by_label(name);
        let node = nodes.max_by(|a, b| a.rect().top().total_cmp(&b.rect().top()));
        let pos = node.unwrap().rect().center();
        s.harness.hover_at(pos);
        for pressed in [true, false] {
            let button = egui::PointerButton::Primary;
            let event = egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            };
            s.harness.event_modifiers(event, modifiers);
        }
        s.harness.run_steps(40);
    };
    row(&mut s, "burst 2", Modifiers::NONE);
    assert_eq!(s.editor().selection, Selection::fixture(1));
    row(&mut s, "burst 4", Modifiers::SHIFT);
    assert_eq!(s.editor().selection, Selection::Fixtures((1..4).collect()));

    // One further down than fits gets scrolled to.
    assert!(s.harness.query_by_label("panel 2").is_none());
    s.click(6.0, 1.0, Modifiers::NONE);
    assert_eq!(s.editor().selection, Selection::fixture(9));
    let role = egui::accesskit::Role::TextInput;
    let found = s.harness.get_all_by_role_and_label(role, "Name").count();
    assert_eq!(found, 2, "one in the sheet and one in the inspector");
}

#[test]
fn the_view_follows_the_window() {
    let mut s = open("resize");
    let middle = |s: &Setup| s.editor().canvas_area().center();
    let scale = |s: &Setup| {
        let editor = s.editor();
        editor.screen_position(1.0, 0.0).x - editor.screen_position(0.0, 0.0).x
    };
    let resize = |s: &mut Setup, width: f32, height: f32| {
        s.harness.set_size(egui::vec2(width, height));
        s.harness.run_steps(8);
    };
    // Everything is in view to begin with, and stays so.
    let fitted = scale(&s);
    resize(&mut s, 2000.0, 1300.0);
    assert!(scale(&s) > fitted * 1.3);
    assert!(s.editor().screen_position(0.0, 0.0).distance(middle(&s)) < 1.0);
    s.screenshot("resized");
    resize(&mut s, 1000.0, 700.0);
    assert!(scale(&s) < fitted);
    let area = s.editor().canvas_area();
    for (x, up) in [(-8.0, -4.5), (8.0, 4.5)] {
        assert!(area.contains(s.editor().screen_position(x, up)));
    }

    // Somewhere else, the same spot stays in the middle.
    resize(&mut s, 1360.0, 860.0);
    s.harness.hover_at(middle(&s));
    s.harness.run_steps(1);
    s.harness.event(egui::Event::Zoom(2.0));
    s.harness.run_steps(3);
    let from = middle(&s);
    s.harness.state_mut().pan_by(egui::vec2(120.0, 60.0));
    s.harness.run_steps(3);
    let (zoomed, offset) = (scale(&s), s.editor().screen_position(0.0, 0.0) - from);
    resize(&mut s, 1700.0, 1200.0);
    let grown = scale(&s) / zoomed;
    assert!(grown > 1.1, "{grown}");
    let now = s.editor().screen_position(0.0, 0.0) - middle(&s);
    assert!((now - offset * grown).length() < 1.0, "{now} from {offset}");
    resize(&mut s, 1360.0, 860.0);
    assert!((scale(&s) - zoomed).abs() < 0.01, "and back again");
}

#[test]
fn switches_a_node_between_protocols() {
    let mut s = open("protocol");
    s.press("Patch");
    s.press("Nodes");
    s.choose("Protocol", "sACN");
    let node = |s: &Setup| s.editor().document.project.nodes[0].clone();
    let sent =
        |s: &Setup| s.editor().document.build.patch.as_ref().unwrap().outputs[0].feeds[0].sent_as;
    assert_eq!(sent(&s), 1);
    s.screenshot("node");

    let role = egui::accesskit::Role::TextInput;
    let type_address = |s: &mut Setup, text: &str| {
        s.click_first(role, "Address");
        s.harness.run_steps(2);
        s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        s.harness.key_press(Key::Backspace);
        s.harness.event(egui::Event::Text(text.into()));
        s.harness.run_steps(2);
        s.harness.key_press(Key::Enter);
        s.harness.run_steps(3);
    };
    type_address(&mut s, "");
    assert_eq!(node(&s).address, None);
    s.screenshot("node-everyone");
    type_address(&mut s, "10.0.0.9");
    assert_eq!(node(&s).address, Some([10, 0, 0, 9].into()));
    s.press("On");
    assert!(!node(&s).enabled);
    s.choose("Protocol", "Art-Net");
    assert_eq!(sent(&s), 0);
    s.screenshot("node-artnet");
}

#[test]
fn nodes_get_ports_of_their_own() {
    let mut s = open("ports");
    s.press("Patch");
    s.press("Nodes");
    s.press("Every universe");
    let ports = |s: &Setup| -> Vec<(u16, Option<u16>)> {
        let node = &s.editor().document.project.nodes[0];
        let ports = node.ports.iter().flatten();
        ports.map(|p| (p.universe, p.sent_as)).collect()
    };
    let patch = s.editor().document.build.patch.clone().unwrap();
    let start: Vec<_> = patch.universes.iter().map(|u| (*u, None)).collect();
    assert_eq!(ports(&s), start, "carries on as it was");

    // Two nodes that both count from the same number.
    s.harness.state_mut().document.edit(None, |d| {
        let port = |universe, sent_as| Port { universe, sent_as };
        edit::set_ports(d, 0, Some(&[port(3, Some(0))]));
    });
    let role = egui::accesskit::Role::SpinButton;
    s.click_first(role, "Ports");
    s.harness.run_steps(2);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.harness.event(egui::Event::Text("12".into()));
    s.harness.run_steps(2);
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    let want: Vec<_> = (0..12).map(|i| (3 + i, Some(i))).collect();
    assert_eq!(ports(&s), want);
    s.screenshot("ports");
    s.press("Every universe");
    assert_eq!(s.editor().document.project.nodes[0].ports, None);
}

#[test]
fn inserts_many_at_once() {
    let mut s = open("insert");
    let fixtures = |s: &Setup| s.editor().document.project.fixtures.clone();
    let before = fixtures(&s).len();
    s.press("Patch");
    s.press("Add fixtures");
    s.harness
        .state_mut()
        .insert
        .as_mut()
        .unwrap()
        .set("par-rgbw", "wash 3", 5, "30.1");
    s.harness.run_steps(3);
    // Somebody is there already.
    s.harness.get_by_label("par 1 is in the way");
    s.screenshot("insert-clash");
    s.harness
        .state_mut()
        .insert
        .as_mut()
        .unwrap()
        .set("par-rgbw", "wash 3", 5, "60.500");
    s.harness.run_steps(3);
    s.screenshot("insert");
    s.press("Add");
    let new = fixtures(&s).split_off(before);
    let shown: Vec<String> = new
        .iter()
        .map(|f| format!("{} {} {}", f.id, f.name, f.address.unwrap()))
        .collect();
    assert_eq!(
        shown,
        [
            "17 wash 3 60.500",
            "18 wash 4 61.1",
            "19 wash 5 61.9",
            "20 wash 6 61.17",
            "21 wash 7 61.25"
        ]
    );
    let document = &s.editor().document;
    assert_eq!(document.project.groups.last().unwrap().name, "wash");
    assert!(document.build.patch.is_ok());
}

#[test]
fn drags_fixtures_between_universes() {
    let mut s = open("universes");
    s.press("Patch");
    s.press("Universes");
    s.harness.run_steps(3);
    let drag = |s: &mut Setup, from: &str, to: &str| {
        let view = &s.editor().universe_view;
        let (from, to) = (view.screen_position(from), view.screen_position(to));
        s.drag(from, to);
    };
    let at = |s: &Setup, i: usize| {
        let address = s.editor().document.project.fixtures[i].address;
        address.map_or("none".into(), |a| a.to_string())
    };
    s.screenshot("universes");
    // Held by its 11th channel. It has 240.
    drag(&mut s, "4.251", "4.271");
    assert_eq!(at(&s, 7), "4.261");
    assert_eq!(s.editor().selection, Selection::fixture(7));
    // By a single channel, both beside another and back again.
    drag(&mut s, "4.271", "4.251");
    drag(&mut s, "4.251", "4.252");
    assert_eq!(at(&s, 7), "4.242");
    drag(&mut s, "4.252", "4.251");
    assert_eq!(at(&s, 7), "4.241");
    // It isn't cut by the end of a universe.
    drag(&mut s, "4.241", "4.300");
    assert_eq!(at(&s, 7), "4.273");
    s.harness.state_mut().document.undo();

    // Onto others is possible, but shows up.
    drag(&mut s, "4.241", "3.101");
    assert_eq!(at(&s, 7), "3.101");
    assert!(s.editor().document.build.patch.is_err());
    s.screenshot("universes-clash");
    s.harness.state_mut().document.undo();

    // Two at once, with a box around them, to another universe.
    drag(&mut s, "4.500", "4.200");
    let both = Selection::Fixtures([6, 7].into());
    assert_eq!(s.editor().selection, both);
    drag(&mut s, "4.1", "1.1");
    assert_eq!([at(&s, 6), at(&s, 7)], ["1.1", "1.241"]);
    s.harness.state_mut().document.undo();
    s.harness.run_steps(3);

    // By keyboard, which leaves them where they stand.
    let place = s.editor().document.project.fixtures[7].position;
    s.harness.state_mut().selection = Selection::fixture(7);
    s.harness.key_press(Key::ArrowDown);
    s.harness.key_press(Key::ArrowLeft);
    s.harness.run_steps(3);
    assert_eq!(at(&s, 7), "4.272");
    assert_eq!(s.editor().document.project.fixtures[7].position, place);

    // Off the grid to unpatch, and back on from there.
    let chips = s.harness.get_by_label("Not patched").rect().center();
    let from = s.editor().universe_view.screen_position("4.272");
    s.drag(from, chips);
    assert_eq!(at(&s, 7), "none");
    let names = s.harness.get_all_by_label("burst 8");
    let chip = names.min_by(|a, b| a.rect().left().total_cmp(&b.rect().left()));
    let chip = chip.unwrap().rect().center();
    let to = s.editor().universe_view.screen_position("4.241");
    s.drag(chip, to);
    assert_eq!(at(&s, 7), "4.241");
    assert!(s.editor().document.build.patch.is_ok());
    // In the middle of a drag.
    let view = &s.editor().universe_view;
    let (from, to) = (view.screen_position("4.241"), view.screen_position("2.500"));
    s.harness.hover_at(from);
    s.harness.run_steps(1);
    s.harness.drag_at(from);
    s.harness.run_steps(1);
    for t in [0.5, 1.0] {
        s.harness.hover_at(from.lerp(to, t));
        s.harness.run_steps(2);
    }
    // It goes on showing what is sent, and nothing is sent any differently.
    let picture = s.screenshot("universes-drag");
    s.harness.run_steps(3);
    let later = s.screenshot("universes-drag");
    assert_ne!(picture, later, "levels should keep moving");
    assert_eq!(at(&s, 7), "4.241");
    s.harness.key_press(Key::Escape);
    s.harness.run_steps(2);
    s.harness.drop_at(to);
    s.harness.run_steps(3);
    assert_eq!(at(&s, 7), "4.241", "never mind");
}

#[test]
fn the_list_of_universes_works_with_the_grids() {
    let mut s = open("list");
    s.press("Patch");
    s.press("Universes");
    let at = |s: &Setup, i: usize| {
        let address = s.editor().document.project.fixtures[i].address;
        address.map_or("none".into(), |a| a.to_string())
    };
    // With the rig above it, from line to line.
    let view = &s.editor().universe_view;
    let (from, to) = (view.list_position("4.300"), view.list_position("11.350"));
    s.drag(from, to);
    let landed = at(&s, 7);
    assert!(landed.starts_with("11.2"), "{landed}");
    s.harness.state_mut().document.undo();
    s.harness.run_steps(3);

    // Double-clicking puts what is selected there.
    s.harness.state_mut().selection = Selection::fixture(PAR);
    s.harness.run_steps(3);
    let pos = s.editor().universe_view.list_position("11.400");
    s.harness.hover_at(pos);
    for _ in 0..2 {
        s.harness.drag_at(pos);
        s.harness.run_steps(1);
        s.harness.drop_at(pos);
        s.harness.run_steps(1);
    }
    s.harness.run_steps(40);
    assert_eq!(at(&s, PAR), "11.400");
    s.harness.state_mut().document.undo();

    // From a grid to a line that the grids are nowhere near.
    // Clicking the list had it scroll to 11.
    s.harness.state_mut().universe_view.reveal(1);
    s.harness.run_steps(3);
    let view = &s.editor().universe_view;
    let (from, to) = (view.screen_position("1.241"), view.list_position("11.260"));
    s.drag(from, to);
    assert_eq!(at(&s, 1), "11.259", "right after the panel");
    s.screenshot("universe-list");
    // Its number brings up the grid.
    let number = s.harness.get_by_label("30");
    number.click();
    s.harness.run_steps(40);
    let grid = s.editor().universe_view.screen_position("30.1");
    assert!((60.0..720.0).contains(&grid.y), "{grid}");
}

#[test]
fn finds_nodes_and_adds_them() {
    use craptrix_output::artnet::{encode_poll_replies, is_poll};
    let mut s = open("found");
    let here = std::net::Ipv4Addr::LOCALHOST;
    let node = std::net::UdpSocket::bind((here, 0)).unwrap();
    node.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    s.harness.state_mut().discovery = Discovery::new(node.local_addr().unwrap().port());
    // The rig has a node at this address already.
    s.harness.state_mut().document.edit(None, |d| {
        edit::set(d, &edit::node(0), "address", "10.0.0.9");
    });
    s.press("Patch");
    s.press("Nodes");
    let mut packet = [0; 100];
    let (length, from) = node.recv_from(&mut packet).unwrap();
    assert!(is_poll(&packet[..length]));
    for reply in encode_poll_replies(here, "stage left", "Eight ports", &[0, 1, 2, 3, 20]) {
        node.send_to(&reply, from).unwrap();
    }
    thread::sleep(Duration::from_millis(50));
    s.harness.run_steps(3);
    s.harness.get_by_label("Art-Net 0 to 3, 20");
    s.screenshot("found");
    // The first is for adding one by hand.
    s.harness.get_all_by_label("Add").last().unwrap().click();
    s.harness.run_steps(3);
    assert_eq!(s.editor().node, 1, "its ports are up next");
    let document = &s.editor().document;
    let added = &document.project.nodes[1];
    assert_eq!(
        (added.name.as_str(), added.address),
        ("stage left", Some(here.into()))
    );
    let ports: Vec<_> = added
        .ports
        .iter()
        .flatten()
        .map(|p| (p.universe, p.sent_as))
        .collect();
    assert_eq!(
        ports,
        [1, 2, 3, 4, 21].map(|u| (u, Some(u - 1))),
        "as the node is set"
    );
    let patch = document.build.patch.as_ref().unwrap();
    let sent: Vec<u16> = patch.outputs[1].feeds.iter().map(|f| f.sent_as).collect();
    assert_eq!(sent, [0, 1, 2, 3, 20]);
    s.harness.get_by_label("All added");
    s.harness.get_by_label("stage left  Art-Net");
    s.harness.get_by_label("Found on the network");
    s.screenshot("found-added");
}

#[test]
fn each_workspace_keeps_to_its_own() {
    let mut s = open("workspaces");
    assert_eq!(s.editor().workspace, Workspace::Stage, "there is a rig");
    let before = s.editor().document.text().to_owned();

    // The zone is all over the stage, but locked there.
    s.drag_world([-7.5, 0.0], [-7.0, 0.5]);
    assert_eq!(s.editor().document.text(), before);
    s.click(-1.2, -4.0, Modifiers::NONE);
    s.screenshot("stage");

    // In Video it is the other way around.
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::Num3);
    s.harness.run_steps(3);
    assert_eq!(s.editor().workspace, Workspace::Video);
    assert_eq!(s.editor().selection, Selection::None);
    assert!(s.editor().is_selected(PAR), "for Identify");
    s.drag_world([-1.2, -4.0], [-0.2, -3.0]);
    assert_eq!(s.editor().selection, Selection::Zone(0));
    let project = s.editor().document.project.clone();
    assert_eq!(project.zones[0].position, [1.0, 1.0]);
    assert_eq!(project.fixtures[PAR].position, [0.0; 2]);
    s.screenshot("video");

    // The fixture is still selected everywhere else.
    s.press("Patch");
    assert_eq!(s.editor().selection, Selection::fixture(PAR));
    s.screenshot("patch");
    s.press("Patch");
    s.press("Nodes");
    s.screenshot("output");
    // Where nothing can delete it, or anything.
    let count = project.fixtures.len();
    s.harness.key_press(Key::Delete);
    s.press("Show");
    s.harness.key_press(Key::Delete);
    s.harness.key_press(Key::ArrowUp);
    s.harness.run_steps(3);
    let project = &s.editor().document.project;
    assert_eq!(project.fixtures.len(), count);
    assert_eq!(project.fixtures[PAR].position, [0.0; 2]);
    assert_eq!(s.editor().selection, Selection::fixture(PAR));
    s.screenshot("show");
}

#[test]
fn arrow_keys_follow_whatever_was_clicked_last() {
    let mut s = open("arrows");
    s.press("Patch");
    s.harness.state_mut().selection = Selection::fixture(2);
    s.harness.run_steps(3);
    let before = s.editor().document.text().to_owned();
    s.harness.key_press(Key::ArrowDown);
    s.harness.run_steps(3);
    assert_eq!(s.editor().selection, Selection::fixture(3));
    s.harness.key_press(Key::ArrowUp);
    s.harness.key_press(Key::ArrowUp);
    s.harness.run_steps(3);
    assert_eq!(s.editor().selection, Selection::fixture(1));
    assert_eq!(s.editor().document.text(), before, "nothing was patched");
}

#[test]
fn typing_counts_when_switching_by_keyboard() {
    let mut s = open("leaving");
    s.click(-1.2, -4.0, Modifiers::NONE);
    s.press("Patch");
    let role = egui::accesskit::Role::TextInput;
    let addresses = s.harness.get_all_by_role_and_label(role, "Address");
    let field = addresses.max_by(|a, b| a.rect().left().total_cmp(&b.rect().left()));
    field.unwrap().click();
    s.harness.run_steps(2);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.harness.event(egui::Event::Text("40.7".into()));
    s.harness.run_steps(2);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::Num2);
    s.harness.run_steps(3);
    assert_eq!(s.editor().workspace, Workspace::Stage);
    let address = s.editor().document.project.fixtures[PAR].address;
    assert_eq!(address.unwrap().to_string(), "40.7");
}

#[test]
fn problems_lead_to_where_they_are_fixed() {
    let mut s = open("problems");
    s.press("Show");
    s.harness.state_mut().document.edit(None, |d| {
        edit::set(d, &edit::fixture(PAR), "address", "4.1");
    });
    // Not even a filter gets in the way.
    s.harness.state_mut().sheet.filter = "panel".into();
    s.harness.run_steps(3);
    s.press("1 error, 1 warning");
    s.screenshot("problems");
    s.press("par 3 overlaps burst 7 at 4.1");
    assert_eq!(s.editor().workspace, Workspace::Patch);
    let both = Selection::Fixtures([6, PAR].into());
    assert_eq!(s.editor().selection, both);
    s.screenshot("problem-found");
    let editor = s.harness.state_mut();
    editor.document.undo();
    for (about, workspace, selection) in [
        (Subject::Zone(0), Workspace::Video, Selection::Zone(0)),
        (Subject::Group(1), Workspace::Stage, Selection::Group(1)),
        // Gone by now, which is no reason to fall over.
        (
            Subject::Placing(vec![999]),
            Workspace::Stage,
            Selection::None,
        ),
    ] {
        editor.go_to_problem(about);
        assert_eq!(
            (editor.workspace, &editor.selection),
            (workspace, &selection)
        );
    }
    editor.go_to_problem(Subject::Node(0));
    assert!(editor.has_nodes());
    editor.go_to_problem(Subject::Profile("par-rgbw".into()));
    assert_eq!(editor.selection, Selection::Profile("par-rgbw".into()));
    s.harness.run_steps(3);
    s.screenshot("profiles");
    s.press("Stage");
    assert_eq!(s.editor().selection, Selection::None);
    s.press("Profiles");
    let open = Selection::Profile("par-rgbw".into());
    assert_eq!(s.editor().selection, open, "still where it was");
}

#[test]
fn blacks_out_even_while_there_are_errors() {
    let mut s = open("blackout");
    s.press("Show");
    s.press("Send to nodes");
    let sent = |s: &mut Setup| {
        thread::sleep(Duration::from_millis(300));
        s.harness.run_steps(3);
        let frame = lock(&s.editor().shared.frame).clone();
        assert!(!frame.universes.is_empty(), "it goes on sending");
        let dark = frame.patch.blacked_out().pack(&frame.colors);
        frame.patch.pack(&frame.colors) == dark
    };
    assert!(!sent(&mut s));
    s.harness.state_mut().document.edit(None, |d| {
        edit::set(d, &edit::fixture(PAR), "address", "4.1");
    });
    s.harness.run_steps(3);
    assert!(s.editor().document.build.patch.is_err());
    s.press("Blackout");
    assert!(sent(&mut s));
    s.screenshot("blackout");
    s.press("Stage");
    s.press("End blackout");
    assert!(!sent(&mut s));
    s.press("Show");
    s.press("Send to nodes");
    thread::sleep(Duration::from_millis(300));
    assert!(lock(&s.editor().shared.frame).universes.is_empty());
}

#[test]
fn menus_do_what_the_keys_do() {
    use super::menu::Command;
    let mut s = open("menus");
    let pick = |s: &mut Setup, command: Command| {
        s.harness.state_mut().picked.push(command);
        s.harness.run_steps(3);
    };
    let count = s.project().fixtures.len();
    s.harness.state_mut().selection = Selection::fixture(8);
    s.harness.run_steps(2);
    pick(&mut s, Command::Press(DUPLICATE));
    assert_eq!(s.project().fixtures.len(), count + 1);
    pick(&mut s, Command::Press(UNDO));
    assert_eq!(s.project().fixtures.len(), count);
    pick(&mut s, Command::Press(REDO));
    assert_eq!(s.project().fixtures.len(), count + 1);
    pick(&mut s, Command::Press(SAVE));
    assert!(!s.editor().document.is_dirty());
    pick(&mut s, Command::Press(SELECT_ALL));
    let all = Selection::Fixtures((0..=count).collect());
    assert_eq!(s.editor().selection, all);
    pick(&mut s, Command::Press(Workspace::Video.shortcut()));
    assert_eq!(s.editor().workspace, Workspace::Video);

    // While typing, they are for the text.
    pick(&mut s, Command::AddFixtures);
    assert_eq!(s.editor().workspace, Workspace::Stage);
    s.harness.run_steps(3);
    s.event(egui::Event::Text("par".into()));
    let search = |s: &Setup| s.editor().insert.as_ref().unwrap().search.clone();
    assert_eq!(search(&s), "par");
    // Text fields only note what to go back to after a pause.
    s.harness.run_steps(90);
    pick(&mut s, Command::Press(SELECT_ALL));
    pick(&mut s, Command::Cut);
    assert_eq!(search(&s), "");
    pick(&mut s, Command::Press(UNDO));
    assert_eq!(search(&s), "par");
    assert_eq!(s.project().fixtures.len(), count + 1);
}

#[test]
fn opens_another_project_in_the_same_window() {
    let mut s = open("switch");
    let old = s.editor().document.path.clone();
    let memory = s.dir.join("memory/workspaces.toml");
    s.harness.state_mut().memory = Some(memory.clone());
    s.harness.state_mut().output = true;
    s.harness.state_mut().selection = Selection::fixture(8);
    s.harness.run_steps(3);

    // A new one is there right away, and gets a file once it is saved.
    let ctx = s.harness.ctx.clone();
    s.harness.state_mut().leave(&ctx, Leaving::New);
    s.harness.run_steps(3);
    assert_eq!(s.editor().document.path, old, "it asks for a name first");
    s.press("Cancel");
    assert_eq!(s.editor().document.path, old);
    s.harness.state_mut().leave(&ctx, Leaving::New);
    s.harness.run_steps(3);
    s.press("Create");
    s.opened();
    assert!(s.editor().document.is_untitled);
    assert_eq!(
        s.project().sources["main"],
        Source::Pattern {
            look: Look::Rainbow
        }
    );
    assert_eq!(s.editor().titled, "Craptrix - Untitled");
    s.screenshot("untitled");
    thread::sleep(DISK_CHECK);
    s.harness.run_steps(3);
    assert!(s.project().fixtures.is_empty() && !s.editor().document.is_dirty());
    assert!(s.editor().recent.is_empty(), "it has no file to open");
    let add = |s: &mut Setup, name: &str| {
        let mode = "[[modes]]\nname = \"rgb\"\nlayout = { type = \"line\", count = 1, pitch = 10 }";
        s.harness.state_mut().document.add_profile(name, mode);
    };
    add(&mut s, "mine");
    assert!(s.editor().document.is_dirty());
    s.harness.state_mut().leave(&ctx, Leaving::New);
    s.harness.run_steps(3);
    s.harness.get_by_label("Save your changes to Untitled?");
    s.press("Cancel");
    let new = s.dir.join("other/new.toml");
    std::fs::create_dir_all(new.parent().unwrap()).unwrap();
    assert!(s.harness.state_mut().save_as(&new));
    s.harness.run_steps(3);
    let new = new.canonicalize().unwrap();
    assert_eq!(s.editor().document.path, new);
    assert!(new.with_file_name("profiles").join("mine.toml").exists());
    assert!(!s.editor().document.is_untitled && !s.editor().document.is_dirty());
    assert!(!memory.with_file_name("Untitled").exists());
    assert_eq!(s.editor().selection, Selection::None);
    assert!(s.editor().sent.1, "still sending");
    assert!(s.editor().message.is_none(), "{:?}", s.editor().message);

    // Unsaved edits are asked about first.
    let edit = |s: &mut Setup| {
        let editor = s.harness.state_mut();
        editor.document.edit(None, |d| edit::set(d, &[], "fps", 30));
    };
    let back = Leaving::OpenThis(old.clone());
    edit(&mut s);
    s.harness.state_mut().leave(&ctx, back.clone());
    s.harness.run_steps(3);
    s.press("Cancel");
    assert_eq!(s.editor().document.path, new);
    s.harness.state_mut().leave(&ctx, back);
    s.harness.run_steps(3);
    s.press("Don't save");
    s.opened();
    assert_eq!(s.editor().document.path, old);
    assert_eq!(s.editor().recent, [old.clone(), new.clone()]);
    assert!(!std::fs::read_to_string(&new).unwrap().contains("30"));
    assert_eq!(s.project().fixtures.len(), 16);

    // What can't be read changes nothing.
    let broken = s.dir.join("broken.toml");
    std::fs::write(&broken, "fixtures = 3").unwrap();
    for path in [broken, s.dir.join("gone.toml")] {
        s.harness.state_mut().open(&path);
        s.opened();
        assert!(s.harness.state_mut().message.take().is_some());
        assert_eq!(s.editor().document.path, old);
    }
    s.harness.state_mut().forget_recent();
    let list = memory.with_file_name("recent.toml");
    assert!(super::files::recent(&list).is_empty());
}

#[test]
fn saves_somewhere_else_with_its_profiles() {
    let mut s = open("save-as");
    let old = s.editor().document.path.clone();
    let before = std::fs::read_to_string(&old).unwrap();
    s.harness
        .state_mut()
        .document
        .edit(None, |d| edit::set(d, &[], "fps", 30));
    let copy = s.dir.join("copy/show.toml");
    std::fs::create_dir_all(copy.parent().unwrap()).unwrap();
    assert!(
        s.harness.state_mut().save_as(&copy),
        "{:?}",
        s.editor().message
    );
    let copy = copy.canonicalize().unwrap();
    assert_eq!(s.editor().document.path, copy);
    assert!(!s.editor().document.is_dirty());
    assert_eq!(std::fs::read_to_string(&old).unwrap(), before);
    let again = Document::open(&copy).unwrap();
    assert_eq!(*again.project, *s.project());
    assert_eq!(again.project.fps, 30.0);
    s.ok();
    // Undo goes on, in the new place.
    s.harness.state_mut().document.undo();
    assert_eq!(s.project().fps, 40.0);
    assert!(s.editor().document.is_dirty());

    // Nobody else's profiles are written over.
    let taken = s.dir.join("taken");
    std::fs::create_dir_all(taken.join("profiles")).unwrap();
    let theirs = taken.join("profiles/par-rgbw.toml");
    std::fs::write(&theirs, "# theirs").unwrap();
    assert!(!s.harness.state_mut().save_as(&taken.join("show.toml")));
    assert_eq!(s.editor().document.path, copy);
    assert_eq!(std::fs::read_to_string(&theirs).unwrap(), "# theirs");
    assert!(!taken.join("show.toml").exists());
    s.harness.run_steps(3);
    assert!(s.editor().document.is_dirty());
}

#[test]
fn warns_about_what_is_easy_to_forget() {
    let mut s = open("warnings");
    s.press("Identify");
    s.press("2 warnings");
    s.screenshot("warnings");
    s.press("Identify is on");
    assert!(!s.editor().identify);
    s.press("1 warning");
    s.press("Send to nodes is off");
    assert_eq!(s.editor().workspace, Workspace::Show);
    s.press("Send to nodes");
    let problem = s.harness.query_by_label_contains("warning");
    assert!(problem.is_none());
    // The frame rate is out of the way, at the far right.
    lock(&s.editor().shared.status).performance = "40 fps, 0 late".into();
    s.harness.run_steps(1);
    let rate = s.harness.get_by_label("40 fps").rect();
    assert!(rate.right() > 1340.0, "{rate:?}");
    s.harness.render().unwrap();
    s.screenshot("bar");
}

#[test]
fn shows_the_festival_stage() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/festival/project.toml");
    let dir = std::env::temp_dir().join(format!("craptrix-festival-{}", std::process::id()));
    let mut s = start(dir, &path);
    assert_eq!(s.project().fixtures.len(), 132);
    let patch = s.editor().document.build.patch.clone().unwrap();
    assert!(patch.warnings.is_empty(), "{:?}", patch.warnings);
    s.press("Show");
    // The engine starts out with nothing on its lights.
    thread::sleep(Duration::from_millis(500));
    s.harness.run_steps(5);
    s.screenshot("festival");
    s.press("Stage");
    s.harness.run_steps(5);
    s.screenshot("festival-stage");
    s.ok();
}

#[test]
fn projects_open_where_they_were_left() {
    let s = open("memory");
    let (memory, project) = (
        s.dir.join("deep/workspaces.toml"),
        s.dir.join("project.toml"),
    );
    assert_eq!(workspace::recall(&memory, &project), None);
    for workspace in Workspace::ALL {
        workspace::remember(&memory, &project, workspace).unwrap();
        assert_eq!(workspace::recall(&memory, &project), Some(workspace));
    }
    // One that isn't saved yet has nothing to go by.
    let new = s.dir.join("new.toml");
    workspace::remember(&memory, &new, Workspace::Show).unwrap();
    assert_eq!(workspace::recall(&memory, &new), None);
    // Those that are gone are forgotten.
    let other = s.dir.join("other.toml");
    std::fs::write(&other, "").unwrap();
    workspace::remember(&memory, &other, Workspace::Show).unwrap();
    std::fs::remove_file(&other).unwrap();
    workspace::remember(&memory, &project, Workspace::Video).unwrap();
    assert!(!std::fs::read_to_string(&memory).unwrap().contains("other"));
}

#[test]
fn flips_fixtures_from_the_patch() {
    let mut s = open("flip");
    s.harness.state_mut().selection = Selection::fixture(8);
    s.harness.run_steps(3);
    assert!(
        s.harness.query_by_label("Vertical").is_none(),
        "not on stage"
    );
    s.press("Patch");
    s.press("Universes");
    let flips = |s: &Setup| -> Vec<(bool, bool)> {
        let fixtures = s.editor().document.project.fixtures.iter();
        fixtures
            .map(|f| (f.flip_horizontal, f.flip_vertical))
            .collect()
    };
    s.press("Vertical");
    assert_eq!(flips(&s)[8], (false, true));
    s.press("Horizontal");
    assert_eq!(flips(&s)[8], (true, true));
    s.press("Vertical");
    assert_eq!(flips(&s)[8], (true, false));

    // Several at once, starting from every second one flipped.
    s.harness.state_mut().selection = Selection::Fixtures((0..4).collect());
    s.harness.run_steps(3);
    s.press("Flip");
    s.screenshot("flip-menu");
    s.harness
        .get_all_by_label("Every other")
        .last()
        .unwrap()
        .click();
    s.harness.run_steps(3);
    let both = [(false, false), (true, true)];
    assert_eq!(flips(&s)[..4], [both, both].concat());
    s.press("Fixture sheet");
    s.screenshot("flip-sheet");
}

#[test]
fn the_patch_is_about_fixtures_and_not_groups() {
    let mut s = open("flat");
    s.harness.state_mut().selection = Selection::Group(PARS);
    s.press("Patch");
    let pars = Selection::Fixtures((10..16).collect());
    assert_eq!(s.editor().selection, pars);
    assert!(s.harness.query_by_label("Group").is_none());
    s.screenshot("patch-sheet");

    // Brightness stops at 100 %.
    let role = egui::accesskit::Role::SpinButton;
    s.click_first(role, "Brightness");
    s.harness.run_steps(2);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.harness.event(egui::Event::Text("50".into()));
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    let brightness = |s: &Setup| s.editor().document.project.fixtures[PAR].brightness;
    assert_eq!(brightness(&s), 0.5);
    s.click_first(role, "Brightness");
    s.harness.run_steps(2);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.harness.event(egui::Event::Text("150".into()));
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    assert_eq!(brightness(&s), 1.0);
}

#[test]
fn switches_a_source_to_ndi() {
    let mut s = open("ndi");
    s.press("Video");
    s.press("main");
    s.choose("Type", "NDI");
    let source = |s: &Setup| s.editor().document.project.sources["main"].clone();
    assert_eq!(source(&s), Source::Ndi { name: None });
    // There whether or not NDI is installed, as its licence asks.
    s.harness.get_by_label("ndi.video");
    s.screenshot("ndi");
    s.choose("Type", "Pattern");
    assert_eq!(
        source(&s),
        Source::Pattern {
            look: Look::Rainbow
        }
    );
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

#[test]
fn imports_a_gdtf_file() {
    let mut s = open("gdtf");
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ring.gdtf");
    let dropped =
        |path: PathBuf| -> Arc<dyn egui::DroppedFile + Send + Sync> { Arc::new(Dropped(path)) };
    let project = s.dir.join("project.toml");
    s.harness.input_mut().dropped_files = vec![dropped(project)];
    s.harness.run_steps(1);
    s.harness.input_mut().dropped_files.clear();
    s.harness.run_steps(2);
    let message = s.editor().message.clone().unwrap();
    assert!(message.contains("only GDTF files"), "{message}");

    s.harness.input_mut().dropped_files = vec![dropped(file.clone())];
    s.harness.run_steps(1);
    s.harness.input_mut().dropped_files.clear();
    s.harness.run_steps(3);
    assert_eq!(s.editor().workspace, Workspace::Profiles);
    s.harness.get_by_label("7 pixels, 164 × 160 mm");
    s.screenshot("import");
    // Escape is as good as Cancel, as in every other dialog.
    s.harness.key_press(Key::Escape);
    s.harness.run_steps(3);
    assert!(s.editor().import.is_none());
    s.harness.input_mut().dropped_files = vec![dropped(file)];
    s.harness.run_steps(1);
    s.harness.input_mut().dropped_files.clear();
    s.harness.run_steps(3);
    s.press("Add profile");
    let name = "craptrix-test-ring";
    assert_eq!(s.editor().selection, Selection::Profile(name.into()));
    let ring = mode(&s, name);
    assert_eq!((ring.layout.count(), ring.before[0].value), (7, 255));
    let cells = ring.layout.cells();
    assert_ne!(cells[0].size, cells[1].size);
    assert!(cells[2].angle != 0.0);
    s.screenshot("imported");
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    s.harness.run_steps(3);
    assert!(!s.editor().document.profiles.contains_key(name));
}

#[test]
fn channels_are_edited_in_a_list() {
    let mut s = open("channels");
    s.harness.state_mut().open_profile("par-rgbw", 0);
    s.harness.run_steps(3);
    let values = |s: &Setup| {
        let mode = mode(s, "par-rgbw");
        let list = |all: &[FixedChannel]| all.iter().map(|c| c.value).collect::<Vec<_>>();
        (list(&mode.before), list(&mode.after))
    };
    assert_eq!(values(&s), (vec![255], vec![0, 0, 0]));
    s.harness.get_by_label_contains("Used by 6 fixtures");
    let button = egui::accesskit::Role::Button;
    let on = |s: &mut Setup, channel: &str, action: &str| {
        // The list is longer than the window.
        let row = s.harness.get_by_role_and_label(button, channel);
        row.scroll_to_me();
        s.harness.run_steps(40);
        s.harness.get_by_role_and_label(button, channel).click();
        s.harness.run_steps(3);
        s.press_in_menu(action);
    };
    // Four colours come after the first channel, so then there is 6.
    on(&mut s, "6", "Add above");
    assert_eq!(values(&s), (vec![255], vec![0, 0, 0, 0]));
    on(&mut s, "1", "Move down");
    assert_eq!(values(&s), (vec![], vec![255, 0, 0, 0, 0]));
    on(&mut s, "5", "Move down");
    on(&mut s, "5", "Move up");
    assert_eq!(values(&s), (vec![0], vec![255, 0, 0, 0]));
    on(&mut s, "7", "Delete");
    s.harness
        .get_by_role_and_label(button, "6")
        .click_secondary();
    s.harness.run_steps(3);
    s.press("Move up");
    assert_eq!(values(&s), (vec![0, 255], vec![0, 0]));
    assert!(s.editor().document.error.is_none());
    s.screenshot("profile-channels");
}

#[test]
fn profiles_have_a_menu_in_their_list() {
    let mut s = open("profile-menu");
    s.press("Profiles");
    let menu = |s: &mut Setup, name: &str, action: &str| {
        s.harness.get_by_label(name).click_secondary();
        s.harness.run_steps(3);
        s.press_in_menu(action);
    };
    menu(&mut s, "par-rgbw", "Duplicate");
    let Selection::Profile(copy) = s.editor().selection.clone() else {
        panic!("the copy should be open");
    };
    assert!(copy != "par-rgbw" && copy.starts_with("par-rgbw"), "{copy}");
    s.harness.state_mut().open_profile("panel-16x16", 0);
    s.harness.run_steps(3);
    menu(&mut s, &copy, "Delete");
    assert!(!s.editor().document.profiles.contains_key(&copy));
    assert!(s.editor().document.profiles.contains_key("par-rgbw"));
}

impl Setup {
    /// A drag with keys held down all the way.
    fn hold(&mut self, modifiers: Modifiers, from: egui::Pos2, to: egui::Pos2) {
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers,
        };
        let moves = (0..=5).map(|i| egui::Event::PointerMoved(from.lerp(to, i as f32 / 5.0)));
        let mut events: Vec<egui::Event> = moves.collect();
        events.insert(1, button(from, true));
        events.push(button(to, false));
        for event in events {
            self.harness.event_modifiers(event, modifiers);
            self.harness.run_steps(1);
        }
        self.harness.run_steps(40);
    }

    fn event(&mut self, event: egui::Event) {
        self.harness.event(event);
        self.harness.run_steps(2);
    }

    fn project(&self) -> Arc<craptrix_core::project::Project> {
        self.editor().document.project.clone()
    }

    fn ok(&self) {
        let document = &self.editor().document;
        assert_eq!(document.error, None);
        let patch = document.build.patch.as_ref().unwrap();
        assert_eq!(patch.warnings, []);
    }
}

#[test]
fn corners_resize_a_fixture() {
    let mut s = open("resize");
    s.harness.state_mut().add_fixture("par-rgbw");
    s.harness.run_steps(2);
    let i = s.project().fixtures.len() - 1;
    let edges = |s: &Setup| {
        let c = s.editor().document.build.fixtures[i].corners;
        [c[0].x, c[0].z, c[2].x, c[2].z]
    };
    let before = edges(&s);
    let text = s.editor().document.text().to_owned();
    let grip = s.editor().grip(1.0, 1.0).unwrap();
    let scale = s.editor().screen_position(1.0, 0.0).x - s.editor().screen_position(0.0, 0.0).x;
    s.drag(grip, grip + egui::vec2(0.5, -0.3) * scale);
    let after = edges(&s);
    for (side, moved) in [0.0, 0.0, 0.5, 0.3].into_iter().enumerate() {
        let error = (after[side] - before[side] - moved).abs();
        assert!(error < 0.03, "{before:?} became {after:?}");
    }
    let size = s.project().fixtures[i].size.unwrap();
    let whole = |v: f32| (v * 100.0 - (v * 100.0).round()).abs() < 0.01;
    assert!(size.into_iter().all(whole), "{size:?}");
    s.screenshot("pulled");
    s.ok();
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    s.harness.run_steps(2);
    assert_eq!(s.editor().document.text(), text, "one drag is one undo");

    // Shift keeps the shape, and the middle in place.
    let grip = s.editor().grip(1.0, 1.0).unwrap();
    let to = grip + egui::vec2(0.5, 0.0) * scale;
    s.hold(Modifiers::SHIFT, grip, to);
    let size = s.project().fixtures[i].size.unwrap();
    assert!((size[0] - size[1]).abs() < 0.011, "{size:?}");
    let [left, down, right, up] = edges(&s);
    assert!((left + right).abs() < 1e-3 && (down + up).abs() < 1e-3);

    // On a spot of a group, it stays there without having to ask.
    s.harness.state_mut().selection = Selection::fixture(PAR);
    s.harness.run_steps(2);
    let grip = s.editor().grip(1.0, 1.0).unwrap();
    s.drag(grip, grip + egui::vec2(0.3, -0.3) * scale);
    let par = &s.project().fixtures[PAR];
    assert_eq!(par.position, [0.0; 2]);
    assert!(par.size.is_some());
}

/// The box around some fixtures: left, bottom, right, top.
fn reach(s: &Setup, fixtures: std::ops::Range<usize>) -> [f32; 4] {
    let placed = &s.editor().document.build.fixtures[fixtures];
    let corners = placed.iter().flat_map(|f| f.corners);
    corners.fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |r, c| {
        [r[0].min(c.x), r[1].min(c.z), r[2].max(c.x), r[3].max(c.z)]
    })
}

#[test]
fn pulling_sticks_to_the_edge_of_the_picture() {
    let mut s = open("edge");
    let zone = s.project().zones[0].clone();
    let edge = zone.position[0] + zone.size[0] / 2.0;
    s.harness.state_mut().selection = Selection::Group(PARS);
    s.harness.run_steps(2);
    let grip = s.editor().grip(1.0, 0.0).unwrap();
    let scale = s.editor().screen_position(1.0, 0.0).x - s.editor().screen_position(0.0, 0.0).x;
    let far = (edge - reach(&s, 10..16)[2]) * scale;
    s.drag(grip, grip + egui::vec2(far + 5.0, 0.0));
    let right = reach(&s, 10..16)[2];
    assert!((right - edge).abs() < 2e-3, "{right} instead of {edge}");
    s.ok();
}

#[test]
fn shift_selects_a_range_of_the_list() {
    let mut s = open("range");
    for _ in 0..4 {
        s.harness.state_mut().add_fixture("par-rgbw");
    }
    s.harness.run_steps(3);
    let first = s.project().fixtures.len() - 4;
    let names: Vec<String> = s.project().fixtures[first..]
        .iter()
        .map(|f| f.name.clone())
        .collect();
    let click = |s: &mut Setup, label: &str, modifiers: Modifiers| {
        // The list is on the left, and names may be elsewhere too.
        let items = s.harness.get_all_by_label(label);
        let left = |r: egui::Rect| r.left();
        let item = items.min_by(|a, b| left(a.rect()).total_cmp(&left(b.rect())));
        let pos = item.unwrap().rect().center();
        s.hold(modifiers, pos, pos);
    };
    let picked = |s: &Setup| match &s.editor().selection {
        Selection::Fixtures(set) => set.iter().copied().collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    click(&mut s, &names[2], Modifiers::NONE);
    click(&mut s, &names[0], Modifiers::SHIFT);
    assert_eq!(picked(&s), [first, first + 1, first + 2]);
    // It goes on from the same one, not from the end of the last range.
    click(&mut s, &names[3], Modifiers::SHIFT);
    assert_eq!(picked(&s), [first + 2, first + 3]);
    click(&mut s, &names[2], Modifiers::COMMAND);
    assert_eq!(picked(&s), [first + 3]);

    // From something selected on the stage, over a closed group.
    s.harness.state_mut().selection = Selection::fixture(first);
    s.harness.run_steps(2);
    click(&mut s, "par  6", Modifiers::SHIFT);
    let want: Vec<usize> = (10..16).chain([first]).collect();
    assert_eq!(picked(&s), want);
    s.screenshot("range");
    click(&mut s, "par  6", Modifiers::NONE);
    assert_eq!(s.editor().selection, Selection::Group(PARS));
    s.ok();
}

#[test]
fn pulling_on_a_group_spreads_it() {
    let mut s = open("spread");
    s.harness.state_mut().selection = Selection::Group(PARS);
    s.harness.run_steps(2);
    let middles = |s: &Setup| -> Vec<glam::Vec3> {
        let placed = &s.editor().document.build.fixtures;
        placed[10..16]
            .iter()
            .map(|f| (f.corners[0] + f.corners[2]) / 2.0)
            .collect()
    };
    let before = middles(&s);
    assert_eq!(s.editor().grip(1.0, 1.0), None, "a line has no height");
    let grip = s.editor().grip(1.0, 0.0).unwrap();
    let scale = s.editor().screen_position(1.0, 0.0).x - s.editor().screen_position(0.0, 0.0).x;
    s.drag(grip, grip + egui::vec2(1.0, 0.0) * scale);
    let after = middles(&s);
    assert!(
        (after[0] - before[0]).length() < 1e-3,
        "{before:?} {after:?}"
    );
    assert!((after[5].x - before[5].x - 1.0).abs() < 0.06, "{after:?}");
    assert!(s.project().fixtures.iter().all(|f| f.size.is_none()));
    assert!(matches!(
        s.project().groups[PARS].arrangement,
        Some(Arrangement::Line { .. })
    ));
    s.screenshot("spread");
    s.ok();
}

#[test]
fn several_turn_and_spread_together() {
    let mut s = open("several");
    s.harness.state_mut().selection = Selection::Fixtures([8, 9, PAR].into());
    s.harness.run_steps(2);
    let middle = |s: &Setup, i: usize| {
        let c = s.editor().document.build.fixtures[i].corners;
        (c[0] + c[2]) / 2.0
    };
    let before = [8, 9, PAR].map(|i| middle(&s, i));
    let pivot = {
        let points = s.editor().selected_points();
        let min = points.iter().copied().reduce(glam::Vec2::min).unwrap();
        let max = points.iter().copied().reduce(glam::Vec2::max).unwrap();
        (min + max) / 2.0
    };
    let center = s.editor().screen_position(pivot.x, pivot.y);
    let handle = s.editor().rotate_handle().unwrap();
    s.drag(handle, quarter_turn(center, handle));
    for (i, old) in [8, 9, PAR].into_iter().zip(before) {
        let from = glam::Vec2::new(old.x, old.z) - pivot;
        let want = pivot + from.perp();
        let now = middle(&s, i);
        let error = glam::Vec2::new(now.x, now.z).distance(want);
        assert!(error < 0.01, "{i}: {now} instead of {want}");
    }
    s.ok();
}

#[test]
fn copies_and_pastes() {
    let mut s = open("paste");
    s.harness.state_mut().selection = Selection::Group(PARS);
    s.harness.run_steps(2);
    let count = s.project().fixtures.len();
    let groups = s.project().groups.len();
    let text = s.editor().copied().unwrap();
    let at = s.editor().screen_position(0.0, 2.0);
    s.harness.hover_at(at);
    s.harness.run_steps(1);
    s.event(egui::Event::Paste(text.clone()));
    let project = s.project();
    assert_eq!(project.fixtures.len(), count + 6);
    assert_eq!(s.editor().selection, Selection::Group(groups));
    assert_eq!(project.groups[groups].position, [0.0, 2.0]);
    assert!(
        project.fixtures[count..]
            .iter()
            .all(|f| f.address.is_some())
    );
    s.screenshot("pasted");
    s.ok();

    // The delete key takes the whole group away again.
    s.harness.key_press(Key::Backspace);
    s.harness.run_steps(2);
    let project = s.project();
    assert_eq!(
        (project.fixtures.len(), project.groups.len()),
        (count, groups)
    );
    s.ok();

    // Other things on the clipboard are left alone.
    let before = s.editor().document.text().to_owned();
    for text in ["hello", "", "a = 1", "fps = 40"] {
        s.event(egui::Event::Paste(text.into()));
    }
    assert_eq!(s.editor().document.text(), before);

    // One light out of an arranged group comes loose.
    s.harness.state_mut().selection = Selection::fixture(PAR);
    s.harness.run_steps(2);
    s.event(egui::Event::Cut);
    assert_eq!(s.project().fixtures.len(), count - 1);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    s.harness.run_steps(2);
    s.harness.state_mut().selection = Selection::fixture(PAR);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    s.harness.run_steps(2);
    s.ok();
}

#[test]
fn option_drag_leaves_a_copy() {
    let mut s = open("option");
    let count = s.project().fixtures.len();
    let before = s.editor().document.text().to_owned();
    let [from, to] = [[-1.2, -4.0], [-1.2, -2.0]].map(|[x, up]| s.editor().screen_position(x, up));
    s.hold(Modifiers::ALT, from, to);
    let project = s.project();
    assert_eq!(project.fixtures.len(), count + 1);
    assert_eq!(project.fixtures[PAR].position, [0.0; 2]);
    let copy = &project.fixtures[count];
    assert_eq!((copy.position, &copy.group), ([-1.2, -2.0], &None));
    assert_eq!(s.editor().selection, Selection::fixture(count));
    s.ok();
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    s.harness.run_steps(2);
    assert_eq!(s.editor().document.text(), before);
}

#[test]
fn builds_a_stage_without_leaving_it() {
    let mut s = open("placing");
    let count = s.project().fixtures.len();
    // By keyboard: A, a bit of its name, and Enter.
    s.event(egui::Event::Text("a".into()));
    s.harness.key_press(Key::A);
    s.harness.run_steps(3);
    s.event(egui::Event::Text("rgb par".into()));
    s.screenshot("add");
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    assert!(s.editor().insert.is_none());
    s.click(0.0, 2.0, Modifiers::NONE);
    s.click(1.0, 2.0, Modifiers::NONE);
    let project = s.project();
    assert_eq!(project.fixtures.len(), count + 2);
    assert_eq!(project.fixtures[count + 1].position, [1.0, 2.0]);
    s.ok();

    s.harness.key_press(Key::ArrowUp);
    s.harness.run_steps(2);
    let [from, to] = [[-2.0, 3.0], [2.0, 3.0]].map(|[x, up]| s.editor().screen_position(x, up));
    s.harness.hover_at(from);
    s.harness.run_steps(1);
    s.harness.drag_at(from);
    s.harness.run_steps(1);
    s.harness.hover_at(from.lerp(to, 0.5));
    s.harness.run_steps(1);
    s.harness.hover_at(to);
    s.screenshot("placing");
    s.harness.drop_at(to);
    s.harness.run_steps(40);
    let project = s.project();
    assert_eq!(project.fixtures.len(), count + 7);
    let row = project.groups.last().unwrap();
    assert_eq!(row.position, [0.0, 3.0]);
    let Some(Arrangement::Line { step, .. }) = row.arrangement else {
        panic!("not a line");
    };
    assert_eq!(step, [1.0, 0.0]);
    assert!(
        project.fixtures[count..]
            .iter()
            .all(|f| f.address.is_some())
    );
    s.ok();

    // Back to selecting, and deleting what is selected.
    s.harness.key_press(Key::Escape);
    s.harness.run_steps(2);
    s.click(1.0, 2.0, Modifiers::NONE);
    s.harness.key_press(Key::Delete);
    s.harness.run_steps(2);
    assert_eq!(s.project().fixtures.len(), count + 6);
    s.ok();
}

#[test]
fn deletes_after_using_other_controls() {
    let mut s = open("delete");
    let count = s.project().fixtures.len();
    s.click(-1.2, -4.0, Modifiers::NONE);
    s.press("Snap");
    s.press("Zoom to selection");
    s.press("−");
    s.screenshot("zoomed");
    s.harness.key_press(Key::Tab);
    s.harness.run_steps(2);
    s.harness.key_press(Key::Backspace);
    s.harness.run_steps(2);
    assert_eq!(s.project().fixtures.len(), count - 1);
}

#[test]
fn right_click_has_a_menu() {
    let mut s = open("menu");
    let count = s.project().fixtures.len();
    let pos = s.editor().screen_position(-1.2, -4.0);
    s.harness.hover_at(pos);
    s.harness.run_steps(1);
    for pressed in [true, false] {
        s.harness.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    s.harness.run_steps(3);
    assert_eq!(s.editor().selection, Selection::fixture(PAR));
    s.screenshot("canvas-menu");
    // The inspector has one of these too.
    let items = s.harness.get_all_by_label_contains("Delete");
    let nearest = |r: egui::Rect| r.center().distance(pos);
    let item = items.min_by(|a, b| nearest(a.rect()).total_cmp(&nearest(b.rect())));
    item.unwrap().click();
    s.harness.run_steps(3);
    assert_eq!(s.project().fixtures.len(), count - 1);
}

#[test]
fn zones_are_resized_and_copied_too() {
    let mut s = open("zones");
    s.press("Video");
    s.harness.state_mut().selection = Selection::Zone(0);
    s.harness.run_steps(2);
    let old = s.project().zones[0].size;
    let grip = s.editor().grip(1.0, 0.0).unwrap();
    let scale = s.editor().screen_position(1.0, 0.0).x - s.editor().screen_position(0.0, 0.0).x;
    s.drag(grip, grip - egui::vec2(2.0, 0.0) * scale);
    let zone = s.project().zones[0].clone();
    assert!((zone.size[0] - (old[0] - 2.0)).abs() < 0.06, "{zone:?}");
    assert_eq!(zone.size[1], old[1]);
    assert!((zone.position[0] + 1.0).abs() < 0.06, "{zone:?}");
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    s.harness.run_steps(2);
    assert_eq!(s.editor().selection, Selection::Zone(1));
    assert_eq!(s.project().zones[1].size, zone.size);
    s.harness.key_press(Key::Backspace);
    s.harness.run_steps(2);
    assert_eq!(s.project().zones.len(), 1);
}

#[test]
fn circles_stay_round() {
    let mut s = open("round");
    let radius = |s: &Setup| {
        let groups = s.project().groups.clone();
        groups
            .iter()
            .enumerate()
            .find_map(|(i, g)| match g.arrangement {
                Some(Arrangement::Circle { radius, .. }) => Some((i, radius)),
                _ => None,
            })
    };
    let (circle, before) = radius(&s).unwrap();
    s.harness.state_mut().selection = Selection::Group(circle);
    s.harness.run_steps(2);
    assert_eq!(s.editor().grip(1.0, 0.0), None, "only the corners");
    let grip = s.editor().grip(1.0, 1.0).unwrap();
    s.drag(grip, grip + egui::vec2(60.0, 0.0));
    assert!(radius(&s).unwrap().1 > before);
    s.ok();
}

#[test]
fn groups_are_copied_and_deleted_with_all_in_them() {
    let mut s = open("nested");
    let before = s.project();
    let outer = before
        .groups
        .iter()
        .position(|g| g.name == "sides")
        .unwrap();
    s.harness.state_mut().selection = Selection::Group(outer);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::D);
    s.harness.run_steps(2);
    let after = s.project();
    assert_eq!(after.fixtures.len(), before.fixtures.len() + 2);
    assert_eq!(after.groups.len(), before.groups.len() + 2);
    s.ok();
    s.harness.key_press(Key::Delete);
    s.harness.run_steps(2);
    assert_eq!(*s.project(), *before);

    // Its corners pull apart what is in the groups inside it.
    s.harness.state_mut().selection = Selection::Group(outer);
    s.harness.run_steps(2);
    let x = |s: &Setup| s.editor().document.build.fixtures[9].corners[0].x;
    let old = x(&s);
    let grip = s.editor().grip(1.0, 0.0).unwrap();
    let scale = s.editor().screen_position(1.0, 0.0).x - s.editor().screen_position(0.0, 0.0).x;
    s.drag(grip, grip + egui::vec2(1.0, 0.0) * scale);
    assert!((x(&s) - old - 1.0).abs() < 0.06, "{old} {}", x(&s));
    s.ok();
}

#[test]
fn pasting_needs_the_profile() {
    let mut s = open("unknown");
    let before = s.editor().document.text().to_owned();
    let part = "[[fixtures]]\nname = \"a\"\nprofile = \"no-such\"\n";
    s.event(egui::Event::Paste(part.into()));
    assert_eq!(s.editor().document.text(), before);
    assert!(s.editor().message.as_ref().unwrap().contains("no-such"));
}

#[test]
fn nothing_goes_dark_during_an_edit() {
    let mut s = open("blink");
    s.screenshot("before-blink");
    let editor = s.harness.state_mut();
    let count = editor.document.build.fixtures.len();
    let old = editor.pixel_colors();
    assert!(old.iter().all(Option::is_some));
    // The engine doesn't hear of either of these until the next frame.
    editor.selection = Selection::Group(PARS);
    let text = editor.copied().unwrap();
    editor.paste(&text, None);
    editor.keep_colors();
    assert_eq!(editor.document.build.fixtures.len(), count + 6);
    // The pattern moves on meanwhile, so compare with the latest of it.
    let latest = |editor: &Editor| -> Vec<_> { editor.lit.1.iter().copied().map(Some).collect() };
    assert_eq!(editor.pixel_colors()[..old.len()], latest(editor));

    // Those after a deleted one keep their own colours, not its.
    editor.selection = Selection::fixture(0);
    editor.delete_selection();
    editor.keep_colors();
    let gone = editor.lit.0.fixtures[0].pixels.len();
    assert_eq!(
        editor.pixel_colors()[..old.len() - gone],
        latest(editor)[gone..]
    );
    // Then the new ones light up too.
    s.harness.run_steps(1);
    s.screenshot("after-blink");
    assert!(s.editor().pixel_colors().iter().all(Option::is_some));
}

#[test]
fn universes_say_which_node_gets_them() {
    let mut s = open("receivers");
    s.press("Patch");
    s.press("Universes");
    let port = |universe, sent_as| Port { universe, sent_as };
    let ports = [port(1, None), port(3, Some(7)), port(1, Some(9))];
    s.harness.state_mut().document.edit(None, |d| {
        edit::set_ports(d, 0, Some(&ports));
    });
    let got = |s: &Setup, universe| -> Vec<(Option<usize>, Option<u16>)> {
        let all = nodes::receivers(&s.project(), universe, true);
        all.iter().map(|r| (r.port, r.sent_as)).collect()
    };
    assert_eq!(got(&s, 1), [(Some(1), Some(0)), (Some(3), Some(9))]);
    assert_eq!(got(&s, 3), [(Some(2), Some(7))]);
    assert_eq!(got(&s, 2), []);

    // The panel follows what is clicked, on the grids and in the list.
    let click = |s: &mut Setup, pos| {
        s.harness.hover_at(pos);
        s.harness.run_steps(1);
        s.harness.drag_at(pos);
        s.harness.run_steps(1);
        s.harness.drop_at(pos);
        s.harness.run_steps(40);
    };
    let pos = s.editor().universe_view.screen_position("3.10");
    click(&mut s, pos);
    assert_eq!(s.editor().current_universe(), 3);
    s.harness.get_by_label("Art-Net 7");
    s.screenshot("receivers");
    let pos = s.editor().universe_view.list_position("2.10");
    click(&mut s, pos);
    s.harness.get_by_label("Not sent to any node");
    s.screenshot("no-receiver");
    s.press("Send to");
    s.press("pixels, port 4");
    assert_eq!(got(&s, 2), [(Some(4), Some(1))]);
    s.harness.get_by_label("Art-Net 1");
    // From there it is one click to the node.
    s.press("pixels");
    assert!(s.editor().has_nodes());
    // Where Delete is none of the fixtures' business.
    let count = s.project().fixtures.len();
    s.harness.state_mut().selection = Selection::fixture(0);
    s.harness.key_press(Key::Delete);
    s.harness.run_steps(3);
    assert_eq!(s.project().fixtures.len(), count);
    s.screenshot("nodes-in-patch");

    // A node that gets everything gets only what there is.
    s.harness
        .state_mut()
        .document
        .edit(None, |d| edit::set_ports(d, 0, None));
    assert_eq!(got(&s, 4), [(None, Some(3))]);
    assert_eq!(nodes::receivers(&s.project(), 4, false), []);
}

#[test]
fn ports_can_go_and_come_back() {
    let mut s = open("port-table");
    s.press("Patch");
    s.press("Nodes");
    s.press("Every universe");
    let ports = |s: &Setup| -> Vec<(u16, Option<u16>)> {
        let project = s.project();
        let ports = project.nodes[0].ports.iter().flatten();
        ports.map(|p| (p.universe, p.sent_as)).collect()
    };
    let all = ports(&s);
    assert!(all.len() > 4);

    // All of them out, and back in again one way or another.
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.harness.run_steps(2);
    s.harness.key_press(Key::Delete);
    s.harness.run_steps(3);
    assert_eq!(ports(&s), []);
    assert_eq!(s.project().fixtures.len(), 16, "fixtures are safe");
    s.harness.get_by_label("No ports");
    s.screenshot("no-ports");
    s.press("Add port");
    assert_eq!(ports(&s), [(1, None)]);
    s.press("Add missing");
    assert_eq!(ports(&s), all);
    assert!(s.harness.query_by_label("Add missing").is_none());

    // Dragged by its number, from first to third.
    let row = |s: &Setup, p: usize| s.editor().ports.rows[p];
    let (from, to) = (row(&s, 0).center(), row(&s, 2).center_bottom());
    s.drag(from, to);
    let mut want = all.clone();
    want[..3].rotate_left(1);
    assert_eq!(ports(&s), want);
    assert_eq!(s.editor().ports.selected, [2].into());
    s.screenshot("port-table");
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    s.harness.run_steps(3);
    assert_eq!(ports(&s), all, "in one go");

    // A number that was typed stays, whichever universe goes there.
    s.harness.state_mut().document.edit(None, |d| {
        let port = |universe, sent_as| Port { universe, sent_as };
        edit::set_ports(d, 0, Some(&[port(3, Some(0)), port(4, None)]));
    });
    s.harness.run_steps(3);
    let from = row(&s, 0).right_center() + egui::vec2(30.0, 0.0);
    s.drag(from, from + egui::vec2(60.0, 0.0));
    let now = ports(&s);
    assert!(now[0].0 > 3 && now[0].1 == Some(0), "{now:?}");
    s.harness.get_all_by_label("Auto").next().unwrap().click();
    s.harness.run_steps(3);
    assert_eq!(ports(&s)[0].1, None);

    // Overlaps are allowed, and pointed out.
    s.harness.state_mut().document.edit(None, |d| {
        let port = |universe, sent_as| Port { universe, sent_as };
        edit::set_ports(
            d,
            0,
            Some(&[port(3, Some(3)), port(4, None), port(1, None)]),
        );
    });
    s.harness.run_steps(3);
    assert!(s.editor().document.build.patch.is_ok());
    s.screenshot("port-overlap");
    s.harness.state_mut().document.undo();
    s.harness.run_steps(3);

    // Getting everything for a while doesn't lose them.
    let before = ports(&s);
    s.press("Every universe");
    assert_eq!(s.project().nodes[0].ports, None);
    // Which can start from another number.
    let role = egui::accesskit::Role::SpinButton;
    s.click_first(role, "Offset");
    s.harness.run_steps(2);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.event(egui::Event::Text("100".into()));
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    assert_eq!(s.project().nodes[0].offset, 100);
    let sent = s.editor().document.build.patch.as_ref().unwrap().outputs[0].feeds[0];
    assert_eq!((sent.universe, sent.sent_as), (1, 100));
    s.screenshot("node-offset");
    s.harness.state_mut().document.undo();
    s.harness.run_steps(3);
    s.press("Every universe");
    assert_eq!(ports(&s), before);

    // Right-clicking has the rest.
    let pos = row(&s, 0).center();
    s.harness.hover_at(pos);
    for pressed in [true, false] {
        s.event(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
    }
    s.harness.run_steps(3);
    s.screenshot("port-menu");
    s.press_in_menu("Add below");
    assert_eq!(ports(&s).len(), 3);
    assert_eq!(ports(&s)[2], before[1]);
    s.press_in_menu("Duplicate");
    assert_eq!(ports(&s)[1], ports(&s)[2]);
}

#[test]
fn starts_a_new_profile_from_the_popup() {
    let mut s = open("starter");
    s.press("Add fixtures");
    s.press("New profile");
    assert_eq!(s.editor().workspace, Workspace::Profiles);
    let new = Selection::Profile("new-profile".into());
    assert_eq!(s.editor().selection, new);
    assert!(s.editor().insert.is_none());
    let profile = s.editor().document.profiles["new-profile"].clone().unwrap();
    assert_eq!(profile.modes[0].layout.count(), 6);
    assert_eq!(profile.modes[0].pixel_channels(), 3);
    s.harness.run_steps(3);
    s.screenshot("starter");
    // It is picked already on the way back.
    s.press("Stage");
    s.press("Add fixtures");
    assert_eq!(s.editor().insert.as_ref().unwrap().profile, "new-profile");
    s.ok();
}

#[test]
fn profiles_stay_in_view_as_they_grow() {
    let mut s = open("grow");
    s.press("Add fixtures");
    s.press("New profile");
    s.harness.run_steps(3);
    let set = |s: &mut Setup, key: &str, value: f64| {
        let editor = s.harness.state_mut();
        editor.document.edit_profile("new-profile", None, |d, _| {
            let layout = [
                edit::At::Key("modes"),
                edit::At::Nth(0),
                edit::At::Key("layout"),
            ];
            match key {
                "count" => edit::set(d, &layout, key, value as i64),
                _ => edit::set(d, &layout, key, value),
            }
        });
        s.harness.run_steps(3);
    };
    // How wide it is on screen, for a line of pixels of `pitch` millimetres.
    let width = |s: &Setup, length: f32| {
        let at = |x| s.editor().profile_position(x, 0.0).x;
        at(length / 2.0) - at(-length / 2.0)
    };
    let room = s.editor().profile_area().width();
    let before = width(&s, 100.0);
    set(&mut s, "count", 7.0);
    set(&mut s, "count", 60.0);
    assert!(width(&s, 6000.0) < room && width(&s, 6000.0) > room * 0.6);
    set(&mut s, "pitch", 200.0);
    assert!(width(&s, 12_000.0) < room);
    // It isn't zoomed back in for getting smaller.
    let small = width(&s, 100.0);
    set(&mut s, "count", 6.0);
    assert_eq!(width(&s, 100.0), small);
    assert!(small < before);

    // Somebody who zoomed in on a few pixels stays there.
    s.harness.state_mut().profile.canvas.zoom(40.0);
    s.harness.run_steps(3);
    let close = width(&s, 100.0);
    set(&mut s, "count", 8.0);
    assert_eq!(width(&s, 100.0), close);
    s.ok();
}

#[test]
fn finds_a_profile_among_many() {
    let mut s = open("library");
    let folder = s.dir.join("profiles");
    let text = std::fs::read_to_string(folder.join("par-rgbw.toml")).unwrap();
    for i in 0..500 {
        std::fs::write(folder.join(format!("brand-{i}-wash.toml")), &text).unwrap();
    }
    s.harness.state_mut().document.check_disk();
    s.press("Add fixtures");
    let picked = |s: &Setup| s.editor().insert.as_ref().unwrap().profile.clone();
    assert_eq!(picked(&s), "bar-60-rgbw", "what is in use comes first");
    s.screenshot("add-many");
    s.event(egui::Event::Text("wash 49".into()));
    s.harness.run_steps(2);
    assert_eq!(picked(&s), "brand-49-wash");
    s.harness.key_press(Key::ArrowDown);
    s.harness.run_steps(2);
    assert_eq!(picked(&s), "brand-149-wash");
    s.screenshot("add-found");
    // The keys go on from what was clicked, or after a click on nothing.
    let click = |s: &mut Setup, pos: egui::Pos2| {
        s.harness.hover_at(pos);
        s.harness.run_steps(1);
        s.harness.drag_at(pos);
        s.harness.run_steps(1);
        s.harness.drop_at(pos);
        s.harness.run_steps(40);
    };
    let row = s.harness.get_by_label_contains("brand-349-wash").rect();
    click(&mut s, row.center());
    assert_eq!(picked(&s), "brand-349-wash");
    s.harness.key_press(Key::ArrowDown);
    s.harness.run_steps(2);
    assert_eq!(picked(&s), "brand-449-wash");
    let title = s.harness.get_by_label("Name").rect();
    click(&mut s, title.center_bottom() + egui::vec2(0.0, 40.0));
    s.harness.key_press(Key::ArrowUp);
    s.harness.key_press(Key::ArrowUp);
    s.harness.run_steps(2);
    assert_eq!(picked(&s), "brand-249-wash");
    // Esc is for the popup, and for nothing behind it.
    s.harness.state_mut().selection = Selection::fixture(1);
    s.harness.key_press(Key::Delete);
    s.harness.run_steps(2);
    s.harness.key_press(Key::Escape);
    s.harness.run_steps(3);
    assert!(s.editor().insert.is_none());
    assert_eq!(s.editor().selection, Selection::fixture(1));
    assert_eq!(s.project().fixtures.len(), 16);
}

impl Setup {
    /// Types into a number field of a panel. `n` is for those with several.
    fn type_number(&mut self, field: &str, n: usize, text: &str) {
        let role = egui::accesskit::Role::SpinButton;
        let mut found = self.harness.get_all_by_role_and_label(role, field);
        found.nth(n).unwrap().click();
        drop(found);
        self.harness.run_steps(3);
        self.event(egui::Event::Text(text.to_owned()));
        self.harness.key_press(Key::Enter);
        self.harness.run_steps(3);
    }

    fn list_menu(&mut self, line: &str, action: &str) {
        self.harness.get_by_label(line).click_secondary();
        self.harness.run_steps(3);
        self.press_in_menu(action);
    }

    /// Double-clicks a line of the list on the left, and types.
    fn rename(&mut self, line: &str, text: &str, end: Key) {
        // Whatever was clicked before isn't part of the double click.
        self.harness.run_steps(40);
        let pos = self.harness.get_by_label(line).rect().center();
        self.harness.hover_at(pos);
        self.harness.run_steps(1);
        for pressed in [true, false, true, false] {
            self.harness.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            self.harness.run_steps(1);
        }
        self.harness.run_steps(3);
        self.event(egui::Event::Text(text.to_owned()));
        self.screenshot("renaming");
        self.harness.key_press(end);
        self.harness.run_steps(40);
    }
}

#[test]
fn number_fields_do_sums() {
    let mut s = open("sums");
    s.harness.state_mut().selection = Selection::fixture(PAR);
    s.harness.run_steps(3);
    s.type_number("Rotation", 0, "(60+5)*2");
    assert_eq!(s.project().fixtures[PAR].rotation, 130.0);
    s.type_number("Size", 0, "20/50 m");
    assert_eq!(s.project().fixtures[PAR].size, Some([0.4, 0.2]));
    // Something that isn't a sum leaves it as it was.
    s.type_number("Rotation", 0, "20/");
    assert_eq!(s.project().fixtures[PAR].rotation, 130.0);
    s.press("Patch");
    let role = egui::accesskit::Role::TextInput;
    let mut fields = s.harness.get_all_by_role_and_label(role, "ID");
    let field = fields.next().unwrap();
    field.click();
    drop(fields);
    s.harness.run_steps(3);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.event(egui::Event::Text("100+7*2".to_owned()));
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    assert_eq!(s.project().fixtures[PAR].id, 114);
    s.ok();
}

#[test]
fn the_lock_keeps_proportions() {
    let mut s = open("lock");
    s.harness.state_mut().selection = Selection::fixture(PAR);
    s.harness.run_steps(3);
    s.type_number("Size", 0, "0.4");
    s.press("Keep proportions");
    s.screenshot("locked");
    s.type_number("Size", 1, "0.4");
    let size = |s: &Setup| s.project().fixtures[PAR].size.unwrap();
    assert_eq!(size(&s), [0.8, 0.4]);

    // Down to nothing and back in one go, which rounding mustn't bend.
    let role = egui::accesskit::Role::SpinButton;
    let mut found = s.harness.get_all_by_role_and_label(role, "Size");
    let field = found.next().unwrap().rect().center();
    drop(found);
    let before = size(&s);
    s.harness.hover_at(field);
    s.harness.drag_at(field);
    s.harness.run_steps(1);
    for x in [-60.0, -200.0, -100.0, 100.0] {
        s.harness.hover_at(field + egui::vec2(x, 0.0));
        s.harness.run_steps(2);
    }
    s.harness.drop_at(field + egui::vec2(100.0, 0.0));
    s.harness.run_steps(3);
    let after = size(&s);
    assert_ne!(after, before);
    assert!((after[0] / after[1] - 2.0).abs() < 0.001, "{after:?}");

    // The stage goes by it too.
    let grip = s.editor().grip(1.0, 1.0).unwrap();
    s.drag(grip, grip + egui::vec2(60.0, 0.0));
    let pulled = size(&s);
    assert!(pulled[0] > after[0]);
    assert!((pulled[0] / pulled[1] - 2.0).abs() < 0.001, "{pulled:?}");

    s.press("Video");
    s.harness.state_mut().selection = Selection::Zone(0);
    s.harness.run_steps(3);
    let [wide, high] = s.project().zones[0].size;
    s.type_number("Size", 0, "8");
    assert_eq!(s.project().zones[0].size, [8.0, high * 8.0 / wide]);
    s.screenshot("zone");
    s.ok();
}

#[test]
fn lists_rename_and_have_menus() {
    let mut s = open("lists");
    s.rename("par  6", "front", Key::Enter);
    assert_eq!(s.project().groups[PARS].name, "front");
    assert_eq!(s.project().fixtures[PAR].group.as_deref(), Some("front"));
    s.rename("front  6", "nothing", Key::Escape);
    assert_eq!(s.project().groups[PARS].name, "front");
    assert_eq!(s.editor().selection, Selection::Group(PARS));
    s.list_menu("front  6", "Duplicate");
    assert_eq!(s.project().fixtures.len(), 22);
    s.list_menu("front  6", "Delete");
    assert_eq!(s.project().fixtures.len(), 16);
    s.list_menu("burst  8", "Rename");
    s.event(egui::Event::Text("star".to_owned()));
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    assert!(s.project().groups.iter().any(|g| g.name == "star"));

    s.press("Video");
    s.rename("main", "camera", Key::Enter);
    assert!(s.project().sources.contains_key("camera"));
    assert_eq!(s.project().zones[0].source, "camera");
    s.rename("1: camera", "backdrop", Key::Enter);
    assert_eq!(s.project().zones[0].name.as_deref(), Some("backdrop"));
    s.list_menu("camera", "Duplicate");
    assert_eq!(s.project().sources.len(), 2);
    let copy = s.project().sources["camera 2"].clone();
    assert_eq!(copy, s.project().sources["camera"]);
    s.screenshot("video-lists");
    s.list_menu("camera 2", "Delete");
    assert_eq!(s.project().sources.len(), 1);
    // Taking a name away brings back what it goes by without one.
    s.rename("backdrop", " ", Key::Enter);
    assert_eq!(s.project().zones[0].name, None);

    s.press("Profiles");
    s.rename("par-rgbw", "par-new", Key::Enter);
    assert!(s.editor().document.profiles.contains_key("par-new"));
    let selected = &s.editor().selection;
    assert_eq!(*selected, Selection::Profile("par-new".into()));
    s.ok();
}

#[test]
fn menus_have_letters() {
    let mut s = open("letters");
    s.press("Profiles");
    s.press("par-rgbw");
    let channels = |s: &Setup| {
        let profile = s.editor().document.profiles["par-rgbw"].clone().unwrap();
        profile.modes[0].components.clone()
    };
    use craptrix_core::project::Component::{Amber, Uv, WarmWhite};
    for (key, expected) in [(Key::U, Uv), (Key::A, Amber), (Key::H, WarmWhite)] {
        let count = channels(&s).len();
        // The panel is longer than the window by the last one.
        s.harness.get_by_label("Add colour").scroll_to_me();
        s.harness.run_steps(40);
        s.press("Add colour");
        s.screenshot("letters");
        s.harness.key_press(key);
        s.harness.run_steps(3);
        let now = channels(&s);
        assert_eq!((now.len(), *now.last().unwrap()), (count + 1, expected));
        assert!(!egui::Popup::is_any_open(&s.harness.ctx), "it should close");
    }

    // They mean the menu's own things, even where the letter does something
    // else without it, and the letter isn't typed into the field it opens.
    s.press("Stage");
    s.harness.state_mut().selection = Selection::None;
    s.harness.get_by_label("par  6").click_secondary();
    s.harness.run_steps(3);
    s.screenshot("list-letters");
    s.event(egui::Event::Text("r".to_owned()));
    s.harness.key_press(Key::R);
    s.harness.run_steps(3);
    let renaming = s.editor().renaming.as_ref().expect("a name to type");
    assert_eq!(renaming.text, "par");
    s.harness.key_press(Key::Escape);
    s.harness.run_steps(3);

    // A list of options, from inside of a dialog that types into its search.
    s.harness.key_press(Key::A);
    s.harness.run_steps(3);
    s.event(egui::Event::Text("par-rgbw".to_owned()));
    s.screenshot("insert-stage");
    let role = egui::accesskit::Role::ComboBox;
    s.harness.get_by_role_and_label(role, "Mode").click();
    s.harness.run_steps(3);
    s.screenshot("mode-letters");
    s.harness.key_press(Key::Num4);
    s.harness.run_steps(3);
    let insert = s.editor().insert.as_ref().unwrap();
    assert_eq!(insert.mode.as_deref(), Some("4 channel"));
    assert_eq!(insert.search, "par-rgbw");
}

#[test]
fn projects_have_names() {
    let mut s = open("names");
    s.harness.state_mut().memory = Some(s.dir.join("memory/workspaces.toml"));
    let ctx = s.harness.ctx.clone();
    assert_eq!(s.editor().titled, "Craptrix - project.toml");
    s.harness.state_mut().leave(&ctx, Leaving::New);
    s.harness.run_steps(3);
    s.event(egui::Event::Text("Bob's \"big\" show".to_owned()));
    s.screenshot("naming");
    s.harness.key_press(Key::Enter);
    s.opened();
    let title = "Craptrix - Bob's \"big\" show";
    assert_eq!(s.editor().titled, title);
    assert!(!s.editor().document.is_dirty(), "nothing to lose yet");
    assert!(!s.editor().document.can_undo());

    // The name stays with it, whatever its file is called.
    let path = s.dir.join("named/other.toml");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    assert!(s.harness.state_mut().save_as(&path));
    s.harness.run_steps(3);
    assert_eq!(s.editor().titled, title);
    s.harness.state_mut().open(&path);
    s.opened();
    assert_eq!(s.editor().titled, title);

    // Without one, it goes by its file.
    s.harness.state_mut().ask_name();
    s.harness.run_steps(3);
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.harness.key_press(Key::Backspace);
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    assert_eq!(s.editor().titled, "Craptrix - other.toml — Edited");
    s.harness.state_mut().document.undo();
    s.harness.run_steps(3);
    assert_eq!(s.editor().titled, title);
}

#[test]
fn opening_holds_nothing_up() {
    let mut s = open("opening");
    let old = s.editor().document.path.clone();
    let (go, wait) = std::sync::mpsc::channel::<()>();
    let path = s.dir.join("slow.toml");
    std::fs::copy(&old, &path).unwrap();
    let slow = path.clone();
    let slowly = move || {
        let _ = wait.recv();
        Document::open(&slow)
    };
    s.harness.state_mut().load("slow.toml".into(), slowly);
    s.harness.run_steps(3);
    // The old one is still there, but takes no more edits.
    let count = s.project().fixtures.len();
    s.harness.state_mut().selection = Selection::fixture(PAR);
    s.harness.key_press(Key::Delete);
    thread::sleep(Duration::from_millis(250));
    s.harness.run_steps(3);
    s.harness.get_by_label("Opening slow.toml");
    s.screenshot("opening");
    assert_eq!(s.editor().document.path, old);
    assert_eq!(s.project().fixtures.len(), count);
    go.send(()).unwrap();
    s.opened();
    assert_eq!(s.editor().document.path, path.canonicalize().unwrap());

    // The old engine takes a moment to stop, which isn't waited for either.
    let document = Document::open(&old).unwrap();
    let engine = &mut s.harness.state_mut().engine;
    let (hold, held) = std::sync::mpsc::channel::<()>();
    engine.stop();
    engine.thread = Some(thread::spawn(move || {
        let _ = held.recv();
        Ok(())
    }));
    engine.replace(&document).unwrap();
    let shared = engine.shared.clone();
    thread::sleep(Duration::from_millis(300));
    assert!(lock(&shared.status).sources.is_empty(), "one at a time");
    drop(hold);
    thread::sleep(Duration::from_millis(1000));
    assert!(!lock(&shared.status).sources.is_empty(), "it took over");

    // Cancelling stays where we are.
    let (_go, wait) = std::sync::mpsc::channel::<()>();
    let never = move || {
        let _ = wait.recv();
        anyhow::bail!("nobody should hear of this")
    };
    s.harness.state_mut().load("never.toml".into(), never);
    thread::sleep(Duration::from_millis(250));
    s.harness.run_steps(3);
    s.press("Cancel");
    assert!(s.editor().opening.is_none() && s.editor().message.is_none());
}

#[test]
fn file_dialogs_hold_nothing_up() {
    use super::files::Purpose;
    let mut s = open("dialogs");
    let old = s.editor().document.path.clone();
    // Stands in for the system's dialog, which answers at some point.
    let ask = |s: &mut Setup, purpose: Purpose| {
        let (answer, answered) = std::sync::mpsc::channel::<Option<PathBuf>>();
        let dialog = std::future::poll_fn(move |_| match answered.try_recv() {
            Ok(path) => std::task::Poll::Ready(path.map(rfd::FileHandle::from)),
            Err(_) => std::task::Poll::Pending,
        });
        s.harness.state_mut().pick_file(purpose, dialog);
        s.harness.run_steps(5);
        assert!(s.editor().picking.is_some());
        answer
    };
    s.harness.state_mut().selection = Selection::fixture(PAR);
    let answer = ask(&mut s, Purpose::Open);
    // Keys are for the dialog.
    let count = s.project().fixtures.len();
    s.harness.key_press(Key::Delete);
    s.harness.run_steps(3);
    assert_eq!(s.project().fixtures.len(), count);
    answer.send(None).unwrap();
    s.harness.run_steps(3);
    assert!(s.editor().picking.is_none() && s.editor().opening.is_none());
    assert_eq!(s.editor().document.path, old);

    // Saving goes on to whatever was waiting for it, unless it is cancelled.
    let other = s.dir.join("other.toml");
    std::fs::copy(&old, &other).unwrap();
    let editor = s.harness.state_mut();
    editor.document.edit(None, |d| edit::set(d, &[], "fps", 30));
    let then = || Purpose::Save(Some(Leaving::OpenThis(other.clone())));
    let answer = ask(&mut s, then());
    answer.send(None).unwrap();
    s.harness.run_steps(3);
    assert_eq!(s.editor().document.path, old);
    assert!(s.editor().document.is_dirty());
    let answer = ask(&mut s, then());
    let saved = s.dir.join("saved.toml");
    answer.send(Some(saved.clone())).unwrap();
    s.harness.run_steps(1);
    s.opened();
    assert_eq!(s.editor().document.path, other.canonicalize().unwrap());
    assert!(std::fs::read_to_string(saved).unwrap().contains("fps = 30"));
}

#[test]
fn groups_open_and_close_in_the_list() {
    let mut s = open("tree");
    // Only groups of groups are open to begin with.
    assert!(s.harness.query_by_label("panel  2").is_some());
    assert!(s.harness.query_by_label("par 3").is_none());
    s.harness.state_mut().selection = Selection::fixture(PAR);
    s.harness.run_steps(3);
    s.screenshot("tree-closed");
    s.press("Open par");
    assert_eq!(s.editor().selection, Selection::fixture(PAR), "not a click");
    s.screenshot("tree-open");
    s.press("par 4");
    assert_eq!(s.editor().selection, Selection::fixture(PAR + 1));
    // It stays open under another name.
    s.rename("par  6", "front", Key::Enter);
    assert!(s.harness.query_by_label("par 4").is_some());
    s.press("Close front");
    assert!(s.harness.query_by_label("par 4").is_none());
    s.press("Close sides");
    assert!(s.harness.query_by_label("panel  2").is_none());
}

#[test]
fn every_list_action_works_on_every_kind_of_line() {
    let mut s = open("actions");
    for group in ["par", "panel", "burst"] {
        s.press(&format!("Open {group}"));
    }
    let before = s.editor().document.text().to_owned();
    let undo = |s: &mut Setup| {
        while s.editor().document.can_undo() {
            s.harness.state_mut().document.undo();
        }
        s.harness.state_mut().selection = Selection::None;
        s.harness.run_steps(40);
        assert_eq!(s.editor().document.text(), before);
    };
    for line in ["burst 1", "burst 8", "panel 2", "par 3", "par 6"] {
        for action in ["Rename", "Cut", "Duplicate", "Group", "Delete"] {
            s.list_menu(line, action);
            s.harness.key_press(Key::Escape);
            s.harness.run_steps(3);
            undo(&mut s);
        }
    }
    for line in ["burst  8", "sides  2", "panel  2", "par  6"] {
        for action in ["Rename", "Cut", "Duplicate", "Ungroup", "Delete"] {
            s.list_menu(line, action);
            s.harness.key_press(Key::Escape);
            s.harness.run_steps(3);
            undo(&mut s);
        }
    }
    // The same on the stage.
    for action in ["Duplicate", "Group", "Delete"] {
        let pos = s.editor().screen_position(-1.2, -4.0);
        s.harness.hover_at(pos);
        s.harness.run_steps(1);
        for pressed in [true, false] {
            s.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        s.harness.run_steps(3);
        let key = [("Duplicate", Key::D), ("Group", Key::G), ("Delete", Key::E)];
        let (_, key) = key.into_iter().find(|(a, _)| *a == action).unwrap();
        s.harness.key_press(key);
        s.harness.run_steps(3);
        assert!(s.editor().document.can_undo(), "{action}");
        undo(&mut s);
    }
    // And in the other lists.
    s.press("Video");
    for line in ["main", "1: main"] {
        for action in ["Rename", "Duplicate", "Delete"] {
            s.list_menu(line, action);
            s.harness.key_press(Key::Escape);
            s.harness.run_steps(3);
            undo(&mut s);
        }
    }
}

/// What is left of a project's folder after a crash, somewhere else.
fn crashed(s: &Setup, name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("craptrix-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("profiles")).unwrap();
    for folder in ["", "profiles"] {
        for file in std::fs::read_dir(s.dir.join(folder)).unwrap().flatten() {
            if file.path().is_file() {
                std::fs::copy(file.path(), dir.join(folder).join(file.file_name())).unwrap();
            }
        }
    }
    dir
}

#[test]
fn restores_edits_after_a_crash() {
    let mut s = open("crash");
    let kept = s.dir.join("project.toml.unsaved");
    let saved = s.editor().document.text().to_owned();
    s.harness.state_mut().add_fixture("par-rgbw");
    s.harness.state_mut().document.delete_profile("panel-16x16");
    let edited = s.editor().document.text().to_owned();
    assert!(!kept.exists());
    thread::sleep(KEEP);
    s.harness.run_steps(2);
    assert!(kept.exists());
    // It is of a window that is still there.
    assert!(s.editor().document.find_lost().unwrap().is_none());

    // The copy isn't locked, just as after a crash.
    let dir = crashed(&s, "crash-restore");
    let mut other = start(dir.clone(), &dir.join("project.toml"));
    other.harness.state_mut().look_for_lost();
    other.harness.run_steps(3);
    other.screenshot("restore");
    assert_eq!(other.editor().document.text(), saved, "it asks first");
    other.press("Restore");
    assert_eq!(other.editor().document.text(), edited);
    assert!(!other.editor().document.profiles.contains_key("panel-16x16"));
    assert!(other.editor().document.is_dirty() && !other.editor().document.has_conflict());
    // They stay safe until they are saved.
    assert!(other.editor().document.find_lost().unwrap().is_none());
    let left = |dir: &Path| {
        let files = std::fs::read_dir(dir).unwrap().flatten();
        let names = files.map(|f| f.file_name().into_string().unwrap());
        names.filter(|n| n.contains(".unsaved")).count()
    };
    assert_eq!(left(&dir), 1);
    other.harness.state_mut().document.undo();
    assert_eq!(other.editor().document.text(), saved);
    other.harness.state_mut().document.redo();
    other.harness.state_mut().document.save().unwrap();
    other.harness.state_mut().keep_edits();
    assert_eq!(left(&dir), 0);

    // Somebody has changed the file since.
    let dir = crashed(&s, "crash-conflict");
    let theirs = saved.replace("[[zones]]", "# Theirs.\n[[zones]]");
    std::fs::write(dir.join("project.toml"), theirs).unwrap();
    let mut other = start(dir.clone(), &dir.join("project.toml"));
    other.harness.state_mut().look_for_lost();
    other.harness.run_steps(3);
    other.press("Restore");
    assert!(other.editor().document.has_conflict());

    // Or they aren't wanted.
    let dir = crashed(&s, "crash-discard");
    let mut other = start(dir.clone(), &dir.join("project.toml"));
    other.harness.state_mut().look_for_lost();
    other.harness.run_steps(3);
    other.press("Discard");
    assert!(other.editor().lost.is_none() && left(&dir) == 0);
    assert_eq!(other.editor().document.text(), saved);

    // Nothing is left behind after undoing it all, or "Don't save".
    while s.editor().document.can_undo() {
        s.harness.state_mut().document.undo();
    }
    s.harness.state_mut().keep_edits();
    assert!(!kept.exists());
    s.harness.state_mut().add_fixture("par-rgbw");
    s.harness.state_mut().keep_edits();
    assert!(kept.exists());
    s.harness.state_mut().may_close = true;
    eframe::App::on_exit(s.harness.state_mut());
    assert!(!kept.exists());
}

#[test]
fn a_panic_keeps_the_last_edits() {
    let s = open("panic");
    let path = s.editor().document.path.clone();
    let mut document = Document::open(&path).unwrap();
    let result = thread::spawn(move || {
        document.edit(None, |d| edit::set(d, &[], "fps", 31));
        panic!("on purpose");
    });
    assert!(result.join().is_err());
    let found = s.editor().document.find_lost().unwrap().unwrap();
    let mut document = Document::open(&path).unwrap();
    document.restore(found).unwrap();
    assert_eq!(document.project.fps, 31.0);
}

#[test]
fn restores_a_project_that_was_never_saved() {
    let mut s = open("crash-untitled");
    let memory = s.dir.join("memory/workspaces.toml");
    s.harness.state_mut().memory = Some(memory.clone());
    let path = memory.with_file_name("Untitled").join("Untitled.toml");
    let lost = thread::spawn({
        let path = path.clone();
        move || {
            let mut document = Document::untitled(&path, "Tour").unwrap();
            document.edit(None, |d| edit::set(d, &[], "fps", 31));
            panic!("on purpose");
        }
    });
    assert!(lost.join().is_err());
    s.harness.state_mut().look_for_untitled();
    s.harness.run_steps(3);
    s.harness.get_by_label("Restore unsaved edits to Tour?");
    s.press("Restore");
    s.opened();
    assert_eq!(s.project().fps, 31.0);
    let document = &s.editor().document;
    assert!(document.is_untitled && document.is_dirty());
    assert_eq!(document.name(), "Tour");
    assert!(s.editor().message.is_none(), "{:?}", s.editor().message);
    let new = s.dir.join("tour.toml");
    assert!(s.harness.state_mut().save_as(&new));
    s.harness.state_mut().keep_edits();
    assert!(!path.with_extension("toml.unsaved").exists());
}

#[test]
fn a_new_group_stays_in_the_group_around_it() {
    let mut s = open("nesting");
    let at = |s: &Setup| -> Vec<glam::Vec2> {
        let project = s.project();
        let all = 0..project.fixtures.len();
        all.map(|i| Target::Fixture(i).world(&project).at).collect()
    };
    // Even if that is turned.
    s.harness
        .state_mut()
        .document
        .edit(None, |d| edit::set(d, &edit::group(2), "rotation", 30));
    s.harness.run_steps(3);
    let before = at(&s);
    let find = |s: &Setup, name: &str| {
        let project = s.project();
        project
            .fixtures
            .iter()
            .position(|f| f.name == name)
            .unwrap()
    };
    let group = |s: &mut Setup, names: [&str; 2]| {
        let set = names.map(|n| find(s, n)).into();
        s.harness.state_mut().selection = Selection::Fixtures(set);
        s.harness.state_mut().add_group();
        s.harness.run_steps(3);
        let Selection::Group(i) = s.editor().selection else {
            panic!("it should be selected");
        };
        for (a, b) in before.iter().zip(at(s)) {
            assert!(a.distance(b) < 0.001, "{a} moved to {b}");
        }
        s.project().groups[i].group.clone()
    };
    assert_eq!(
        group(&mut s, ["panel 1", "panel 2"]).as_deref(),
        Some("panel")
    );
    s.harness.state_mut().document.undo();
    let inner = group(&mut s, ["par 3", "par 4"]);
    assert_eq!(inner.as_deref(), Some("par"));
    // One is deeper in than the other.
    assert_eq!(group(&mut s, ["par 3", "par 5"]).as_deref(), Some("par"));
    // They have none in common.
    assert_eq!(group(&mut s, ["par 1", "panel 1"]), None);
}

#[test]
fn tools_stay_put_between_workspaces() {
    let mut s = open("tools");
    let mut place = |workspace: &str, role, label| {
        s.press(workspace);
        s.screenshot(&format!("tools-{workspace}"));
        s.harness.get_by_role_and_label(role, label).rect()
    };
    use egui::accesskit::Role::{CheckBox, Slider};
    let stage = place("Stage", Slider, "Picture");
    assert_eq!(place("Show", Slider, "Picture"), stage);
    let stage = place("Stage", CheckBox, "Snap");
    assert_eq!(place("Video", CheckBox, "Snap"), stage);
    assert_eq!(place("Profiles", CheckBox, "Snap"), stage);
}

impl Setup {
    fn right_click(&mut self, pos: egui::Pos2) {
        self.harness.hover_at(pos);
        self.harness.run_steps(1);
        for pressed in [true, false] {
            self.event(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
        }
        self.harness.run_steps(3);
    }
}

#[test]
fn right_click_works_wherever_there_are_fixtures() {
    let mut s = open("right-click");
    s.press("Patch");
    s.press("Fixture sheet");
    let pos = s.harness.get_by_label("par 3").rect().center();
    s.right_click(pos);
    s.screenshot("sheet-menu");
    assert_eq!(s.editor().selection, Selection::fixture(PAR));
    s.press_in_menu("Unpatch");
    assert_eq!(s.project().fixtures[PAR].address, None);
    // On a field of a selected row as well, where all of them stay selected.
    s.harness.state_mut().selection = Selection::Fixtures([PAR, PAR + 1].into());
    s.harness.run_steps(3);
    s.right_click(pos);
    s.press_in_menu("Delete");
    assert_eq!(s.project().fixtures.len(), 14);
    s.harness.state_mut().document.undo();
    s.harness.state_mut().document.undo();
    s.harness.state_mut().selection = Selection::None;

    s.press("Universes");
    s.harness.run_steps(40);
    let pos = s.editor().universe_view.screen_position("3.10");
    s.right_click(pos);
    s.screenshot("universe-menu");
    assert_eq!(s.editor().selection, Selection::fixture(4));
    s.press_in_menu("Duplicate");
    assert_eq!(s.project().fixtures.len(), 17);
    s.harness.state_mut().document.undo();

    s.press("Stage");
    s.press("Position sheet");
    let pos = s.harness.get_by_label("burst 2").rect().center();
    s.right_click(pos);
    // There is a column of the same name.
    s.harness.key_press(Key::G);
    s.harness.run_steps(3);
    assert!(matches!(s.editor().selection, Selection::Group(_)));
    s.ok();
}

#[test]
fn warns_about_video_and_nodes_that_are_missing() {
    let mut s = open("missing");
    let status = |s: &Setup, text: &str| {
        let mut status = lock(&s.editor().shared.status);
        status.sources.insert("main".into(), text.into());
    };
    thread::sleep(Duration::from_millis(300));
    s.harness.run_steps(3);
    s.harness.get_by_label("1 warning");
    status(&s, "waiting for video");
    s.harness.run_steps(3);
    s.press("2 warnings");
    s.screenshot("missing");
    s.press("main: waiting for video");
    assert_eq!(s.editor().workspace, Workspace::Video);
    assert_eq!(s.editor().selection, Selection::Source("main".into()));
    status(&s, "connected");
    s.harness.run_steps(3);
    s.harness.get_by_label("1 warning");
}

#[test]
fn nodes_are_a_list_like_the_others() {
    let mut s = open("node-list");
    s.press("Patch");
    s.press("Nodes");
    let names =
        |s: &Setup| -> Vec<String> { s.project().nodes.iter().map(|n| n.name.clone()).collect() };
    s.list_menu("pixels  Art-Net", "Duplicate");
    assert_eq!(names(&s), ["pixels", "pixels 2"]);
    assert_eq!(s.editor().node, 1, "the copy is open");
    assert_eq!(s.project().nodes[0].address, s.project().nodes[1].address);
    s.press("pixels  Art-Net");
    assert_eq!(s.editor().node, 0);
    s.rename("pixels 2  Art-Net", "floor", Key::Enter);
    assert_eq!(names(&s), ["pixels", "floor"]);
    s.screenshot("node-list");
    // Whatever is selected in the other views isn't what this is about.
    s.harness.state_mut().selection = Selection::fixture(0);
    s.list_menu("pixels  Art-Net", "Delete");
    assert_eq!(names(&s), ["floor"]);
    assert_eq!(s.project().fixtures.len(), 16);
    s.press("Delete");
    assert!(names(&s).is_empty());
    s.screenshot("no-nodes");
    s.press("Add node");
    s.press_in_menu("sACN");
    assert_eq!(names(&s), ["node"]);
}

#[test]
fn the_frame_rate_is_with_the_show() {
    let mut s = open("frame-rate");
    s.press("Show");
    let note = "Restart Craptrix to use this.";
    assert!(s.harness.query_by_label(note).is_none());
    s.type_number("Frame rate", 0, "30");
    assert_eq!(s.project().fps, 30.0);
    s.harness.get_by_label(note);
    s.screenshot("frame-rate");
}

#[test]
fn nodes_fit_a_small_window() {
    let mut s = open("small");
    s.harness.set_size(egui::vec2(800.0, 500.0));
    s.press("Patch");
    s.press("Nodes");
    s.press("Every universe");
    s.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    s.harness.run_steps(3);
    s.screenshot("nodes-small");
    s.press("Delete ports");
    s.harness.get_by_label("No ports");
}

#[test]
fn groups_say_what_they_are_inside_of() {
    let mut s = open("inside");
    s.press("panel  2");
    s.choose("Inside", "(none)");
    let project = s.project();
    let panel = project.groups.iter().find(|g| g.name == "panel").unwrap();
    assert_eq!(panel.group, None);
    s.screenshot("inside");
}

#[test]
fn the_stage_and_its_list_have_the_same_menu() {
    let mut s = open("same-menu");
    let all = [
        "Add fixtures",
        "Rename",
        "Cut",
        "Copy",
        "Paste",
        "Duplicate",
        "Group",
        "Delete",
    ];
    // Renaming from the stage opens the groups that the line is in.
    let pos = s.editor().screen_position(-1.2, -4.0);
    s.right_click(pos);
    for text in all {
        assert!(s.harness.query_all_by_label_contains(text).count() > 0);
    }
    s.press_in_menu("Rename");
    s.harness.run_steps(3);
    s.event(egui::Event::Text("middle".to_owned()));
    s.screenshot("rename-from-stage");
    s.harness.key_press(Key::Enter);
    s.harness.run_steps(3);
    assert_eq!(s.project().fixtures[PAR].name, "middle");

    s.harness.get_by_label("middle  spot 3").click_secondary();
    s.harness.run_steps(3);
    for text in all {
        assert!(s.harness.query_all_by_label_contains(text).count() > 0);
    }
    s.screenshot("stage-list-menu");
    let count = s.project().fixtures.len();
    s.press_in_menu("Cut");
    assert_eq!(s.project().fixtures.len(), count - 1);
}

#[test]
fn sources_and_nodes_say_how_they_are_the_same_way() {
    let mut s = open("states");
    thread::sleep(Duration::from_millis(300));
    s.press("Show");
    s.harness.get_by_label("Connected");
    s.harness.get_by_label("Not sending");
    s.screenshot("states-good");
    let problem = "NDI isn't installed. Get it from https://ndi.video/tools/";
    let mut status = lock(&s.editor().shared.status);
    status.sources.insert("main".into(), problem.into());
    drop(status);
    s.harness.run_steps(3);
    s.harness.get_by_label(problem);
    s.screenshot("states-bad");
    s.press("Video");
    s.press("main");
    // In the list, and in the panel of the source.
    assert_eq!(s.harness.get_all_by_label(problem).count(), 2);
    s.screenshot("states-video");
}

#[test]
fn empty_places_say_how_to_begin() {
    let mut s = open("blank");
    let editor = s.harness.state_mut();
    editor.document.edit(None, |d| {
        for key in ["fixtures", "groups", "zones", "sources", "nodes"] {
            d.remove(key);
        }
    });
    editor.selection = Selection::None;
    s.harness.run_steps(3);
    for (workspace, view, text) in [
        ("Stage", None, "No fixtures yet"),
        ("Patch", Some("Fixture sheet"), "No fixtures yet"),
        ("Patch", Some("Universes"), "No fixtures yet"),
        (
            "Patch",
            Some("Nodes"),
            "Nodes send the universes to your lights",
        ),
        ("Video", None, "No video yet"),
    ] {
        s.press(workspace);
        if let Some(view) = view {
            s.press(view);
        }
        s.harness.get_by_label(text);
        s.screenshot(&format!("blank-{}", view.unwrap_or(workspace)));
    }
    s.press("Add source");
    s.press_in_menu("Test pattern");
    s.press("Add zone");
    assert_eq!(s.project().zones.len(), 1);
    assert_eq!(s.editor().selection, Selection::Zone(0));
    s.press("Stage");
    // One in the strip, and one in the middle.
    assert_eq!(s.harness.get_all_by_label("Add fixtures").count(), 2);
    s.harness
        .get_all_by_label("Add fixtures")
        .last()
        .unwrap()
        .click();
    s.harness.run_steps(3);
    assert!(s.editor().insert.is_some());
}

#[test]
fn adding_fits_a_small_window() {
    let mut s = open("insert-small");
    s.harness.set_size(egui::vec2(800.0, 500.0));
    s.press("Patch");
    s.press("Add fixtures");
    s.screenshot("insert-small");
    let add = s.harness.get_by_label("Add").rect();
    assert!(add.bottom() < 500.0, "{add:?}");
}

#[test]
fn a_library_without_profiles_says_how_to_begin() {
    let mut s = open("no-profiles");
    s.press("Profiles");
    let editor = s.harness.state_mut();
    editor.selection = Selection::None;
    editor.document.profiles.clear();
    s.harness.run_steps(3);
    s.harness.get_by_label("No profiles yet");
    s.screenshot("blank-Profiles");
    s.press("Add profile");
    s.press_in_menu("Single light");
    assert!(matches!(s.editor().selection, Selection::Profile(_)));
}

/// Redraws the pictures in the README. From the root of the repository:
/// `CRAPTRIX_SCREENSHOTS=$PWD/docs/screenshots cargo test pictures_for -- --ignored`
#[test]
#[ignore = "only for new pictures"]
fn pictures_for_the_readme() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/festival/project.toml");
    let dir = std::env::temp_dir().join(format!("craptrix-readme-{}", std::process::id()));
    let mut s = start_scaled(dir, &path, 2.0);
    let picture = |s: &mut Setup, name: &str| {
        s.harness.event(egui::Event::PointerGone);
        s.harness.run_steps(40);
        s.screenshot(name);
    };
    s.press("Show");
    // So that the lights stand out.
    s.harness.state_mut().live.video = 0.1;
    picture(&mut s, "show");
    s.press("Stage");
    let groups = &s.project().groups;
    let diamond = groups.iter().position(|g| g.name == "diamonds");
    s.harness.state_mut().selection = diamond.map_or(Selection::None, Selection::Group);
    picture(&mut s, "stage");
    s.harness.state_mut().selection = Selection::fixture(0);
    s.press("Patch");
    s.press("Universes");
    picture(&mut s, "universes");
    let profile = s.project().fixtures[0].profile.clone();
    s.press("Profiles");
    s.harness.state_mut().open_profile(&profile, 0);
    picture(&mut s, "profile");
}

#[test]
fn panels_keep_their_width() {
    let mut s = open("steady");
    let views = [
        ("Patch", Some("Fixture sheet")),
        ("Patch", Some("Universes")),
        ("Patch", Some("Nodes")),
        ("Stage", None),
        ("Video", None),
        ("Show", None),
        ("Profiles", None),
    ];
    for (workspace, view) in views {
        s.press(workspace);
        if let Some(view) = view {
            s.press(view);
        }
        let selections = [
            Selection::None,
            Selection::fixture(0),
            Selection::Fixtures([0, 1, PAR].into()),
            Selection::Group(0),
            Selection::Zone(0),
            Selection::Source("main".into()),
            Selection::Profile("par-rgbw".into()),
        ];
        for selection in selections {
            s.harness.state_mut().selection = selection.clone();
            s.harness.run_steps(5);
            let before = s.lefts();
            s.harness.run_steps(60);
            for (label, left) in s.lefts() {
                // The frame rate comes and goes.
                let was = before.get(&label).unwrap_or(&left);
                assert_eq!(
                    left, *was,
                    "{label:?} in {workspace} {view:?}, {selection:?}"
                );
            }
        }
    }
}

impl Setup {
    /// Where everything that has a label begins.
    fn lefts(&self) -> std::collections::HashMap<String, Vec<i32>> {
        let mut lefts = std::collections::HashMap::<_, Vec<_>>::new();
        for node in self.harness.query_all_by(|n| n.label().is_some()) {
            let label = egui_kittest::kittest::NodeT::accesskit_node(&node).label();
            let left = node.rect().left().round() as i32;
            lefts.entry(label.unwrap()).or_default().push(left);
        }
        lefts
    }
}
