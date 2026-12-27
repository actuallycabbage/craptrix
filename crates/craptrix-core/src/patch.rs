//! Compiles a [`Project`] into flat arrays that are cheap to run every frame.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt,
    net::IpAddr,
    ops::Range,
    sync::Arc,
};

use glam::{Affine3A, Quat, Vec2, Vec3};

use crate::{
    Pixel, Rect, Zone,
    address::{Address, CHANNELS, end, take},
    arrange::{Spot, spots},
    dmx::{Response, UNIVERSE_SIZE, Universe},
    emitters::Emitters,
    layout::{Cell, Layout, bounds},
    project::{
        Arrangement, BitDepth, Component, Fixture, Group, Mode, Node, Port, Project, Protocol,
        UNIVERSES, ZoneSpec,
    },
};

/// Far beyond any real rig. Stops a typo from using up all memory.
const MAX_PIXELS: u64 = 1_000_000;

/// In metres.
const MILLIMETRE: f32 = 0.001;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Severity {
    /// The rig will run, but probably not as intended.
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub severity: Severity,
    pub message: String,
    pub about: Subject,
}

/// What has to change to solve a problem. Numbers are indices into the project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Subject {
    /// A setting of the project as a whole.
    #[default]
    Project,
    /// What fixtures are, and their addresses.
    Fixtures(Vec<usize>),
    /// Where fixtures are, and in which group.
    Placing(Vec<usize>),
    Group(usize),
    Profile(String),
    /// Which zones there are.
    Zones,
    Zone(usize),
    /// Which nodes there are, and what they get between them.
    Nodes,
    Node(usize),
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let severity = match self.severity {
            Severity::Warning => "warning",
            Severity::Error => "error",
        };
        write!(f, "{severity}: {}", self.message)
    }
}

/// The channels a fixture takes up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    /// Index into [`Project::fixtures`].
    pub entry: usize,
    pub id: u32,
    pub fixture: String,
    pub first: Address,
    pub last: Address,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    pub pixels: Vec<Pixel>,
    /// Each zone with the name of its source, bottom first.
    pub zones: Vec<(String, Zone)>,
    /// Those with something on them, in ascending order.
    pub universes: Vec<u16>,
    /// One for each node, turned off or not.
    pub outputs: Vec<Output>,
    pub segments: Vec<Segment>,
    pub warnings: Vec<Diagnostic>,
    /// All universes end to end, holding the constant channels.
    template: Vec<u8>,
    ops: Vec<PackOp>,
    formats: Vec<Format>,
}

/// How to reach a node.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Route {
    pub protocol: Protocol,
    /// `None` is everyone.
    pub address: Option<IpAddr>,
    pub interface: Option<String>,
}

impl Route {
    /// Whether some receiver could hear both.
    pub fn overlaps(&self, other: &Self) -> bool {
        let differ = |a: &Option<String>, b: &Option<String>| a.is_some() && b.is_some() && a != b;
        self.protocol == other.protocol
            && match (self.address, other.address) {
                (Some(a), Some(b)) => a == b,
                (None, None) => !differ(&self.interface, &other.interface),
                _ => true,
            }
    }
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match (self.address, self.protocol) {
            (Some(address), _) => write!(f, "{address}"),
            (None, Protocol::ArtNet) => f.write_str("everyone (broadcast)"),
            (None, Protocol::Sacn) => f.write_str("everyone (multicast)"),
        }
    }
}

/// Highest takes precedence, channel by channel.
fn merge(data: &mut [u8; UNIVERSE_SIZE], other: &[u8; UNIVERSE_SIZE]) {
    for (level, other) in data.iter_mut().zip(other) {
        *level = (*level).max(*other);
    }
}

/// Everything sent to one node.
#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub name: String,
    pub route: Route,
    pub enabled: bool,
    pub priority: u8,
    /// By the number on the network, in ascending order.
    pub feeds: Vec<Feed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Feed {
    /// In our own numbers.
    pub universe: u16,
    /// On the network.
    pub sent_as: u16,
}

impl Output {
    /// Whether it uses this number on the network.
    pub fn uses(&self, number: u16) -> bool {
        self.feeds.iter().any(|f| f.sent_as == number)
    }

    /// Whether both reach the very same place, so that what they send there under
    /// the same number has to be merged.
    fn joins(&self, other: &Self) -> bool {
        self.enabled
            && other.enabled
            && self.route.address == other.route.address
            && self.route.overlaps(&other.route)
    }

