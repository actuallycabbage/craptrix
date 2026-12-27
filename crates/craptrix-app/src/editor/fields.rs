//! Labels and fields that panels are made of.

use craptrix_core::project::Component;
use eframe::egui::{
    Align, Button, Color32, ComboBox, Context, DragValue, Id, Layout, Rect, Response, RichText,
    Sense, Shape, Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Widget, WidgetInfo, accesskit::Role,
    emath::Numeric, pos2, vec2,
};

use super::{ERROR, items::item, math::evaluate};

/// How wide fields are where nothing says otherwise.
const USUAL: f32 = 150.0;

/// What a panel is about.
pub fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(16.0).strong());
}

/// A part of a panel.
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.separator();
    ui.strong(text);
}

/// What a dialog is there for, and what Enter does. There is only ever one.
pub fn primary(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let fill = ui.visuals().selection.bg_fill;
    let text = RichText::new(text).color(Color32::WHITE);
    ui.add_enabled(enabled, Button::new(text).fill(fill))
}

/// For whatever deletes things.
pub fn danger(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).color(ERROR))
}

/// A line with something at its right end.
pub fn at_right<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), add)
        .inner
}

/// Text that can be read in a dark room and on a bright screen alike. The usual
/// greys are too close to the background, above all where they are small.
pub fn set_colors(ctx: &Context) {
    ctx.all_styles_mut(|style| {
        let visuals = &mut style.visuals;
        visuals.weak_text_color = Some(Color32::from_gray(155));
        let widgets = &mut visuals.widgets;
        widgets.noninteractive.fg_stroke.color = Color32::from_gray(195);
        widgets.inactive.fg_stroke.color = Color32::from_gray(225);
    });
}

/// What can be done with the whole thing, at the end of its panel. Returns
/// which one it was. Deleting is far from the others, and may not be possible.
pub fn footer(
    ui: &mut Ui,
    actions: &[&'static str],
    delete: &[&'static str],
    in_use: Option<&str>,
) -> Option<&'static str> {
    ui.add_space(6.0);
    ui.separator();
    let mut picked = None;
    ui.horizontal(|ui| {
        for action in actions {
            if ui.button(*action).clicked() {
                picked = Some(*action);
            }
        }
        at_right(ui, |ui| {
            for action in delete {
                let button = ui.add_enabled(in_use.is_none(), danger(action));
                let button = button.on_disabled_hover_text(in_use.unwrap_or_default());
                if button.clicked() {
                    picked = Some(*action);
                }
            }
        });
    });
    picked
}

/// In the middle of a place with nothing in it: what is missing, and the way to
/// add it.
pub fn blank(ui: &mut Ui, rect: Rect, text: &str, add: impl FnOnce(&mut Ui)) {
    let area = Rect::from_center_size(rect.center(), vec2(280.0, 70.0));
    let id = ui.scope_id().with("blank");
    // As it was last time, to have it in the middle.
    let width = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(100.0);
    ui.painter().rect_filled(area, 6.0, ui.visuals().panel_fill);
    ui.scope_builder(UiBuilder::new().max_rect(area.shrink(12.0)), |ui| {
        ui.vertical_centered(|ui| ui.weak(text));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space((ui.available_width() - width) / 2.0);
            let buttons = ui.scope(add).response.rect.width();
            if (buttons - width).abs() > 0.5 {
                ui.data_mut(|d| d.insert_temp(id, buttons));
                ui.ctx().request_repaint();
            }
        });
    });
}

/// Names whichever fields come next.
pub fn label(ui: &mut Ui, text: &str) -> Response {
    let label = ui.label(text);
    set_label(ui, label.id);
    label
}

/// As [`label`], for fields that go below it and not beside it.
pub fn title(ui: &mut Ui, text: &str) -> Response {
    ui.add_space(4.0);
    let label = ui.label(RichText::new(text).size(11.0).weak());
    set_label(ui, label.id);
    label
}

/// As [`label`], for one that was shown before.
pub fn set_label(ui: &Ui, label: Id) {
    ui.data_mut(|d| d.insert_temp(Id::unique("last label"), label));
}

/// Tells screen readers that the last label belongs to this field.
pub fn labelled(ui: &Ui, response: Response) -> Response {
    match ui.data(|d| d.get_temp(Id::unique("last label"))) {
        Some(label) => response.labelled_by(label),
        None => response,
    }
}

