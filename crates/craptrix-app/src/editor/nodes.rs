//! Where the universes go. The rest of the rig doesn't depend on it.

use std::net::IpAddr;

use craptrix_core::{
    patch::Build,
    project::{Node, Port, Project, Protocol},
};
use craptrix_output::{discovery::Device, network::Network};
use eframe::egui::{Grid, RichText, ScrollArea, Ui};
use toml_edit::{Table, Value};

use super::{
    Editor, Selection, WARNING, Workspace, edit,
    fields::{
        add_labelled, blank, choose, field, footer, heading, number, section, stack, text, title,
    },
    items::item,
    place::unused_name,
    rig::{self, Line},
};

/// What a protocol is called in the file.
fn key(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::ArtNet => "artnet",
        Protocol::Sacn => "sacn",
    }
}

/// The universes with something on them, even if there are errors.
pub fn patched(build: &Build) -> Vec<u16> {
    let segments = build.segments.iter();
    let mut universes: Vec<u16> = segments
        .flat_map(|s| s.first.universe..=s.last.universe)
        .collect();
    universes.sort_unstable();
    universes.dedup();
    universes
}

/// The fixtures on a universe, in short.
pub fn contents(build: &Build, universe: u16) -> String {
    let mut on_it: Vec<_> = build
        .segments
        .iter()
        .filter(|s| s.first.universe <= universe && universe <= s.last.universe)
        .collect();
    on_it.sort_by_key(|s| s.first);
    match &on_it[..] {
        [] => "nothing".into(),
        [only] => only.fixture.clone(),
        [first, .., last] => format!("{} to {}", first.fixture, last.fixture),
    }
}

/// A node that gets a universe.
#[derive(Debug, PartialEq)]
pub struct Receiver {
    pub node: usize,
    /// Which port gets it, counting from 1. `None` if the node gets every
    /// universe and has no ports of its own.
    pub port: Option<usize>,
    /// The number it goes out as, if the protocol goes up that far.
    pub sent_as: Option<u16>,
}

/// Everyone who gets a universe. Nodes that get all of them only do so while
/// there `is_used`: something on it.
pub fn receivers(project: &Project, universe: u16, is_used: bool) -> Vec<Receiver> {
    let mut found = Vec::new();
    for (n, node) in project.nodes.iter().enumerate() {
        let usual = node.usual_number(universe);
        match &node.ports {
            None if is_used => found.push(Receiver {
                node: n,
                port: None,
                sent_as: usual,
            }),
            None => {}
            Some(ports) => {
                let ports = ports.iter().enumerate();
                let ports = ports.filter(|(_, port)| port.universe == universe);
                found.extend(ports.map(|(p, port)| Receiver {
                    node: n,
                    port: Some(p + 1),
                    sent_as: port.sent_as.or(usual),
                }));
            }
        }
    }
    found
}

/// What to call a device.
fn device_name(device: &Device) -> String {
    let names = [&device.name, &device.description];
    let name = names.into_iter().find(|name| !name.is_empty());
    name.map_or("node".to_owned(), Clone::clone)
}

/// `1 to 4, 11`
pub fn ranges(numbers: &[u16]) -> String {
    let runs = numbers.chunk_by(|a, b| a.checked_add(1) == Some(*b));
    let run = |run: &[u16]| match run {
        [first, .., last] => format!("{first} to {last}"),
        [only] => only.to_string(),
        [] => String::new(),
    };
    runs.map(run).collect::<Vec<_>>().join(", ")
}

impl Editor {
    /// Those in the project, and below them any others on the network.
    pub(super) fn list_nodes(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        let project = self.document.project.clone();
        rig::heading(ui, "Nodes", |ui| {
            self.add_node_menu(ui, "Add");
        });
        rig::list(ui, |ui| {
            for (n, node) in project.nodes.iter().enumerate() {
                let note = match node.enabled {
                    true => node.protocol.name(),
                    false => "Off",
                };
                let line = Line {
                    text: &node.name,
                    note: note.to_owned(),
                    dot: self.node_state(node).dot,
                    ..Line::default()
                };
                if self.list_line(ui, &Selection::Node(n), &node.name, &line) {
                    self.node = n;
                }
            }
            self.found(ui, &project);
        });
        self.finish_list();
    }

    /// Looks for nodes, but only while that is of any use.
    pub(super) fn discover(&mut self) {
        // While sending, one that goes missing is worth a warning anywhere.
        let nodes = &self.document.project.nodes;
        let is_missed =
            |n: &Node| n.enabled && n.protocol == Protocol::ArtNet && n.address.is_some();
        let matters = self.output && nodes.iter().any(is_missed);
        if !self.has_nodes() && self.workspace != Workspace::Show && !matters {
            return self.discovery.stop();
        }
        let networks = self.networks.iter();
        // Tests don't bother the network that they happen to run on.
        let networks: Vec<Network> = networks
            .filter(|n| !cfg!(test) || n.broadcast.is_none())
            .cloned()
            .collect();
        self.discovery.update(&networks);
    }