    /// Picks what this node gets from [`Patch::pack`], under its own numbers.
    /// Ports whose universe has nothing on it are dark. Where several universes
    /// have the same number, the highest level wins.
    fn select(&self, universes: &[Universe]) -> Vec<Universe> {
        let mut selected: Vec<Universe> = Vec::with_capacity(self.feeds.len());
        for feed in &self.feeds {
            let found = universes.binary_search_by_key(&feed.universe, |u| u.number);
            let data = found.map_or([0; UNIVERSE_SIZE], |i| universes[i].data);
            match selected.last_mut() {
                Some(last) if last.number == feed.sent_as => merge(&mut last.data, &data),
                _ => selected.push(Universe {
                    number: feed.sent_as,
                    data,
                }),
            }
        }
        selected
    }

    /// The reverse of [`Self::select`]: adds what was `heard` on the network to
    /// `universes`, under our own numbers.
    pub fn restore(
        &self,
        heard: &BTreeMap<u16, [u8; UNIVERSE_SIZE]>,
        universes: &mut BTreeMap<u16, [u8; UNIVERSE_SIZE]>,
    ) {
        for feed in &self.feeds {
            if let Some(data) = heard.get(&feed.sent_as) {
                universes.insert(feed.universe, *data);
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Format {
    components: Vec<Component>,
    bit_depth: BitDepth,
    response: Response,
    emitters: Emitters,
}

/// Writes one pixel's channels at `offset` in the end-to-end universes.
#[derive(Clone, Copy, Debug, PartialEq)]
struct PackOp {
    pixel: u32,
    offset: u32,
    format: u32,
    gain: Vec3,
}

impl Format {
    fn new(mode: &Mode) -> Self {
        Self {
            components: mode.components.clone(),
            bit_depth: mode.bit_depth,
            response: mode.response,
            emitters: Emitters::new(&mode.components),
        }
    }

    fn channels(&self) -> usize {
        self.components.len()
            * match self.bit_depth {
                BitDepth::Eight => 1,
                BitDepth::Sixteen => 2,
            }
    }

    fn write(&self, light: Vec3, slots: &mut [u8]) {
        let levels = self.emitters.mix(light);
        let level = |component: &Component| match component {
            Component::Off => 0.0,
            component => self.response.encode(levels.get(*component)),
        };
        match self.bit_depth {
            BitDepth::Eight => {
                for (slot, component) in slots.iter_mut().zip(&self.components) {
                    *slot = (level(component) * 255.0).round() as u8;
                }
            }
            BitDepth::Sixteen => {
                for (pair, component) in slots
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(&self.components)
                {
                    let value = (level(component) * 65535.0).round() as u16;
                    pair.copy_from_slice(&value.to_be_bytes());
                }
            }
        }
    }
}

impl Format {
    /// The light a fixture makes from its channels.
    fn read(&self, slots: &[u8]) -> Vec3 {
        let bytes = self.channels() / self.components.len();
        slots
            .chunks_exact(bytes)
            .zip(&self.components)
            .map(|(slot, component)| {
                let value = match *slot {
                    [coarse, fine] => u16::from_be_bytes([coarse, fine]) as f32 / 65535.0,
                    _ => slot[0] as f32 / 255.0,
                };
                self.emitters.color(*component) * self.response.decode(value)
            })
            .sum()
    }
}

impl Patch {
    /// The reverse of [`Self::pack`]: works out what the fixtures would show.
    /// `colors` is by pixel; those without data are left alone.
    pub fn unpack(&self, universes: &BTreeMap<u16, [u8; UNIVERSE_SIZE]>, colors: &mut [Vec3]) {
        let data: Vec<u8> = self
            .universes
            .iter()
            .flat_map(|n| universes.get(n).copied().unwrap_or([0; UNIVERSE_SIZE]))
            .collect();
        for op in &self.ops {
            let offset = op.offset as usize;
            if universes.contains_key(&self.universes[offset / UNIVERSE_SIZE]) {
                let format = &self.formats[op.format as usize];
                colors[op.pixel as usize] = format.read(&data[offset..offset + format.channels()]);
            }
        }
    }

    /// The same, but whatever the picture, no pixel lights up. Everything is
    /// still sent, so nodes don't fall back on a look of their own.
    pub fn blacked_out(&self) -> Self {
        let mut patch = self.clone();
        for op in &mut patch.ops {
            op.gain = Vec3::ZERO;
        }
        patch
    }

    /// What each output sends, given all of [`Self::pack`].
    pub fn select(&self, universes: &[Universe]) -> Vec<Vec<Universe>> {
        let outputs = self.outputs.iter();
        let alone: Vec<_> = outputs.map(|o| o.select(universes)).collect();
        let mut all = alone.clone();
        for (i, a) in self.outputs.iter().enumerate() {
            for (j, b) in self.outputs.iter().enumerate() {
                if i == j || !a.joins(b) {
                    continue;
                }
                for sent in &mut all[i] {
                    if let Ok(at) = alone[j].binary_search_by_key(&sent.number, |u| u.number) {
                        merge(&mut sent.data, &alone[j][at].data);
                    }
                }
            }
        }
        all
    }

    /// Fills in every universe from linear-light pixel colours, in order and
    /// under our own numbers.
    pub fn pack(&self, colors: &[[f32; 4]]) -> Vec<Universe> {
        let mut data = self.template.clone();
        for op in &self.ops {
            let format = &self.formats[op.format as usize];
            let offset = op.offset as usize;
            let [r, g, b, _] = colors[op.pixel as usize];
            // Clamped first, so that extra LEDs share what can be shown.
            let light = Vec3::new(r, g, b).clamp(Vec3::ZERO, Vec3::ONE) * op.gain;
            format.write(light, &mut data[offset..offset + format.channels()]);
        }
        self.universes
            .iter()
            .zip(data.as_chunks::<UNIVERSE_SIZE>().0)
            .map(|(number, data)| Universe {
                number: *number,
                data: *data,
            })
            .collect()
    }
}

/// Where a fixture ended up, whether or not it has an address.
#[derive(Clone, Debug, PartialEq)]
pub struct PlacedFixture {
    pub name: String,
    /// Index into [`Project::fixtures`].
    pub entry: usize,
    /// Its part of [`Build::pixels`].
    pub pixels: Range<u32>,
    /// The box around its pixels, anticlockwise from the bottom left.
    pub corners: [Vec3; 4],
}

/// As much of a project as makes sense, for showing while it is being edited.
#[derive(Clone, Debug)]
pub struct Build {
    /// Leaves out fixtures that have errors of their own.
    pub fixtures: Vec<PlacedFixture>,
    pub pixels: Vec<Pixel>,
    /// Matches [`Project::zones`].
    pub zones: Vec<(String, Zone)>,
    /// As much of the patch as could be worked out, even with errors.
    pub segments: Vec<Segment>,
    /// The runnable patch, or every reason why there isn't one.
    pub patch: Result<Arc<Patch>, Vec<Diagnostic>>,
}

/// Turns a project into a runnable patch, or every reason why it can't be.
pub fn compile(project: &Project) -> Result<Arc<Patch>, Vec<Diagnostic>> {
    build(project).patch
}

pub fn build(project: &Project) -> Build {
    let mut log = Log::default();
    check_globals(project, &mut log);
    let zones = compile_zones(project, &mut log);
    let placed = place_fixtures(project, &mut log);
    let mut packing = PackBuild::default();
    let segments = patch_fixtures(project, &placed, &mut packing, &mut log);
    let universes: Vec<u16> = packing.universes.keys().copied().collect();
    let outputs: Vec<Output> = project
        .nodes
        .iter()
        .enumerate()
        .map(|(i, node)| {
            log.about(Subject::Node(i));
            compile_node(node, &universes, &mut log)
        })
        .collect();
    check_shared_universes(&outputs, &mut log);
    if !log.has_errors() {
        check_all_sent(&universes, &outputs, &mut log);
    }
    let index: HashMap<u16, u32> = universes.iter().copied().zip(0..).collect();
    // A split pixel runs on into the next universe number, which is also the
    // next one along here, so writing straight on is right.
    let ops = packing.ops.into_iter().map(|(position, op)| PackOp {
        offset: index[&universe_of(position)] * UNIVERSE_SIZE as u32 + (position % CHANNELS) as u32,
        ..op
    });
    let ops: Vec<PackOp> = ops.collect();
    let formats = placed.iter().map(|p| Format::new(p.mode)).collect();

    let pixels: Vec<Pixel> = placed.iter().flat_map(|p| p.pixels.clone()).collect();
    let fixtures = placed
        .into_iter()
        .map(|p| PlacedFixture {
            pixels: p.first_pixel..p.first_pixel + p.pixels.len() as u32,
            name: p.name,
            entry: p.entry,
            corners: p.corners,
        })
        .collect();
    let patch = if log.has_errors() {
        Err(log.entries)
    } else {
        Ok(Arc::new(Patch {
            pixels: pixels.clone(),
            zones: zones.clone(),
            template: packing.universes.values().flat_map(|u| u.data).collect(),
            universes,
            ops,
            formats,
            outputs,
            segments: segments.clone(),
            warnings: log.entries,
        }))
    };
    Build {
        fixtures,
        pixels,
        zones,
        segments,
        patch,
    }
}

#[derive(Default)]
struct Log {
    entries: Vec<Diagnostic>,
    /// What anything logged from here on is about.
    about: Subject,
}

impl Log {
    fn about(&mut self, subject: Subject) {
        self.about = subject;
    }

    fn error(&mut self, message: impl Into<String>) {
        self.push(Severity::Error, message.into());
    }

    fn warn(&mut self, message: impl Into<String>) {
        self.push(Severity::Warning, message.into());
    }

    fn push(&mut self, severity: Severity, message: String) {
        let about = self.about.clone();
        self.entries.push(Diagnostic {
            severity,
            message,
            about,
        });
    }

    fn has_errors(&self) -> bool {
        self.entries.iter().any(|d| d.severity == Severity::Error)
    }

    /// Logs an error unless `ok`, and passes `ok` on.
    fn check(&mut self, ok: bool, message: impl FnOnce() -> String) -> bool {
        if !ok {
            self.error(message());
        }
        ok
    }
}

fn finite(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite())
}

fn positive(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite() && *v > 0.0)
}

/// Multipliers can be any sensible amount, but not negative.
fn multiplier(values: &[f32]) -> bool {
    values.iter().all(|v| v.is_finite() && *v >= 0.0)
}

fn check_globals(project: &Project, log: &mut Log) {
    log.check((1.0..=240.0).contains(&project.fps), || {
        format!("fps must be between 1 and 240, not {}", project.fps)
    });
    log.check(multiplier(&[project.brightness]), || {
        "brightness can't be negative".into()
    });
    if project.zones.is_empty() {
        log.about(Subject::Zones);
        log.warn("there are no zones, so nothing will light up");
    }
    let mut names = HashSet::new();
    for (i, node) in project.nodes.iter().enumerate() {
        log.about(Subject::Node(i));
        if !names.insert(&node.name) {
            log.error(format!("two nodes are called {:?}", node.name));
        }
    }
}

fn compile_zones(project: &Project, log: &mut Log) -> Vec<(String, Zone)> {
    let mut zones = Vec::new();
    for (i, spec) in project.zones.iter().enumerate() {
        let ZoneSpec {
            name,
            source,
            position,
            size,
            rotation,
            crop: [left, top, right, bottom],
            opacity,
            blend,
        } = spec;
        log.about(Subject::Zone(i));
        let label = match name {
            Some(name) => format!("zone {name:?}"),
            None => format!("zone {}", i + 1),
        };
        log.check(project.sources.contains_key(source), || {
            format!("{label} uses unknown source {source:?}")
        });
        log.check(positive(size), || {
            format!("{label}: size must be above zero")
        });
        log.check(finite(position) && rotation.is_finite(), || {
            format!("{label}: position and rotation must be ordinary numbers")
        });
        log.check(
            0.0 <= *left
                && left < right
                && *right <= 1.0
                && 0.0 <= *top
                && top < bottom
                && *bottom <= 1.0,
            || format!("{label}: crop must be [left, top, right, bottom], from 0 to 1"),
        );
        log.check((0.0..=1.0).contains(opacity), || {
            format!("{label}: opacity must be from 0 to 1")
        });
        let mut zone = Zone::front_facing(Vec3::ZERO, (*size).into());
        zone.transform = in_plane(*position, 0.0, *rotation) * zone.transform;
        zone.crop = Rect {
            min: Vec2::new(*left, *top),
            max: Vec2::new(*right, *bottom),
        };
        zone.opacity = *opacity;
        zone.blend = *blend;
        zones.push((source.clone(), zone));
    }
    zones
}

/// A move and an anticlockwise turn, as seen from the front.
fn in_plane([right, up]: [f32; 2], depth: f32, degrees: f32) -> Affine3A {
    Affine3A::from_rotation_translation(
        // The viewer looks along +Y, so their anticlockwise is about -Y.
        Quat::from_axis_angle(Vec3::NEG_Y, degrees.to_radians()),
        Vec3::new(right, depth, up),
    )
}

/// A single physical fixture.
struct Placed<'a> {
    name: String,
    /// Which of the project's fixtures it is.
    entry: usize,
    mode: &'a Mode,
    corners: [Vec3; 4],
    gain: Vec3,
    first_pixel: u32,
    pixels: Vec<Pixel>,
}

fn place_fixtures<'a>(project: &'a Project, log: &mut Log) -> Vec<Placed<'a>> {
    let groups = resolve_groups(&project.groups, log);
    let spots = spots(project);
    check_spots(project, &spots, log);
    let mut placed = Vec::new();
    let mut names = HashSet::new();
    let mut total = 0u64;
    for (entry, fixture) in project.fixtures.iter().enumerate() {
        log.about(Subject::Fixtures(vec![entry]));
        let name = &fixture.name;
        if !log.check(!name.is_empty(), || "a fixture has no name".into())
            || !log.check(names.insert(name), || {
                format!("two fixtures are called {name:?}")
            })
        {
            continue;
        }
        let numbers = [
            fixture.position[0],
            fixture.position[1],
            fixture.depth,
            fixture.rotation,
        ];
        log.check(
            multiplier(&fixture.gain) && multiplier(&[fixture.brightness]),
            || format!("{name}: brightness and gain can't be negative"),
        );
        log.about(Subject::Placing(vec![entry]));
        log.check(finite(&numbers), || {
            format!("{name}: position and rotation must be ordinary numbers")
        });
        if !log.check(
            fixture
                .size
                .is_none_or(|size| finite(&size) && size.iter().all(|v| *v > 0.0)),
            || format!("{name}: its size must be more than nothing"),
        ) {
            continue;
        }
        let parent = match &fixture.group {
            None => Affine3A::IDENTITY,
            Some(group) => match groups.get(group.as_str()) {
                Some(transform) => *transform,
                None => {
                    log.error(format!("{name} is in unknown group {group:?}"));
                    continue;
                }
            },
        };
        log.about(Subject::Fixtures(vec![entry]));
        let Some(mode) = find_mode(project, fixture, log) else {
            continue;
        };
        total = total.saturating_add(mode.layout.count());
        if total > MAX_PIXELS {
            log.about(Subject::Fixtures(vec![entry]));
            log.error(format!("{name} takes the rig past {MAX_PIXELS} pixels"));
            return placed;
        }
        let [mut right, mut up] = fixture.position;
        let mut degrees = fixture.rotation;
        if let Some(spot) = &spots[entry] {
            right += spot.at.x;
            up += spot.at.y;
            degrees += spot.degrees;
        }
        let transform = parent * in_plane([right, up], fixture.depth, degrees);
        let cells = mode.layout.cells().into_iter();
        let cells: Vec<Cell> = cells
            .map(|c| c.flipped(fixture.flip_horizontal, fixture.flip_vertical))
            .collect();
        let transform = match fixture.size {
            None => transform,
            // Of the space it is placed in, so that turned pixels are
            // stretched along with the fixture and not along themselves.
            Some(size) => {
                let (min, max) = bounds(&cells);
                let scale = Vec2::from(size) / ((max - min) * MILLIMETRE);
                transform * Affine3A::from_scale(Vec3::new(scale.x, 1.0, scale.y))
            }
        };
        placed.push(Placed {
            name: name.clone(),
            entry,
            mode,
            corners: fixture_corners(&cells, transform),
            gain: Vec3::from(fixture.gain) * fixture.brightness * project.brightness,
            first_pixel: placed
                .last()
                .map_or(0, |p: &Placed| p.first_pixel + p.pixels.len() as u32),
            pixels: fixture_pixels(&cells, transform),
        });
    }
    placed
}