pub fn add_labelled(ui: &mut Ui, widget: impl Widget) -> Response {
    let response = ui.add(widget);
    labelled(ui, response)
}

/// Fields below each other, all as wide as the panel. Name them with [`title`].
pub fn stack<R>(ui: &mut Ui, salt: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let stacked = ui.push_id(salt, |ui| {
        let width = ui.available_width();
        let spacing = ui.spacing_mut();
        spacing.item_spacing.y = 3.0;
        spacing.combo_width = width;
        spacing.interact_size.x = width;
        add(ui)
    });
    stacked.inner
}

/// A number to drag or type, which can be a sum. It only takes effect once it
/// is all there, so typing "12" doesn't jump to 1 on the way.
pub fn number<'a, N: Numeric>(value: &'a mut N, suffix: &'static str) -> DragValue<'a> {
    DragValue::new(value)
        .suffix(suffix)
        .update_while_editing(false)
        .custom_parser(move |text| {
            let text = text.trim();
            let value = evaluate(text.strip_suffix(suffix.trim()).unwrap_or(text))?;
            Some(if N::INTEGRAL { value.round() } else { value })
        })
}

/// A length, angle and so on. Returns the response if it changed.
pub fn drag(ui: &mut Ui, value: &mut f32, speed: f32, suffix: &'static str) -> Option<Response> {
    let response = add_labelled(ui, number(value, suffix).speed(speed).max_decimals(3));
    response.changed().then_some(response)
}

pub fn count(
    ui: &mut Ui,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
) -> Option<Response> {
    let field = number(value, "")
        .speed(0.1)
        .range(range)
        // Looking at a value from the file mustn't change it.
        .clamp_existing_to_range(false);
    let response = add_labelled(ui, field);
    response.changed().then_some(response)
}

/// Numbers that belong together, next to each other, with `lock` as the last
/// thing in the row. Returns which one changed.
pub fn row(
    ui: &mut Ui,
    values: &mut [f32],
    names: &[&'static str],
    speed: f32,
    suffix: &'static str,
    lock: Option<&mut bool>,
) -> Option<(Response, usize)> {
    let gap = 4.0;
    let room = match lock {
        Some(_) => LOCK + gap,
        None => 0.0,
    };
    let fields = values.len() as f32;
    let width = (ui.available_width() - room - gap * (fields - 1.0)) / fields;
    let mut changed = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.scope(|ui| {
            ui.spacing_mut().interact_size.x = width.floor();
            for (i, (value, name)) in values.iter_mut().zip(names).enumerate() {
                let prefix = RichText::new(format!("{name}  ")).weak();
                let field = number(value, suffix).speed(speed).max_decimals(3);
                let response = add_labelled(ui, field.prefix(prefix));
                if response.changed() {
                    changed = Some((response, i));
                }
            }
        });
        if let Some(locked) = lock {
            lock_button(ui, locked);
        }
    });
    changed
}

pub const ACROSS: [&str; 2] = ["X", "Y"];
pub const SIDES: [&str; 2] = ["W", "H"];

/// How wide the lock is.
const LOCK: f32 = 26.0;

fn lock_button(ui: &mut Ui, locked: &mut bool) {
    let size = vec2(LOCK, ui.spacing().interact_size.y);
    let button = ui.add_sized(size, Button::selectable(*locked, ""));
    if button.clicked() {
        *locked = !*locked;
    }
    // The font has no locks.
    let color = ui
        .style()
        .interact_selectable(&button, *locked)
        .text_color();
    let middle = button.rect.center();
    let body = Rect::from_center_size(middle + vec2(0.0, 2.5), vec2(9.0, 7.0));
    let painter = ui.painter();
    painter.rect_filled(body, 1.5, color);
    // An open one is lifted out, and stands to the side.
    let lift = if *locked { 0.0 } else { 2.5 };
    let (left, right) = (middle.x - 2.8, middle.x + 2.8);
    let (foot, top) = (body.top() + 0.5, middle.y - 3.0 - lift);
    let arc = (0..=8).map(|n| {
        let turn = std::f32::consts::PI * (1.0 - n as f32 / 8.0);
        pos2(middle.x + 2.8 * turn.cos(), top - 2.8 * turn.sin())
    });
    let mut bow = vec![pos2(left, foot)];
    bow.extend(arc);
    bow.push(pos2(right, if *locked { foot } else { top + 1.5 }));
    painter.add(Shape::line(bow, Stroke::new(1.5, color)));
    button.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, *locked, "Keep proportions"));
    button.on_hover_text("Keep proportions");
}

