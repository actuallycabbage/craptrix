//! Fonts, sizes and room, which are the same everywhere.

use std::sync::Arc;

use eframe::egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin,
    RichText, TextStyle, Ui, vec2,
};

/// What panels keep free around what is in them.
pub const EDGE: i8 = 12;
/// For names of fields and notes.
pub const SMALL: f32 = 11.5;
const BODY: f32 = 13.0;
const HEADING: f32 = 16.0;

const MEDIUM: &str = "medium";
const BOLD: &str = "bold";

/// Text that can be read in a dark room and on a bright screen alike. The usual
/// greys are too close to the background, above all where they are small.
pub fn apply(ctx: &Context) {
    ctx.set_fonts(fonts());
    ctx.all_styles_mut(|style| {
        let bold = FontFamily::Name(BOLD.into());
        style.text_styles = [
            (TextStyle::Small, FontId::proportional(SMALL)),
            (TextStyle::Body, FontId::proportional(BODY)),
            (TextStyle::Button, FontId::proportional(BODY)),
            (TextStyle::Monospace, FontId::monospace(BODY)),
            (TextStyle::Heading, FontId::new(HEADING, bold)),
        ]
        .into();
        let spacing = &mut style.spacing;
        spacing.item_spacing = vec2(8.0, 6.0);
        spacing.button_padding = vec2(9.0, 3.0);
        spacing.interact_size.y = 24.0;
        spacing.menu_margin = Margin::same(6);
        spacing.window_margin = Margin::same(16);
        spacing.icon_width = 15.0;
        spacing.icon_spacing = 6.0;

        let visuals = &mut style.visuals;
        visuals.weak_text_color = Some(Color32::from_gray(155));
        let widgets = &mut visuals.widgets;
        widgets.noninteractive.fg_stroke.color = Color32::from_gray(195);
        widgets.noninteractive.bg_stroke.color = Color32::from_gray(48);
        widgets.inactive.fg_stroke.color = Color32::from_gray(225);
        for state in [
            &mut widgets.noninteractive,
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            state.corner_radius = CornerRadius::same(5);
        }
    });
}

/// IBM Plex Sans in three weights, with the usual fonts for whatever it doesn't
/// have.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let others = fonts.families[&FontFamily::Proportional].clone();
    for (family, name, data) in [
        (
            FontFamily::Proportional,
            "IBM Plex Sans",
            &include_bytes!("../../fonts/IBMPlexSans-Regular.ttf")[..],
        ),
        (
            FontFamily::Name(MEDIUM.into()),
            "IBM Plex Sans Medium",
            include_bytes!("../../fonts/IBMPlexSans-Medium.ttf"),
        ),
        (
            FontFamily::Name(BOLD.into()),
            "IBM Plex Sans SemiBold",
            include_bytes!("../../fonts/IBMPlexSans-SemiBold.ttf"),
        ),
    ] {
        let data = Arc::new(FontData::from_static(data));
        fonts.font_data.insert(name.to_owned(), data);
        let all = std::iter::once(name.to_owned()).chain(others.iter().cloned());
        fonts.families.insert(family, all.collect());
    }
    fonts
}

/// For what a part of a panel or a column is called.
pub fn bold(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .family(FontFamily::Name(BOLD.into()))
        .strong()
}

/// For what matters most in a row of things to click.
pub fn medium(text: &str) -> RichText {
    RichText::new(text).family(FontFamily::Name(MEDIUM.into()))
}

/// A line between parts of a panel.
pub fn divide(ui: &mut Ui) {
    ui.add_space(8.0);
    ui.separator();
    ui.add_space(4.0);
}

pub fn dialog(ctx: &Context) -> Frame {
    Frame::popup(&ctx.global_style()).inner_margin(Margin::same(16))
}

/// For panels with fields and tables, and not lists or canvases.
pub fn panel(ui: &Ui) -> Frame {
    Frame::NONE
        .fill(ui.visuals().panel_fill)
        .inner_margin(Margin::symmetric(EDGE, 10))
}

/// For rows of buttons across the window.
pub fn strip(ui: &Ui) -> Frame {
    panel(ui).inner_margin(Margin::symmetric(EDGE, 8))
}