fn check_spots(project: &Project, spots: &[Option<Spot>], log: &mut Log) {
    for (g, group) in project.groups.iter().enumerate() {
        log.about(Subject::Group(g));
        let name = &group.name;
        let numbers_ok = match &group.arrangement {
            None => {
                log.check(
                    group.spots.is_none() && group.member_rotation == 0.0,
                    || format!("group {name} has spots or member_rotation, but no arrangement"),
                );
                continue;
            }
            Some(Arrangement::Line {
                step,
                rotation_step,
            }) => finite(step) && rotation_step.is_finite(),
            Some(Arrangement::Grid { columns, spacing }) => {
                log.check(*columns > 0, || format!("group {name} needs columns"));
                finite(spacing)
            }
            Some(Arrangement::Circle {
                radius, start, arc, ..
            }) => finite(&[*radius, *start, *arc]),
        };
        log.check(numbers_ok && group.member_rotation.is_finite(), || {
            format!("group {name}: arrangement sizes must be ordinary numbers")
        });
        let mut taken = HashMap::new();
        for (i, (fixture, spot)) in project.fixtures.iter().zip(spots).enumerate() {
            if fixture.group.as_ref() == Some(name)
                && let Some(spot) = spot
                && let Some(other) = taken.insert(spot.number, i)
            {
                log.about(Subject::Placing(vec![other, i]));
                let other = &project.fixtures[other].name;
                log.warn(format!(
                    "{other} and {} share spot {} of {name}",
                    fixture.name, spot.number
                ));
            }
        }
    }
    for (i, (fixture, spot)) in project.fixtures.iter().zip(spots).enumerate() {
        log.about(Subject::Placing(vec![i]));
        log.check(fixture.spot.is_none() || spot.is_some(), || {
            format!(
                "{} has a spot, but isn't in an arranged group",
                fixture.name
            )
        });
        log.check(fixture.spot != Some(0), || {
            format!("{}: spots count from 1", fixture.name)
        });
    }
}

