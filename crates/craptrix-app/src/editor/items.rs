//! What little menus and lists of options are made of. Each item underlines a
//! letter that picks it while the menu is open.

use eframe::egui::{
    Atom, Atoms, Button, Color32, FontSelection, Id, IdSalt, Key, Modifiers, Rect, Stroke,
    StrokeKind, TextFormat, TextStyle, Ui, pos2, text::LayoutJob, vec2,
};

use super::ERROR;

const SQUARE: f32 = 11.0;
const APART: f32 = 13.0;

pub struct Item<'a> {
    text: &'a str,
    letter: Option<char>,
    colors: Vec<Color32>,
    color: Option<Color32>,
    is_on: bool,
    is_enabled: bool,
    shortcut: String,
    hint: &'a str,
}

/// Something to pick from a menu, by its first letter if that is still free.
pub fn item(text: &str) -> Item<'_> {
    Item {
        text,
        letter: None,
        colors: Vec::new(),
        color: None,
        is_on: false,
        is_enabled: true,
        shortcut: String::new(),
        hint: "",
    }
}

/// The one that deletes things, which has the same letter everywhere.
pub fn delete_item() -> Item<'static> {
    item("Delete").letter('e').color(ERROR)
}

impl<'a> Item<'a> {
    /// For those that would take a letter that another one needs.
    pub fn letter(mut self, letter: char) -> Self {
        self.letter = Some(letter);
        self
    }

    /// Shown as squares in front of the text.
    pub fn colors(mut self, colors: Vec<Color32>) -> Self {
        self.colors = colors;
        self
    }

    pub fn color(mut self, color: Color32) -> Self {
        self.color = Some(color);
        self
    }

    pub fn on(mut self, is_on: bool) -> Self {
        self.is_on = is_on;
        self
    }

    pub fn enabled(mut self, is_enabled: bool) -> Self {
        self.is_enabled = is_enabled;
        self
    }

    /// The keys that do the same without the menu.
    pub fn shortcut(mut self, keys: String) -> Self {
        self.shortcut = keys;
        self
    }

    pub fn hint(mut self, hint: &'a str) -> Self {
        self.hint = hint;
        self
    }

    /// Whether it was picked, which also closes the menu.
    pub fn show(self, ui: &mut Ui) -> bool {
        ui.spacing_mut().item_spacing.y = 1.0;
        let mark = claim(ui, self.text, self.letter);
        let color = self.color.unwrap_or(Color32::PLACEHOLDER);
        let font = FontSelection::from(TextStyle::Button).resolve(ui.style());
        let plain = TextFormat::simple(font, color);
        let mut job = LayoutJob::default();
        match mark {
            Some((_, Some(at))) => {
                let marked = TextFormat {
                    underline: Stroke::new(1.0, color),
                    ..plain.clone()
                };
                for (part, format) in [
                    (&self.text[..at], &plain),
                    (&self.text[at..=at], &marked),
                    (&self.text[at + 1..], &plain),
                ] {
                    if !part.is_empty() {
                        job.append(part, 0.0, format.clone());
                    }
                }
            }
            _ => job.append(self.text, 0.0, plain),
        }
        let squares = IdSalt::new("squares");
        let mut atoms = Atoms::default();
        if !self.colors.is_empty() {
            let width = self.colors.len() as f32 * APART;
            atoms.push_right(Atom::custom(squares, vec2(width, SQUARE)));
        }
        atoms.push_right(job);
        let mut button = Button::selectable(self.is_on, atoms);
        if !self.shortcut.is_empty() {
            button = button.shortcut_text(self.shortcut);
        } else if let Some((letter, None)) = mark {
            button = button.shortcut_text(letter.to_string());
        }
        let shown = ui.add_enabled_ui(self.is_enabled, |ui| {
            let shown = button.atom_ui(ui);
            if let Some(area) = shown.rect(squares) {
                let edge = Stroke::new(1.0, Color32::from_white_alpha(50));
                for (i, color) in self.colors.iter().enumerate() {
                    let left = area.left() + i as f32 * APART;
                    let at = pos2(left, area.center().y - SQUARE / 2.0);
                    let square = Rect::from_min_size(at, vec2(SQUARE, SQUARE));
                    ui.painter()
                        .rect(square, 2.0, *color, edge, StrokeKind::Inside);
                }
            }
            shown.response
        });
        let mut response = shown.inner;
        if !self.hint.is_empty() {
            response = response
                .on_hover_text(self.hint)
                .on_disabled_hover_text(self.hint);
        }
        let key = mark.and_then(|(letter, _)| Key::from_name(&letter.to_uppercase().to_string()));
        let pressed = self.is_enabled
            && !ui.ctx().text_edit_focused()
            && key.is_some_and(|key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key)));
        if pressed {
            // Or it would be typed into whatever this opens.
            ui.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, eframe::egui::Event::Text(_)));
            });
        }
        let picked = pressed || response.clicked();
        if picked {
            ui.close();
        }
        picked
    }
}

/// Takes a letter that nothing else in this menu has, and says where it is in
/// the text. It is a digit from outside of the text if there is none.
fn claim(ui: &Ui, text: &str, wanted: Option<char>) -> Option<(char, Option<usize>)> {
    let id = Id::unique(("menu letters", ui.layer_id()));
    let pass = ui.ctx().cumulative_pass_nr();
    let (before, taken) = ui
        .data(|d| d.get_temp::<(u64, String)>(id))
        .unwrap_or_default();
    let mut taken = if before == pass { taken } else { String::new() };
    let mark = pick(text, wanted, &taken);
    if let Some((letter, _)) = mark {
        taken.push(letter);
    }
    ui.data_mut(|d| d.insert_temp(id, (pass, taken)));
    mark
}

fn pick(text: &str, wanted: Option<char>, taken: &str) -> Option<(char, Option<usize>)> {
    let usable = |(at, c): (usize, char)| {
        let c = c.to_ascii_lowercase();
        (c.is_ascii_alphanumeric() && !taken.contains(c)).then_some((c, Some(at)))
    };
    let is_start = |at: usize| {
        let before = text[..at].chars().next_back();
        before.is_none_or(|c| !c.is_alphanumeric())
    };
    let mut all = text.char_indices().filter_map(usable);
    if let Some(wanted) = wanted
        && let Some(found) = all.find(|(c, _)| *c == wanted)
    {
        return Some(found);
    }
    let starts = text.char_indices().filter(|(at, _)| is_start(*at));
    let mut digits = ('1'..='9').filter(|c| !taken.contains(*c));
    starts
        .filter_map(usable)
        .next()
        .or_else(|| text.char_indices().find_map(usable))
        .or_else(|| digits.next().map(|c| (c, None)))
}

#[cfg(test)]
mod tests {
    use super::pick;

    #[test]
    fn every_item_gets_its_own_letter() {
        assert_eq!(pick("Red", None, ""), Some(('r', Some(0))));
        // Starts of words come first, then anything else.
        assert_eq!(pick("Every other", None, "e"), Some(('o', Some(6))));
        assert_eq!(pick("Panel", None, "p"), Some(('a', Some(1))));
        assert_eq!(pick("Warm white", Some('h'), "w"), Some(('h', Some(6))));
        assert_eq!(pick("Warm white", Some('h'), "wh"), Some(('a', Some(1))));
        assert_eq!(pick("GRB", None, "rgb1"), Some(('2', None)));
        assert_eq!(pick("Größe", None, "gr"), Some(('e', Some(6))));
        assert_eq!(pick("", None, "123456789"), None);
    }
}
