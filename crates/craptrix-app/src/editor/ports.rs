//! Which universes a node gets, on which port, and as which number.

use std::collections::{BTreeSet, HashMap};

use craptrix_core::project::{Node, Port, Protocol, UNIVERSES};
use eframe::egui::{
    Button, Context, CursorIcon, Grid, Id, Key, Modifiers, Rect, Response, RichText, ScrollArea,
    Sense, Stroke, Ui,
};

use super::{
    DUPLICATE, Editor, SELECT_ALL, WARNING,
    canvas::ACCENT,
    edit,
    fields::{add_labelled, at_right, danger, label, number},
    items::{delete_item, item},
    nodes::{contents, patched, ranges},
    style::bold,
};

/// Stops a slip of the mouse from making thousands.
const MAX_PORTS: usize = 1024;
/// Below this, what goes for the selected ports gets a line of its own.
const NARROW: f32 = 600.0;

#[derive(Default)]
pub struct PortsView {
    /// The node that the rest is about.
    node: usize,
    pub selected: BTreeSet<usize>,
    /// Where Shift selects from.
    anchor: usize,
    dragging: bool,
    /// Where each port was last drawn.
    pub rows: Vec<Rect>,
    /// What nodes had before they were set to get every universe.
    kept: HashMap<String, Vec<Port>>,
}

impl PortsView {
    fn click(&mut self, p: usize, modifiers: Modifiers) {
        if modifiers.shift {
            self.selected = (self.anchor.min(p)..=self.anchor.max(p)).collect();
            return;
        }
        if !modifiers.command {
            self.selected = [p].into();
        } else if !self.selected.remove(&p) {
            self.selected.insert(p);
        }
        self.anchor = p;
    }
}

/// The port to put after `last`: one up from it, past any that are there.
fn next(ports: &[Port], last: Option<Port>, first: u16, protocol: Protocol) -> Port {
    let Some(last) = last else {
        return Port {
            universe: first,
            sent_as: None,
        };
    };
    let free = |from: u16, max: u16, is_taken: &dyn Fn(u16) -> bool| {
        let mut up = from.saturating_add(1)..=max;
        up.find(|n| !is_taken(*n)).unwrap_or(from)
    };
    Port {
        universe: free(last.universe, *UNIVERSES.end(), &|n| {
            ports.iter().any(|p| p.universe == n)
        }),
        sent_as: last.sent_as.map(|from| {
            free(from, *protocol.universes().end(), &|n| {
                ports.iter().any(|p| p.sent_as == Some(n))
            })
        }),
    }
}

fn resized(ports: &[Port], count: usize, first: u16, protocol: Protocol) -> Vec<Port> {
    let mut ports = ports.to_vec();
    ports.truncate(count);
    while ports.len() < count {
        ports.push(next(&ports, ports.last().copied(), first, protocol));
    }
    ports
}

/// Counts up from the first of `which`, in both columns.
fn counted_up(ports: &[Port], which: &BTreeSet<usize>, protocol: Protocol) -> Vec<Port> {
    let mut new = ports.to_vec();
    let Some(first) = which.first().map(|p| ports[*p]) else {
        return new;
    };
    for (by, p) in (0u16..).zip(which) {
        let up = |n: u16, max: u16| n.saturating_add(by).min(max);
        new[*p] = Port {
            universe: up(first.universe, *UNIVERSES.end()),
            sent_as: first.sent_as.map(|n| up(n, *protocol.universes().end())),
        };
    }
    new
}

/// Moves some to before what is at `to` now. Says where they ended up.
fn moved(ports: &[Port], which: &BTreeSet<usize>, to: usize) -> (Vec<Port>, BTreeSet<usize>) {
    let stay = |(p, port): (usize, &Port)| (!which.contains(&p)).then_some(*port);
    let mut new: Vec<Port> = ports.iter().enumerate().filter_map(stay).collect();
    let at = to - which.range(..to).count();
    new.splice(at..at, which.iter().map(|p| ports[*p]));
    (new, (at..at + which.len()).collect())
}

fn without(ports: &[Port], which: &BTreeSet<usize>) -> Vec<Port> {
    let ports = ports.iter().enumerate();
    let left = ports.filter(|(p, _)| !which.contains(p));
    left.map(|(_, port)| *port).collect()
}