fn resolve_groups<'a>(groups: &'a [Group], log: &mut Log) -> HashMap<&'a str, Affine3A> {
    let mut by_name = HashMap::new();
    for (i, group) in groups.iter().enumerate() {
        log.about(Subject::Group(i));
        if by_name.insert(group.name.as_str(), group).is_some() {
            log.error(format!("two groups are called {:?}", group.name));
        }
        let numbers = [
            group.position[0],
            group.position[1],
            group.depth,
            group.rotation,
        ];
        log.check(finite(&numbers), || {
            format!(
                "group {}: position and rotation must be ordinary numbers",
                group.name
            )
        });
    }
    let mut resolved = HashMap::new();
    for (i, group) in groups.iter().enumerate() {
        log.about(Subject::Group(i));
        let mut transform = Affine3A::IDENTITY;
        let mut next = Some(group);
        let mut steps = 0;
        while let Some(current) = next {
            transform = in_plane(current.position, current.depth, current.rotation) * transform;
            next = match &current.group {
                None => None,
                Some(parent) => {
                    let found = by_name.get(parent.as_str()).copied();
                    if found.is_none() {
                        log.error(format!(
                            "group {:?} is in unknown group {parent:?}",
                            current.name
                        ));
                    }
                    found
                }
            };
            steps += 1;
            if steps > groups.len() {
                log.error(format!("group {:?} ends up inside itself", group.name));
                break;
            }
        }
        resolved.insert(group.name.as_str(), transform);
    }
    resolved
}

