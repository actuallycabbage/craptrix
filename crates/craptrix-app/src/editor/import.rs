//! Making profiles from GDTF files.

use std::path::Path;

use craptrix_core::{layout::Cell, project::FixedChannel};
use craptrix_gdtf::{Fixture, Pixels, to_toml};
use eframe::egui::{
    Color32, Context, CornerRadius, Grid, Id, Key, Mesh, Modal, Modifiers, RichText, ScrollArea,
    Sense, Shape, Stroke, TextEdit, Ui, vec2,
};
use glam::Vec2;

use super::{
    ERROR, Editor, Workspace,
    canvas::{BACKGROUND, WHITE, outline, quad},
    fields::{add_labelled, at_right, number, primary, stack, swatches, title},
    files::Purpose,
    profile::{corners, draw_flow, pixel_color},
    style::bold,
};

const WARNING: Color32 = Color32::from_rgb(230, 180, 80);
const PICTURE: f32 = 340.0;

/// A file that has been read, while deciding what to take from it.
pub struct Import {
    fixture: Fixture,
    name: String,
    /// Which modes to take.
    wanted: Vec<bool>,
    shown: usize,
}

impl Import {
    fn new(fixture: Fixture) -> Self {
        // The one with the most pixels, and then the fewest channels.
        let rank = |i: &usize| {
            let pixels = fixture.modes[*i].pixels.as_ref();
            pixels.map_or((0, 0), |p| {
                let others = p.before.len() + p.after.len();
                let lit = p.cells.len() * p.components.len();
                (p.cells.len(), usize::MAX - others - lit)
            })
        };
        let shown = (0..fixture.modes.len()).max_by_key(rank).unwrap_or(0);
        let is_usable = |i: usize| fixture.modes[i].pixels.is_ok();
        Self {
            name: file_name(&format!("{} {}", fixture.manufacturer, fixture.name)),
            wanted: (0..fixture.modes.len())
                .map(|i| i == shown && is_usable(i))
                .collect(),
            shown,
            fixture,
        }
    }

    /// Shows another mode. If the last one was the only one to be added, this
    /// one is now, so that what you see is what you get.
    fn show(&mut self, i: usize) {
        let ticked = self.wanted.iter().filter(|w| **w).count();
        let is_only = ticked == 1 && self.wanted[self.shown];
        if is_only && self.fixture.modes[i].pixels.is_ok() {
            self.wanted[self.shown] = false;
            self.wanted[i] = true;
        }
        self.shown = i;
    }
}

/// `"Robe Lighting Robin T1"` as `robe-lighting-robin-t1`.
fn file_name(name: &str) -> String {
    let lower = name.to_lowercase();
    let words = lower.split(|c: char| !c.is_alphanumeric());
    let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
    match words.is_empty() {
        true => "imported".into(),
        false => words.join("-"),
    }
}

impl Editor {
    pub(super) fn pick_gdtf(&mut self) {
        let dialog = rfd::AsyncFileDialog::new().add_filter("GDTF", &["gdtf"]);
        self.pick_file(Purpose::Gdtf, dialog.pick_file());
    }

    pub(super) fn dropped_files(&mut self, ctx: &Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if let Some(file) = dropped.first()
            && self.picking.is_none()
        {
            self.open_gdtf(file.path());
        }
    }

    pub(super) fn open_gdtf(&mut self, path: &Path) {
        let is_gdtf = path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("gdtf"));
        let read = match is_gdtf {
            false => Err("only GDTF files can be dropped here".to_owned()),
            true => std::fs::read(path)
                .map_err(|e| e.to_string())
                .and_then(|file| craptrix_gdtf::read(&file).map_err(|e| e.to_string())),
        };
        match read {
            Err(problem) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.message = Some(format!("{name}: {problem}"));
            }
            Ok(fixture) => {
                let mut import = Import::new(fixture);
                import.name = self.document.unused_profile_name(&import.name);
                self.import = Some(import);
                self.go(Workspace::Profiles);
            }
        }
    }

    pub(super) fn import_window(&mut self, ctx: &Context) {
        let Some(mut import) = self.import.take() else {
            return;
        };
        let (mut done, mut cancelled) = (false, false);
        let modal = Modal::new(Id::unique("import"))
            .frame(super::style::dialog(ctx))
            .show(ctx, |ui| {
                ui.heading(format!("Import {}", import.fixture.name));
                ui.add_space(6.0);
                ui.scope(|ui| {
                    ui.set_max_width(340.0);
                    stack(ui, "import name", |ui| {
                        title(ui, "Name");
                        let field = TextEdit::singleline(&mut import.name);
                        add_labelled(ui, field.desired_width(f32::INFINITY));
                    });
                });
                let problem = self.document.profile_name_problem(import.name.trim(), "");
                if let Some(problem) = &problem {
                    ui.colored_label(ERROR, problem);
                }
                ui.separator();
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(210.0);
                        mode_list(ui, &mut import);
                    });
                    ui.add_space(12.0);
                    if let Some(mode) = import.fixture.modes.get_mut(import.shown) {
                        match &mut mode.pixels {
                            Ok(pixels) => show_mode(ui, import.shown, pixels),
                            Err(problem) => {
                                ui.colored_label(ERROR, format!("Can't be used. {problem}."));
                            }
                        }
                    }
                });
                ui.separator();
                let ok = problem.is_none() && import.wanted.contains(&true);
                ui.horizontal(|ui| {
                    at_right(ui, |ui| {
                        done = primary(ui, ok, "Add profile").clicked();
                        cancelled = ui.button("Cancel").clicked();
                    });
                });
                done |= ok && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            });
        if done {
            let modes: Vec<usize> = (0..import.wanted.len())
                .filter(|i| import.wanted[*i])
                .collect();
            let name = import.name.trim();
            let text = to_toml(&import.fixture, &modes);
            self.document.add_profile(name, &text);
            self.open_profile(name, 0);
        } else if !cancelled && !modal.should_close() {
            self.import = Some(import);
        }
    }
}