/// Copies of some, right after the last of them.
fn duplicated(ports: &[Port], which: &BTreeSet<usize>) -> (Vec<Port>, BTreeSet<usize>) {
    let mut new = ports.to_vec();
    let at = which.last().map_or(ports.len(), |p| p + 1);
    new.splice(at..at, which.iter().map(|p| ports[*p]));
    (new, (at..at + which.len()).collect())
}

/// What to do once everything is drawn.
enum Action {
    Set(Option<Id>, Vec<Port>),
    /// And select these.
    Select(Vec<Port>, BTreeSet<usize>),
    Every,
}

impl Editor {
    fn apply_ports(&mut self, node: &Node, n: usize, action: Action) {
        let (id, ports) = match action {
            Action::Set(id, ports) => (id, Some(ports)),
            Action::Select(ports, selected) => {
                self.ports.anchor = selected.first().copied().unwrap_or(0);
                self.ports.selected = selected;
                (None, Some(ports))
            }
            Action::Every => {
                if let Some(ports) = node.ports.clone() {
                    self.ports.kept.insert(node.name.clone(), ports);
                }
                (None, None)
            }
        };
        if ports.as_ref().is_some_and(|p| p.len() > MAX_PORTS) {
            self.message = Some(format!("A node can have up to {MAX_PORTS} ports."));
            return;
        }
        self.document
            .edit(id, |d| edit::set_ports(d, n, ports.as_deref()));
    }

    /// Forgets about ports that are gone, or are another node's.
    fn check_ports(&mut self, count: usize) {
        if self.ports.node != self.node {
            self.ports.node = self.node;
            self.ports.selected.clear();
            self.ports.dragging = false;
        }
        self.ports.selected.retain(|p| *p < count);
        self.ports.anchor = self.ports.anchor.min(count.saturating_sub(1));
    }