    /// The nodes on the network that aren't in the project yet.
    fn found(&mut self, ui: &mut Ui, project: &Project) {
        let is_new = |d: &Device| {
            let mut nodes = project.nodes.iter();
            !nodes
                .any(|n| n.protocol == Protocol::ArtNet && n.address == Some(IpAddr::V4(d.address)))
        };
        let all = self.discovery.devices();
        let any = !all.is_empty();
        let new: Vec<Device> = all.into_iter().filter(is_new).collect();
        ui.add_space(10.0);
        rig::heading(ui, "On the network", |_| {});
        if let Some(problem) = self.discovery.problem() {
            let problem = RichText::new(problem).color(WARNING);
            rig::remark(ui, problem);
        }
        if new.is_empty() {
            let text = match (any, self.discovery.is_settled()) {
                (true, _) => "All added",
                (false, false) => "Looking for Art-Net nodes…",
                (false, true) => "No Art-Net nodes found yet",
            };
            rig::remark(ui, text).on_hover_text(
                "Nodes have to be in the same address range as this computer, and macOS has to \
                 allow Craptrix under Privacy & Security > Local Network. sACN nodes can't be \
                 found.",
            );
        }
        for device in new {
            let outputs = match &device.outputs[..] {
                [] => "No outputs".to_owned(),
                outputs => format!("Art-Net {}", ranges(outputs)),
            };
            let mut add = false;
            let shown = ui.push_id(device.address, |ui| {
                rig::row(ui, device_name(&device).into(), |ui| {
                    add = ui.button("Add").clicked();
                });
                rig::remark(ui, device.address.to_string());
                rig::remark(ui, outputs);
            });
            shown.response.on_hover_text(&device.description);
            if add {
                self.add_found(project, &device);
            }
        }
    }

    fn add_found(&mut self, project: &Project, device: &Device) {
        let taken: Vec<String> = project.nodes.iter().map(|n| n.name.clone()).collect();
        // Art-Net 0 is universe 1 to begin with. Whatever its ports get later,
        // they go on listening to the number that they are set to.
        let mut ports: Vec<Port> = Vec::new();
        for output in &device.outputs {
            let port = Port {
                universe: output + 1,
                sent_as: Some(*output),
            };
            if !ports.contains(&port) {
                ports.push(port);
            }
        }
        self.node = project.nodes.len();
        self.document.edit(None, |d| {
            let node = [
                (
                    "name",
                    Value::from(unused_name(&device_name(device), &taken)),
                ),
                ("address", device.address.to_string().into()),
            ];
            edit::append(d, &[], "nodes", Table::from_iter(node));
            if !ports.is_empty() {
                edit::set_ports(d, project.nodes.len(), Some(&ports));
            }
        });
    }

    fn add_node_menu(&mut self, ui: &mut Ui, text: &str) {
        let project = self.document.project.clone();
        ui.menu_button(text, |ui| {
            for protocol in Protocol::ALL {
                if item(protocol.name()).show(ui) {
                    self.add_node(&project, protocol);
                }
            }
        });
    }

    fn add_node(&mut self, project: &Project, protocol: Protocol) {
        let taken: Vec<String> = project.nodes.iter().map(|n| n.name.clone()).collect();
        self.node = project.nodes.len();
        self.document.edit(None, |d| {
            let node = [
                ("name", Value::from(unused_name("node", &taken))),
                ("protocol", key(protocol).into()),
            ];
            edit::append(d, &[], "nodes", Table::from_iter(node));
        });
    }

    fn set_protocol(&mut self, node: &Node, n: usize, protocol: Protocol) {
        // Numbers for one protocol mean something else on the other.
        let ports = node.ports.as_ref().map(|ports| {
            let usual = |port: &Port| Port {
                sent_as: None,
                ..*port
            };
            ports.iter().map(usual).collect::<Vec<_>>()
        });
        self.document.edit(None, |d| {
            let path = edit::node(n);
            edit::set(d, &path, "protocol", key(protocol));
            let gone: &[&str] = match protocol {
                Protocol::ArtNet => &["priority"],
                Protocol::Sacn => &[],
            };
            for key in gone.iter().chain(&["offset", "artnet_start"]) {
                edit::unset(d, &path, key);
            }
            edit::set_ports(d, n, ports.as_deref());
        });
    }