fn find_mode<'a>(project: &'a Project, fixture: &Fixture, log: &mut Log) -> Option<&'a Mode> {
    let name = &fixture.name;
    let Some(profile) = project.profiles.get(&fixture.profile) else {
        log.error(format!("{name} uses unknown profile {:?}", fixture.profile));
        return None;
    };
    let mode = match &fixture.mode {
        None => profile.modes.first(),
        Some(wanted) => profile.modes.iter().find(|m| m.name == *wanted),
    };
    let Some(mode) = mode else {
        let known: Vec<_> = profile.modes.iter().map(|m| m.name.as_str()).collect();
        log.error(format!(
            "{name}: profile {:?} has no such mode; it has: {}",
            fixture.profile,
            known.join(", ")
        ));
        return None;
    };
    let label = format!("profile {:?}", fixture.profile);
    log.about(Subject::Profile(fixture.profile.clone()));
    check_mode(&label, mode, log).then_some(mode)
}

/// What is wrong with a mode, whether or not any fixture uses it.
pub fn mode_problems(mode: &Mode) -> Vec<Diagnostic> {
    let mut log = Log::default();
    check_mode("this mode", mode, &mut log);
    log.entries
}

fn check_mode(label: &str, mode: &Mode, log: &mut Log) -> bool {
    let width = Format::new(mode).channels();
    let gamma_ok = !matches!(mode.response, Response::Gamma(g) if !positive(&[g]));
    let numbers_ok = match &mode.layout {
        Layout::Line { pitch, .. } => positive(&[*pitch]),
        Layout::Matrix { pitch, .. } => positive(pitch),
        Layout::Ring {
            diameter, start, ..
        } => positive(&[*diameter]) && start.is_finite(),
        Layout::Points { points, .. } => points.iter().all(|p| {
            finite(&p.at) && p.rotation.is_finite() && p.size.is_none_or(|size| positive(&size))
        }),
    };
    log.check(mode.layout.count() > 0, || format!("{label} has no pixels"))
        & log.check(width > 0 && width <= UNIVERSE_SIZE, || {
            format!("{label}: a pixel needs 1 to {UNIVERSE_SIZE} channels, not {width}")
        })
        & log.check(gamma_ok, || format!("{label}: gamma must be above zero"))
        & log.check(
            numbers_ok && positive(&mode.layout.pixel_size().to_array()),
            || format!("{label}: layout sizes must be above zero"),
        )
}