    pub(super) fn port_shortcuts(&mut self, ctx: &Context) {
        let project = self.document.project.clone();
        let n = self.node;
        let Some((node, ports)) = project
            .nodes
            .get(n)
            .and_then(|node| Some((node, node.ports.as_ref()?)))
        else {
            return;
        };
        self.check_ports(ports.len());
        if ctx.input_mut(|i| i.consume_shortcut(&SELECT_ALL)) {
            self.ports.selected = (0..ports.len()).collect();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.ports.selected.clear();
            self.ports.dragging = false;
        }
        let selected = self.ports.selected.clone();
        if selected.is_empty() {
            return;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&DUPLICATE)) {
            let (ports, selected) = duplicated(ports, &selected);
            self.apply_ports(node, n, Action::Select(ports, selected));
        } else if ctx.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Delete)
                || i.consume_key(Modifiers::NONE, Key::Backspace)
        }) {
            let left = without(ports, &selected);
            self.apply_ports(node, n, Action::Select(left, BTreeSet::new()));
        }
    }

    pub(super) fn ports(&mut self, ui: &mut Ui, node: &Node, n: usize) {
        self.check_ports(node.ports.as_ref().map_or(0, Vec::len));
        let used = patched(&self.document.build);
        let first = used.first().copied().unwrap_or(*UNIVERSES.start());
        let protocol = node.protocol;
        let mut action = None;
        let is_narrow = ui.available_width() < NARROW;
        ui.horizontal(|ui| {
            let mut every = node.ports.is_none();
            if ui
                .checkbox(&mut every, "Every universe")
                .on_hover_text("Off to choose ports")
                .changed()
            {
                action = Some(if every {
                    Action::Every
                } else {
                    // As it was before, or else what it got until now.
                    let kept = self.ports.kept.remove(&node.name);
                    let kept = kept.filter(|ports| !ports.is_empty());
                    let auto = |universe: &u16| Port {
                        universe: *universe,
                        sent_as: None,
                    };
                    let ports = kept.unwrap_or_else(|| used.iter().map(auto).collect());
                    let count = ports.len().max(1);
                    Action::Set(None, resized(&ports, count, first, protocol))
                });
            }
            ui.separator();
            self.offset_field(ui, node, n);
            let Some(ports) = &node.ports else {
                return;
            };
            label(ui, "Ports");
            let mut count = ports.len();
            let field = number(&mut count, "").range(0..=MAX_PORTS).speed(0.05);
            let r = add_labelled(ui, field);
            if r.changed() {
                let ports = resized(ports, count, first, protocol);
                action = Some(Action::Set(Some(r.id), ports));
            }
            if !ports.is_empty() && !is_narrow {
                ui.separator();
                self.port_tools(ui, ports, protocol, &mut |new| action = Some(new));
            }
        });
        if let Some(ports) = node.ports.as_ref().filter(|p| is_narrow && !p.is_empty()) {
            ui.horizontal(|ui| {
                self.port_tools(ui, ports, protocol, &mut |new| action = Some(new));
            });
        }
        ui.add_space(2.0);
        ScrollArea::both()
            .id_salt("ports")
            .auto_shrink(false)
            .show(ui, |ui| match &node.ports {
                None => self.every_universe(ui, node, &used),
                Some(ports) => {
                    let mut act = |new| action = Some(new);
                    if ports.is_empty() {
                        ui.weak("No ports");
                    } else {
                        self.port_rows(ui, node, ports, first, &mut act);
                    }
                    ui.add_space(4.0);
                    add_ports(ui, ports, &used, first, protocol, &mut act);
                }
            });
        if let Some(action) = action {
            self.apply_ports(node, n, action);
        }
    }

    /// What goes out for a node without ports of its own.
    fn every_universe(&self, ui: &mut Ui, node: &Node, used: &[u16]) {
        if used.is_empty() {
            ui.weak("No fixtures are patched yet");
            return;
        }
        let build = &self.document.build;
        table("every universe").num_columns(3).show(ui, |ui| {
            for heading in ["Universe", node.protocol.name(), "Fixtures"] {
                ui.label(bold(heading));
            }
            ui.end_row();
            for universe in used {
                ui.label(universe.to_string());
                match node.usual_number(*universe) {
                    Some(number) => ui.label(number.to_string()),
                    None => ui
                        .colored_label(WARNING, "none")
                        .on_hover_text("Out of range with this offset"),
                };
                ui.label(contents(build, *universe));
                ui.end_row();
            }
        });
    }

    fn offset_field(&mut self, ui: &mut Ui, node: &Node, n: usize) {
        label(ui, "Offset").on_hover_text(match node.protocol {
            Protocol::ArtNet => "At 0, universe 1 is Art-Net 0",
            Protocol::Sacn => "At 0, universe 1 is sACN 1",
        });
        let mut offset = node.offset;
        let most = i32::from(*UNIVERSES.end());
        let field = number(&mut offset, "")
            .range(-most..=most)
            .clamp_existing_to_range(false)
            .speed(0.1);
        let r = add_labelled(ui, field);
        if r.changed() {
            self.document.edit(Some(r.id), |d| {
                let path = edit::node(n);
                edit::unset(d, &path, "artnet_start");
                let value = i64::from(offset);
                edit::set_unless_default(d, &path, "offset", value, offset == 0);
            });
        }
    }

    /// What can be done with several ports at once.
    fn port_tools(
        &self,
        ui: &mut Ui,
        ports: &[Port],
        protocol: Protocol,
        act: &mut impl FnMut(Action),
    ) {
        let selected = &self.ports.selected;
        if selected.is_empty() {
            ui.weak("None selected");
            return;
        }
        ui.weak(format!("{} selected", selected.len()));
        port_actions(ui, ports, selected, protocol, false, act);
    }

    fn port_rows(
        &mut self,
        ui: &mut Ui,
        node: &Node,
        ports: &[Port],
        first: u16,
        act: &mut impl FnMut(Action),
    ) {
        let build = self.document.build.clone();
        let protocol = node.protocol;
        let mut rows = Vec::new();
        let sent_as = |port: &Port| port.sent_as.or(node.usual_number(port.universe));
        let grid = table("ports").num_columns(5).show(ui, |ui| {
            for heading in ["Port", "Universe", protocol.name(), "", "Fixtures"] {
                ui.label(bold(heading));
            }
            ui.end_row();
            for (p, port) in ports.iter().enumerate() {
                let handle = self.port_handle(ui, p);
                rows.push(handle.rect);
                handle.context_menu(|ui| {
                    for (text, at) in [("Add above", p), ("Add below", p + 1)] {
                        if item(text).letter(text.as_bytes()[4] as char).show(ui) {
                            // Above the first there is nothing to follow on from.
                            let last = at.checked_sub(1).map_or(*port, |before| ports[before]);
                            let mut new = ports.to_vec();
                            new.insert(at, next(ports, Some(last), first, protocol));
                            act(Action::Select(new, [at].into()));
                        }
                    }
                    ui.separator();
                    port_actions(ui, ports, &self.ports.selected, protocol, true, act);
                });
                let change = |new: Port| {
                    let mut ports = ports.to_vec();
                    ports[p] = new;
                    ports
                };
                let mut universe = port.universe;
                let field = number(&mut universe, "")
                    .range(UNIVERSES)
                    .clamp_existing_to_range(false)
                    .speed(0.05);
                let r = ui.push_id((p, "universe"), |ui| ui.add(field)).inner;
                if r.changed() {
                    act(Action::Set(Some(r.id), change(Port { universe, ..*port })));
                }
                let usual = node.usual_number(port.universe);
                let mut number = port.sent_as.or(usual).unwrap_or(0);
                let is_auto = port.sent_as.is_none();
                let same = ports.iter().enumerate().filter(|(_, other)| {
                    other.universe != port.universe
                        && sent_as(other).is_some()
                        && sent_as(other) == sent_as(port)
                });
                let same: Vec<String> = same.map(|(p, _)| (p + 1).to_string()).collect();
                let field = super::fields::number(&mut number, "")
                    .range(protocol.universes())
                    .clamp_existing_to_range(false)
                    .speed(0.05);
                let r = ui.push_id((p, "sent as"), |ui| {
                    if !same.is_empty() {
                        ui.visuals_mut().override_text_color = Some(WARNING);
                    } else if is_auto {
                        let weak = ui.visuals().weak_text_color();
                        ui.visuals_mut().override_text_color = Some(weak);
                    }
                    ui.add(field)
                });
                let mut r = r.inner;
                if !same.is_empty() {
                    r = r.on_hover_text(format!(
                        "Shared with port {}. The highest level wins",
                        same.join(", ")
                    ));
                }
                let r = r.on_hover_text(match is_auto {
                    true => "Follows the universe",
                    false => "Fixed",
                });
                if r.changed() {
                    let sent_as = Some(number);
                    act(Action::Set(Some(r.id), change(Port { sent_as, ..*port })));
                }
                let auto = ui.push_id((p, "auto"), |ui| {
                    ui.add_visible(!is_auto, Button::new("Auto").small())
                });
                if auto.inner.on_hover_text("Follow the universe").clicked() {
                    let sent_as = None;
                    act(Action::Set(None, change(Port { sent_as, ..*port })));
                }
                ui.label(contents(&build, port.universe));
                ui.end_row();
            }
        });
        self.ports.rows = rows;
        self.drag_ports(ui, ports, grid.response.rect, act);
    }

    /// The number of a port, to pick it by.
    fn port_handle(&mut self, ui: &mut Ui, p: usize) -> Response {
        let is_selected = self.ports.selected.contains(&p);
        let handle = Button::selectable(is_selected, RichText::new((p + 1).to_string()))
            .sense(Sense::click_and_drag());
        let handle = ui
            .push_id((p, "port"), |ui| ui.add_sized([32.0, 18.0], handle))
            .inner;
        if handle.clicked() {
            self.ports.click(p, ui.input(|i| i.modifiers));
        }
        if (handle.secondary_clicked() || handle.drag_started()) && !is_selected {
            self.ports.click(p, Modifiers::NONE);
        }
        if handle.drag_started() {
            self.ports.dragging = true;
        }
        handle
    }

    /// Shows where the ports in the air would go, and puts them there.
    fn drag_ports(&mut self, ui: &Ui, ports: &[Port], area: Rect, act: &mut impl FnMut(Action)) {
        if !self.ports.dragging {
            return;
        }
        let Some(pointer) = ui.input(|i| i.pointer.latest_pos()) else {
            return;
        };
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        let rows = &self.ports.rows;
        let to = rows.iter().filter(|r| r.center().y < pointer.y).count();
        let y = match rows.get(to) {
            Some(row) => row.top() - 2.0,
            None => rows.last().map_or(area.bottom(), |row| row.bottom() + 2.0),
        };
        ui.painter()
            .hline(area.x_range(), y, Stroke::new(2.0, ACCENT));
        if ui.input(|i| i.pointer.any_down()) {
            return;
        }
        self.ports.dragging = false;
        let (new, selected) = moved(ports, &self.ports.selected, to);
        if new != ports {
            act(Action::Select(new, selected));
        }
    }
}