    /// Whether a node is there, if there is a way to tell.
    pub(super) fn answers(&self, node: &Node) -> Option<bool> {
        let address = node.address?;
        let is_artnet = node.protocol == Protocol::ArtNet;
        is_artnet.then(|| self.discovery.answers(address))?
    }

    /// The settings of the node that is open. What it gets is beside them.
    pub(super) fn inspect_node(&mut self, ui: &mut Ui) {
        let project = self.document.project.clone();
        self.node = self.node.min(project.nodes.len().saturating_sub(1));
        let n = self.node;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let Some(node) = project.nodes.get(n) else {
                ui.weak("Nothing selected");
                return;
            };
            heading(ui, "Node");
            // Or a field that is being typed in would go on in another node.
            ui.push_id(n, |ui| self.node_settings(ui, node, n));
            match footer(ui, &["Duplicate"], &["Delete"], None) {
                Some("Duplicate") => self.duplicate_node(),
                Some(_) => self.delete_node(),
                None => {}
            }
        });
    }

    fn node_settings(&mut self, ui: &mut Ui, node: &Node, n: usize) {
        let path = edit::node(n);
        stack(ui, "node", |ui| {
            title(ui, "Name");
            if let Some(name) = text(ui, "node name", &node.name) {
                self.rename_node(n, &name);
            }
            ui.add_space(4.0);
            let mut enabled = node.enabled;
            let on = ui.checkbox(&mut enabled, "On");
            if on.on_hover_text("Off blacks it out").changed() {
                self.document.edit(None, |d| {
                    edit::set_unless_default(d, &path, "enabled", enabled, enabled);
                });
            }
            section(ui, "Connection");
            title(ui, "Protocol");
            let names = Protocol::ALL.map(|p| p.name().to_owned());
            if let Some(name) = choose(ui, "protocol", node.protocol.name(), &names)
                && let Some(new) = Protocol::ALL.into_iter().find(|p| p.name() == name)
            {
                self.set_protocol(node, n, new);
            }
            self.address_field(ui, node, n);
            if self.answers(node) == Some(true) {
                ui.weak("Found on the network");
            } else if self.node_state(node).is_bad() {
                ui.label(self.node_state(node).colored());
            }
            self.network_field(ui, node, n);
            if node.protocol == Protocol::Sacn {
                title(ui, "Priority").on_hover_text("The highest wins");
                let mut priority = node.priority;
                let field = number(&mut priority, "")
                    .range(0..=200)
                    .clamp_existing_to_range(false);
                let r = add_labelled(ui, field);
                if r.changed() {
                    self.document.edit(Some(r.id), |d| {
                        let value = i64::from(priority);
                        edit::set_unless_default(d, &path, "priority", value, priority == 100);
                    });
                }
            }
        });
    }

    pub(super) fn rename_node(&mut self, n: usize, name: &str) {
        self.document
            .edit(None, |d| edit::set(d, &edit::node(n), "name", name));
    }

    pub(super) fn duplicate_node(&mut self) {
        let nodes = &self.document.project.nodes;
        let Some(node) = nodes.get(self.node) else {
            return;
        };
        let taken: Vec<String> = nodes.iter().map(|n| n.name.clone()).collect();
        let (name, n, copy) = (unused_name(&node.name, &taken), self.node, nodes.len());
        self.document
            .edit(None, |d| edit::duplicate_node(d, n, &name));
        self.node = copy;
    }

    pub(super) fn delete_node(&mut self) {
        let n = self.node;
        self.document
            .edit(None, |d| edit::remove(d, &[], "nodes", n));
    }

    /// Who gets the universe that is being looked at.
    pub(super) fn universe_receivers(&mut self, ui: &mut Ui) {
        let project = self.document.project.clone();
        let build = self.document.build.clone();
        let universe = self.current_universe();
        let is_used = patched(&build).contains(&universe);
        heading(ui, &format!("Universe {universe}"));
        ui.weak(match contents(&build, universe) {
            nothing if !is_used => format!("Has {nothing} on it"),
            fixtures => fixtures,
        });
        let receivers = receivers(&project, universe, is_used);
        if receivers.is_empty() {
            if is_used {
                ui.colored_label(WARNING, "Not sent to any node");
            } else {
                ui.weak("Not sent to any node");
            }
        } else {
            let mut gone = None;
            let grid = Grid::new("receivers").num_columns(4);
            grid.show(ui, |ui| {
                for heading in ["Node", "Port", "Sent as", ""] {
                    ui.weak(heading);
                }
                ui.end_row();
                for (row, receiver) in receivers.iter().enumerate() {
                    let node = &project.nodes[receiver.node];
                    let off = if node.enabled { "" } else { " (off)" };
                    let link = ui.push_id(row, |ui| ui.link(format!("{}{off}", node.name)));
                    if link.inner.clicked() {
                        self.go_to_nodes(Some(receiver.node));
                    }
                    match receiver.port {
                        Some(port) => ui.label(port.to_string()),
                        None => ui.weak("all").on_hover_text("Every universe"),
                    };
                    match receiver.sent_as {
                        Some(number) => ui.label(format!("{} {number}", node.protocol.name())),
                        None => ui
                            .colored_label(WARNING, "none")
                            .on_hover_text("Out of range with this offset"),
                    };
                    if let Some(port) = receiver.port
                        && ui
                            .push_id((row, "remove"), |ui| ui.small_button("×"))
                            .inner
                            .on_hover_text("Remove port")
                            .clicked()
                    {
                        gone = Some((receiver.node, port - 1));
                    }
                    ui.end_row();
                }
            });
            if let Some((n, port)) = gone {
                let mut ports = project.nodes[n].ports.clone().unwrap_or_default();
                ports.remove(port);
                self.document
                    .edit(None, |d| edit::set_ports(d, n, Some(&ports)));
            }
        }
        if project.nodes.is_empty() {
            if ui.button("Add node").clicked() {
                self.go_to_nodes(None);
            }
            return;
        }
        // The others get everything already.
        let more = project.nodes.iter().enumerate().filter_map(|(n, node)| {
            let ports = node.ports.as_ref()?;
            let has_it = ports.iter().any(|port| port.universe == universe);
            (!has_it).then_some((n, node, ports))
        });
        let more: Vec<_> = more.collect();
        if more.is_empty() {
            return;
        }
        ui.menu_button("Send to", |ui| {
            for (n, node, ports) in more {
                let next = ports.len() + 1;
                if item(&format!("{}, port {next}", node.name)).show(ui) {
                    let mut ports = ports.clone();
                    ports.push(Port {
                        universe,
                        sent_as: None,
                    });
                    self.document
                        .edit(None, |d| edit::set_ports(d, n, Some(&ports)));
                }
            }
        });
    }

    /// What the node that is open gets.
    pub(super) fn node_ports(&mut self, ui: &mut Ui) {
        let project = self.document.project.clone();
        self.node = self.node.min(project.nodes.len().saturating_sub(1));
        let Some(node) = project.nodes.get(self.node) else {
            let rect = ui.available_rect_before_wrap();
            blank(ui, rect, "Nodes send the universes to your lights", |ui| {
                self.add_node_menu(ui, "Add node");
            });
            return;
        };
        ui.push_id(self.node, |ui| self.ports(ui, node, self.node));
    }

    fn address_field(&mut self, ui: &mut Ui, node: &Node, n: usize) {
        let hint = "Empty reaches every node";
        title(ui, "Address").on_hover_text(hint);
        let current = node.address.map_or(String::new(), |a| a.to_string());
        let empty = match node.protocol {
            Protocol::ArtNet => "Broadcast",
            Protocol::Sacn => "Multicast",
        };
        let Some(address) = field(ui, "address", &current, ui.available_width(), empty) else {
            return;
        };
        let path = edit::node(n);
        if address.is_empty() {
            self.document
                .edit(None, |d| edit::unset(d, &path, "address"));
        } else if let Ok(address) = address.parse::<IpAddr>() {
            self.document.edit(None, |d| {
                edit::set(d, &path, "address", address.to_string());
            });
        } else {
            self.message = Some(format!("{address:?} isn't an IP address."));
        }
    }

    fn network_field(&mut self, ui: &mut Ui, node: &Node, n: usize) {
        const ANY: &str = "Automatic";
        // With just one there is nothing to choose.
        let away = self.networks.iter().filter(|n| n.broadcast.is_some());
        if away.count() < 2 && node.interface.is_none() {
            return;
        }
        title(ui, "Network");
        let name = |n: &Network| format!("{} ({})", n.name, n.address);
        let current = node.interface.as_ref().map(|wanted| {
            let found = self.networks.iter().find(|n| n.is(wanted));
            found.map_or_else(|| format!("{wanted} (missing)"), name)
        });
        let options: Vec<String> = std::iter::once(ANY.to_owned())
            .chain(self.networks.iter().map(name))
            .collect();
        let current = current.as_deref().unwrap_or(ANY);
        if let Some(picked) = choose(ui, "network", current, &options) {
            let network = self.networks.iter().find(|n| name(n) == picked);
            let network = network.map(|n| n.name.clone());
            self.document.edit(None, |d| {
                let path = edit::node(n);
                match network {
                    // By name, as the address may change from day to day.
                    Some(network) => edit::set(d, &path, "interface", network),
                    None => edit::unset(d, &path, "interface"),
                }
            });
        }
    }
}