fn fixture_corners(cells: &[Cell], transform: Affine3A) -> [Vec3; 4] {
    let (min, max) = bounds(cells);
    [
        (min.x, min.y),
        (max.x, min.y),
        (max.x, max.y),
        (min.x, max.y),
    ]
    .map(|(x, up)| transform.transform_point3(Vec3::new(x, 0.0, up) * MILLIMETRE))
}

fn fixture_pixels(cells: &[Cell], transform: Affine3A) -> Vec<Pixel> {
    cells
        .iter()
        .map(|cell| {
            let at = cell.center * MILLIMETRE;
            let size = cell.size * MILLIMETRE;
            let local = Pixel::front_facing(Vec3::new(at.x, 0.0, at.y), size, cell.angle);
            Pixel {
                center: transform.transform_point3(local.center),
                half_u: transform.transform_vector3(local.half_u),
                half_v: transform.transform_vector3(local.half_v),
            }
        })
        .collect()
}

struct UniverseBuild {
    /// Which segment has each channel.
    owners: [Option<u32>; UNIVERSE_SIZE],
    data: [u8; UNIVERSE_SIZE],
}

fn universe_of(position: u64) -> u16 {
    (position / CHANNELS) as u16
}

/// Hands out channels to every fixture that has an address.
fn patch_fixtures(
    project: &Project,
    placed: &[Placed],
    build: &mut PackBuild,
    log: &mut Log,
) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    let mut unpatched = Vec::new();
    let mut ids: HashMap<u32, usize> = HashMap::new();
    for (index, fixture) in placed.iter().enumerate() {
        let entry = &project.fixtures[fixture.entry];
        let id = entry.id;
        if let Some(other) = ids.insert(id, fixture.entry) {
            log.about(Subject::Fixtures(vec![other, fixture.entry]));
            let other = &project.fixtures[other].name;
            log.warn(format!("{other} and {} both have ID {id}", entry.name));
        }
        let Some(address) = entry.address else {
            unpatched.push(fixture.entry);
            continue;
        };
        let (mode, split) = (fixture.mode, entry.split_pixels);
        let mut next = address.position();
        // A pixel that doesn't fit there goes to the next universe.
        let first = match mode.before.is_empty() {
            true => take(&mut next.clone(), mode.pixel_channels() as u64, split),
            false => next,
        };
        let first = Address::at(first).unwrap_or(address);
        let Some(last) = Address::at(end(mode, split, next) - 1) else {
            log.about(Subject::Fixtures(vec![fixture.entry]));
            log.error(format!(
                "{} doesn't fit before the end of universe {}",
                fixture.name,
                UNIVERSES.end()
            ));
            continue;
        };

        let owner = segments.len() as u32;
        segments.push(Segment {
            entry: fixture.entry,
            id: entry.id,
            fixture: fixture.name.clone(),
            first,
            last,
        });
        for channel in &mode.before {
            let at = take(&mut next, 1, split);
            build.claim(at, 1, owner);
            build.set_constant(at, channel.value);
        }
        let width = mode.pixel_channels() as u64;
        let count = fixture.pixels.len() as u32;
        for n in 0..count {
            let at = take(&mut next, width, split);
            build.claim(at, width, owner);
            build.ops.push((
                at,
                PackOp {
                    pixel: fixture.first_pixel + n,
                    offset: 0, // Known once every universe is.
                    format: index as u32,
                    gain: fixture.gain,
                },
            ));
        }
        for channel in &mode.after {
            let at = take(&mut next, 1, split);
            build.claim(at, 1, owner);
            build.set_constant(at, channel.value);
        }
        let mut clashes: Vec<_> = build.clashes.drain().collect();
        clashes.sort_unstable();
        for (other, position) in clashes {
            let at = Address::at(position).map_or(String::new(), |a| format!(" at {a}"));
            let Segment {
                entry: with,
                fixture: other,
                ..
            } = &segments[other as usize];
            log.about(Subject::Fixtures(vec![*with, fixture.entry]));
            log.error(format!("{} overlaps {other}{at}", fixture.name));
        }
    }
    if !unpatched.is_empty() {
        let name = |i: &usize| project.fixtures[*i].name.as_str();
        let names: Vec<&str> = unpatched.iter().map(name).collect();
        let message = format!("not patched: {}", summarise(&names));
        log.about(Subject::Fixtures(unpatched));
        log.warn(message);
    }
    segments
}