fn table(name: &str) -> Grid {
    Grid::new(name).striped(true).spacing([20.0, 6.0])
}

/// More of them, at the end.
fn add_ports(
    ui: &mut Ui,
    ports: &[Port],
    used: &[u16],
    first: u16,
    protocol: Protocol,
    act: &mut impl FnMut(Action),
) {
    ui.horizontal(|ui| {
        if ui.button("Add port").clicked() {
            let mut new = ports.to_vec();
            new.push(next(ports, ports.last().copied(), first, protocol));
            act(Action::Select(new, [ports.len()].into()));
        }
        let missing = used
            .iter()
            .filter(|u| ports.iter().all(|p| p.universe != **u));
        let missing: Vec<u16> = missing.copied().collect();
        if missing.is_empty() {
            return;
        }
        let add = ui.button("Add missing").on_hover_text(ranges(&missing));
        if add.clicked() {
            let mut new = ports.to_vec();
            new.extend(missing.into_iter().map(|universe| Port {
                universe,
                sent_as: None,
            }));
            let added = (ports.len()..new.len()).collect();
            act(Action::Select(new, added));
        }
    });
}

fn port_actions(
    ui: &mut Ui,
    ports: &[Port],
    selected: &BTreeSet<usize>,
    protocol: Protocol,
    in_menu: bool,
    act: &mut impl FnMut(Action),
) {
    let hint = "Number on from the first";
    let can_count = selected.len() > 1;
    let (count, copy, delete) = if in_menu {
        (
            item("Count up").hint(hint).enabled(can_count).show(ui),
            item("Duplicate").show(ui),
            delete_item().show(ui),
        )
    } else {
        // The node that they are on has a button for that too.
        let name = match selected.len() {
            1 => "Delete port",
            _ => "Delete ports",
        };
        let count = ui.add_enabled(can_count, Button::new("Count up"));
        (
            count.on_hover_text(hint).clicked(),
            ui.button("Duplicate").clicked(),
            at_right(ui, |ui| ui.add(danger(name)).clicked()),
        )
    };
    if count {
        act(Action::Set(None, counted_up(ports, selected, protocol)));
    } else if copy {
        let (ports, selected) = duplicated(ports, selected);
        act(Action::Select(ports, selected));
    } else if delete {
        act(Action::Select(without(ports, selected), BTreeSet::new()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ports(list: &[(u16, Option<u16>)]) -> Vec<Port> {
        let port = |(universe, sent_as): &(u16, Option<u16>)| Port {
            universe: *universe,
            sent_as: *sent_as,
        };
        list.iter().map(port).collect()
    }

    #[test]
    fn moves_ports_either_way() {
        let all = ports(&[(1, None), (2, None), (3, None), (4, None)]);
        let order = |which: &[usize], to| {
            let (new, selected) = moved(&all, &which.iter().copied().collect(), to);
            let universes: Vec<u16> = new.iter().map(|p| p.universe).collect();
            (universes, selected.into_iter().collect::<Vec<_>>())
        };
        assert_eq!(order(&[0], 4), (vec![2, 3, 4, 1], vec![3]));
        assert_eq!(order(&[3], 0), (vec![4, 1, 2, 3], vec![0]));
        assert_eq!(order(&[0, 2], 2), (vec![2, 1, 3, 4], vec![1, 2]));
        assert_eq!(order(&[1], 1), (vec![1, 2, 3, 4], vec![1]));
    }

    #[test]
    fn new_ports_skip_what_is_taken() {
        let artnet = Protocol::ArtNet;
        let all = ports(&[(1, Some(0)), (2, Some(1)), (4, Some(5))]);
        assert_eq!(
            next(&all, Some(all[0]), 1, artnet),
            ports(&[(3, Some(2))])[0]
        );
        assert_eq!(next(&[], None, 7, artnet), ports(&[(7, None)])[0]);
        let end = *UNIVERSES.end();
        let last = ports(&[(end, None)]);
        assert_eq!(next(&last, Some(last[0]), 1, artnet).universe, end);
        let up = counted_up(&all, &[0, 2].into(), artnet);
        assert_eq!(up, ports(&[(1, Some(0)), (2, Some(1)), (2, Some(1))]));
    }
}