fn mode_list(ui: &mut Ui, import: &mut Import) {
    ui.label(bold("Modes"));
    let mut picked = None;
    ScrollArea::vertical()
        .id_salt("import modes")
        .max_height(PICTURE)
        .show(ui, |ui| {
            for (i, mode) in import.fixture.modes.iter().enumerate() {
                ui.horizontal(|ui| {
                    let usable = mode.pixels.is_ok();
                    ui.add_enabled_ui(usable, |ui| {
                        if ui.checkbox(&mut import.wanted[i], "").changed() {
                            import.shown = i;
                        }
                    });
                    let mut name = RichText::new(&mode.name);
                    if !usable {
                        name = name.weak();
                    }
                    if ui.selectable_label(import.shown == i, name).clicked() {
                        picked = Some(i);
                    }
                });
            }
        });
    if let Some(i) = picked {
        import.show(i);
    }
}

fn show_mode(ui: &mut Ui, shown: usize, pixels: &mut Pixels) {
    ui.vertical(|ui| {
        ui.set_width(PICTURE);
        let size = picture(ui, &pixels.cells, vec2(PICTURE, PICTURE), true);
        let count = pixels.cells.len();
        ui.label(format!(
            "{count} {}, {:.0} × {:.0} mm",
            if count == 1 { "pixel" } else { "pixels" },
            size.x,
            size.y
        ));
        ui.weak("From the front");
        for note in &pixels.notes {
            ui.colored_label(WARNING, note);
        }
    });
    ui.add_space(12.0);
    ui.vertical(|ui| {
        ui.set_width(330.0);
        ui.label(bold("Other channels"));
        ui.weak("Held at these values");
        let lit = pixels.cells.len() * channels_each(pixels);
        let after = pixels.before.len() + lit + 1;
        ScrollArea::vertical()
            .id_salt(("import channels", shown))
            .auto_shrink([false, true])
            .max_height(PICTURE)
            .show(ui, |ui| {
                Grid::new("import channels")
                    .num_columns(3)
                    .striped(true)
                    .show(ui, |ui| {
                        fixed_rows(ui, 1, &mut pixels.before);
                        ui.monospace(format!("{}-{}", pixels.before.len() + 1, after - 1));
                        swatches(ui, &pixels.components);
                        ui.label(bold("Pixels"));
                        ui.end_row();
                        fixed_rows(ui, after, &mut pixels.after);
                    });
            });
    });
}

fn channels_each(pixels: &Pixels) -> usize {
    use craptrix_core::project::BitDepth;
    match pixels.bit_depth {
        BitDepth::Eight => pixels.components.len(),
        BitDepth::Sixteen => pixels.components.len() * 2,
    }
}

fn fixed_rows(ui: &mut Ui, first: usize, channels: &mut [FixedChannel]) {
    for (i, channel) in channels.iter_mut().enumerate() {
        ui.monospace((first + i).to_string());
        let field = ui.add(number(&mut channel.value, ""));
        let name = ui.label(&channel.name);
        field.labelled_by(name.id);
        ui.end_row();
    }
}

/// Draws all the pixels, and returns how much space they take up in
/// millimetres.
pub fn picture(ui: &mut Ui, cells: &[Cell], room: eframe::egui::Vec2, has_flow: bool) -> Vec2 {
    let (rect, _) = ui.allocate_exact_size(room, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, BACKGROUND);
    let quads: Vec<[Vec2; 4]> = cells.iter().map(corners).collect();
    let all = || quads.iter().flatten();
    let min = all().fold(Vec2::INFINITY, |m, c| m.min(*c));
    let max = all().fold(Vec2::NEG_INFINITY, |m, c| m.max(*c));
    let size = max - min;
    let scale = ((room.x - 24.0) / size.x.max(1e-6)).min((room.y - 24.0) / size.y.max(1e-6));
    let middle = (min + max) * 0.5;
    let place = |p: Vec2| {
        let d = (p - middle) * scale;
        rect.center() + vec2(d.x, -d.y)
    };
    let mut mesh = Mesh::default();
    for (i, quad_corners) in quads.iter().enumerate() {
        let color = pixel_color(i, quads.len());
        quad(&mut mesh, quad_corners.map(place), [WHITE; 4], color);
    }
    painter.add(Shape::mesh(mesh));
    for quad_corners in &quads {
        // Unless the pixels are so small that this is all there would be.
        if (quad_corners[1] - quad_corners[0]).length() * scale > 4.0 {
            let stroke = Stroke::new(1.0, BACKGROUND);
            outline(&painter, quad_corners.map(place), stroke);
        }
    }
    if has_flow {
        let path = quads.iter().map(|q| place((q[0] + q[2]) * 0.5)).collect();
        draw_flow(&painter, path);
    }
    size * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tick_follows_until_there_are_more() {
        let file = include_bytes!("../../tests/ring.gdtf");
        let mut fixture = craptrix_gdtf::read(file).unwrap();
        fixture.modes = vec![fixture.modes[0].clone(); 4];
        fixture.modes[3].pixels = Err("no".into());
        let mut import = Import::new(fixture);
        import.show(0);
        assert_eq!(import.wanted, [true, false, false, false]);
        import.show(1);
        assert_eq!(import.wanted, [false, true, false, false]);
        import.show(3);
        assert_eq!(import.wanted, [false, true, false, false]);
        import.wanted[2] = true;
        import.show(1);
        import.show(0);
        assert_eq!(import.wanted, [false, true, true, false]);
    }
}