#[derive(Default)]
struct PackBuild {
    universes: BTreeMap<u16, UniverseBuild>,
    /// With each pixel's position in the address space.
    ops: Vec<(u64, PackOp)>,
    /// Earlier segments the current one collides with, and first where.
    clashes: HashSet<(u32, u64)>,
}

impl PackBuild {
    fn slot(&mut self, position: u64) -> (&mut UniverseBuild, usize) {
        let universe = self
            .universes
            .entry(universe_of(position))
            .or_insert_with(|| UniverseBuild {
                owners: [None; UNIVERSE_SIZE],
                data: [0; UNIVERSE_SIZE],
            });
        (universe, (position % CHANNELS) as usize)
    }

    fn claim(&mut self, start: u64, width: u64, owner: u32) {
        for position in start..start + width {
            let (universe, channel) = self.slot(position);
            let previous = universe.owners[channel].replace(owner);
            if let Some(other) = previous
                && other != owner
                && !self.clashes.iter().any(|(o, _)| *o == other)
            {
                self.clashes.insert((other, position));
            }
        }
    }

    fn set_constant(&mut self, position: u64, value: u8) {
        let (universe, channel) = self.slot(position);
        universe.data[channel] = value;
    }
}

fn summarise(names: &[&str]) -> String {
    const SHOWN: usize = 4;
    let mut text = names[..names.len().min(SHOWN)].join(", ");
    if names.len() > SHOWN {
        text += &format!(" and {} more", names.len() - SHOWN);
    }
    text
}