/// A size with one side changed, and the other along with it if locked.
pub fn resized(size: [f32; 2], side: usize, to: f32, least: f32, locked: bool) -> [f32; 2] {
    let mut new = size;
    new[side] = to.max(least);
    if locked && size[side] > 0.0 {
        new[1 - side] = (size[1 - side] * new[side] / size[side]).max(least);
    }
    new
}

/// Text that only takes effect once the field is left, or Enter is pressed.
pub fn text(ui: &mut Ui, salt: &str, current: &str) -> Option<String> {
    let width = usual_width(ui);
    field(ui, salt, current, width, "").filter(|text| !text.is_empty())
}

/// As [`text`], but it can be left empty, which shows `hint`.
pub fn field(ui: &mut Ui, salt: &str, current: &str, width: f32, hint: &str) -> Option<String> {
    let id = ui.make_persistent_id((salt, current));
    let mut value = ui
        .data(|d| d.get_temp::<String>(id))
        .unwrap_or_else(|| current.to_owned());
    let response = add_labelled(
        ui,
        TextEdit::singleline(&mut value)
            .id(id.with("field"))
            .hint_text(hint)
            .desired_width(width),
    );
    if response.lost_focus() {
        ui.data_mut(|d| d.remove_temp::<String>(id));
        let value = value.trim();
        return (value != current).then(|| value.to_owned());
    }
    if response.changed() {
        ui.data_mut(|d| d.insert_temp(id, value));
    }
    None
}

/// Returns a newly picked option.
pub fn choose(ui: &mut Ui, salt: &str, current: &str, options: &[String]) -> Option<String> {
    let mut picked = None;
    let width = usual_width(ui);
    let combo = ComboBox::from_id_salt(salt)
        .selected_text(current)
        .width(width)
        .show_ui(ui, |ui| {
            for option in options {
                if item(option).on(option == current).show(ui) && option != current {
                    picked = Some(option.clone());
                }
            }
        });
    labelled(ui, combo.response);
    picked
}

/// All there is in a [`stack`], and not too much elsewhere.
fn usual_width(ui: &Ui) -> f32 {
    ui.available_width()
        .min(ui.spacing().combo_width.max(USUAL))
}

/// What a kind of light looks like, more or less.
pub fn light(component: Component) -> Color32 {
    match component {
        Component::Red => Color32::from_rgb(240, 50, 50),
        Component::Green => Color32::from_rgb(50, 205, 70),
        Component::Blue => Color32::from_rgb(60, 100, 255),
        Component::White => Color32::from_rgb(245, 248, 255),
        Component::WarmWhite => Color32::from_rgb(255, 214, 160),
        Component::Amber => Color32::from_rgb(255, 160, 20),
        Component::Lime => Color32::from_rgb(180, 245, 60),
        Component::Cyan => Color32::from_rgb(40, 215, 235),
        Component::Uv => Color32::from_rgb(135, 60, 230),
        Component::Intensity => Color32::from_gray(170),
        Component::Off => Color32::from_gray(45),
    }
}

/// A small square of a colour.
pub fn swatch(ui: &mut Ui, color: Color32) {
    let size = vec2(11.0, ui.spacing().interact_size.y);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let square = Rect::from_center_size(rect.center(), vec2(11.0, 11.0));
    let edge = Stroke::new(1.0, Color32::from_white_alpha(50));
    ui.painter()
        .rect(square, 2.0, color, edge, StrokeKind::Inside);
}

/// The colours of a pixel, in the order of its channels.
pub fn swatches(ui: &mut Ui, components: &[Component]) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for component in components {
            swatch(ui, light(*component));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::resized;

    #[test]
    fn a_lock_keeps_the_shape() {
        assert_eq!(resized([2.0, 1.0], 0, 3.0, 0.1, false), [3.0, 1.0]);
        assert_eq!(resized([2.0, 1.0], 0, 3.0, 0.1, true), [3.0, 1.5]);
        assert_eq!(resized([2.0, 1.0], 1, 3.0, 0.1, true), [6.0, 3.0]);
        assert_eq!(resized([2.0, 1.0], 0, -3.0, 0.1, true), [0.1, 0.1]);
    }
}