fn check_universe(label: &str, universe: u64, log: &mut Log) -> bool {
    let (first, last) = (*UNIVERSES.start(), *UNIVERSES.end());
    log.check((first.into()..=last.into()).contains(&universe), || {
        format!("{label}: there is no universe {universe}, only {first} to {last}")
    })
}

/// Works out what a node gets, given the universes with something on them.
fn compile_node(node: &Node, universes: &[u16], log: &mut Log) -> Output {
    let name = &node.name;
    let protocol = node.protocol.name();
    log.check(node.priority <= 200, || {
        format!("{name}: sACN priority goes up to 200")
    });

    let everything = || {
        let port = |universe: &u16| Port {
            universe: *universe,
            sent_as: None,
        };
        universes.iter().map(port).collect()
    };
    let known = node.protocol.universes();
    let mut feeds: Vec<Feed> = Vec::new();
    let mut unnumbered = BTreeSet::new();
    let mut shared = BTreeSet::new();
    for port in node.ports.clone().unwrap_or_else(everything) {
        let universe = port.universe;
        if !check_universe(name, universe.into(), log) {
            continue;
        }
        let number = match port.sent_as {
            Some(number) => Some(number).filter(|n| known.contains(n)),
            None => node.usual_number(universe),
        };
        if number.is_none() && port.sent_as.is_none() {
            unnumbered.insert(universe);
            continue;
        }
        let Some(sent_as) = number else {
            log.error(format!(
                "{name}: universe {universe} needs a number from {} to {} for {protocol}",
                known.start(),
                known.end()
            ));
            continue;
        };
        let feed = Feed { universe, sent_as };
        // Several ports can listen to the same thing.
        if feeds.contains(&feed) {
            continue;
        }
        if feeds.iter().any(|f| f.sent_as == sent_as) {
            shared.insert(sent_as);
        }
        feeds.push(feed);
    }
    let list = |numbers: &BTreeSet<u16>| {
        let numbers: Vec<String> = numbers.iter().map(u16::to_string).collect();
        summarise(&numbers.iter().map(String::as_str).collect::<Vec<_>>())
    };
    if !unnumbered.is_empty() {
        log.warn(format!(
            "{name}: universe {} can't be sent, as {protocol} only goes from {} to {}",
            list(&unnumbered),
            known.start(),
            known.end()
        ));
    }
    if !shared.is_empty() {
        log.warn(format!(
            "{name}: several universes are sent as {protocol} {}, so the highest level wins",
            list(&shared)
        ));
    }
    feeds.sort_unstable_by_key(|f| (f.sent_as, f.universe));
    Output {
        name: name.clone(),
        route: Route {
            protocol: node.protocol,
            address: node.address,
            interface: node.interface.clone(),
        },
        enabled: node.enabled,
        priority: node.priority,
        feeds,
    }
}

fn check_all_sent(universes: &[u16], outputs: &[Output], log: &mut Log) {
    if universes.is_empty() {
        return;
    }
    log.about(Subject::Nodes);
    if outputs.is_empty() {
        log.warn("there are no nodes yet, so nothing is sent");
        return;
    }
    let is_sent = |u: u16| {
        outputs
            .iter()
            .any(|o| o.feeds.iter().any(|f| f.universe == u))
    };
    let unsent: Vec<String> = universes
        .iter()
        .filter(|u| !is_sent(**u))
        .map(u16::to_string)
        .collect();
    if !unsent.is_empty() {
        let unsent: Vec<&str> = unsent.iter().map(String::as_str).collect();
        log.warn(format!("no node gets universe {}", summarise(&unsent)));
    }
}

/// Two nodes can send the same number to the same place, but it may be a slip.
fn check_shared_universes(outputs: &[Output], log: &mut Log) {
    for (i, a) in outputs.iter().enumerate() {
        log.about(Subject::Node(i));
        for b in &outputs[i + 1..] {
            if !(a.enabled && b.enabled && a.route.overlaps(&b.route)) {
                continue;
            }
            if let Some(shared) = a.feeds.iter().map(|f| f.sent_as).find(|n| b.uses(*n)) {
                let protocol = a.route.protocol.name();
                if a.joins(b) {
                    log.warn(format!(
                        "{} and {} both send {protocol} universe {shared} to {}, \
                         so the highest level wins",
                        a.name, b.name, a.route
                    ));
                } else {
                    // Could be on purpose, for a node that ignores the other.
                    log.warn(format!(
                        "{} and {} both send {protocol} universe {shared}, one of them to everyone",
                        a.name, b.name
                    ));
                }
            }
        }
    }
}
