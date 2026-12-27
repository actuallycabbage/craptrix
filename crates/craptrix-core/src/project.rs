//! The project file, as people write it. Nothing here is checked beyond its
//! syntax; [`crate::patch::compile`] does the rest.
//!
//! Positions are metres as `[right, up]`, seen from the front. Rotations are
//! degrees anticlockwise. Fixture dimensions, inside profiles, are millimetres.

use std::{
    collections::{BTreeMap, HashSet},
    fmt, io,
    net::IpAddr,
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

use serde::{
    Deserialize, Deserializer,
    de::{self, MapAccess, Visitor, value::MapAccessDeserializer},
};

use crate::{BlendMode, address::Address, dmx::Response, layout::Layout};

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    // Sources are left for the caller to print, or they would appear twice.
    #[error("could not read {path}")]
    Read { path: PathBuf, source: io::Error },
    #[error("could not understand {path}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    /// What to call it, if not by the name of its file.
    pub name: Option<String>,
    #[serde(default = "default_fps")]
    pub fps: f64,
    /// Scales every fixture. Handy for keeping LEDs dim on a small supply.
    #[serde(default = "one")]
    pub brightness: f32,
    /// Where profiles that aren't written inline live, relative to this file.
    #[serde(default = "default_profile_dir")]
    pub profile_dir: PathBuf,
    #[serde(default)]
    pub sources: BTreeMap<String, Source>,
    #[serde(default)]
    pub zones: Vec<ZoneSpec>,
    #[serde(default)]
    pub profiles: BTreeMap<String, Profile>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default, deserialize_with = "with_ids")]
    pub fixtures: Vec<Fixture>,
    /// Where the universes go. The rest doesn't depend on these.
    #[serde(default)]
    pub nodes: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Source {
    Syphon {
        /// Server or application name. Leave out to take the newest sender.
        name: Option<String>,
        #[serde(default)]
        flip: bool,
    },
    Ndi {
        /// `MACHINE (Sender)`, or either half. Leave out to take any sender.
        name: Option<String>,
    },
    Pattern {
        #[serde(default)]
        look: Look,
    },
}

/// What the built-in test pattern shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// Every colour, dimmer towards the bottom.
    #[default]
    Rainbow,
    /// Orange and yellow discs, with black between them.
    Discs,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ZoneSpec {
    /// Goes by its number and source without one.
    pub name: Option<String>,
    pub source: String,
    /// The middle of the zone.
    #[serde(default)]
    pub position: [f32; 2],
    pub size: [f32; 2],
    #[serde(default)]
    pub rotation: f32,
    /// Part of the picture to use: left, top, right, bottom, from 0 to 1.
    #[serde(default = "full_crop")]
    pub crop: [f32; 4],
    #[serde(default = "one")]
    pub opacity: f32,
    #[serde(default)]
    pub blend: BlendMode,
}

/// A kind of fixture.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub modes: Vec<Mode>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mode {
    #[serde(default)]
    pub name: String,
    /// The channels of one pixel, in order.
    pub components: Vec<Component>,
    #[serde(default)]
    pub bit_depth: BitDepth,
    #[serde(default)]
    pub response: Response,
    /// Constant channel values sent before the pixels, such as a dimmer.
    #[serde(default)]
    pub before: Vec<FixedChannel>,
    /// Constant channel values sent after the pixels.
    #[serde(default)]
    pub after: Vec<FixedChannel>,
    pub layout: Layout,
}

impl Mode {
    /// Channels that one pixel takes.
    pub fn pixel_channels(&self) -> usize {
        let per_component = match self.bit_depth {
            BitDepth::Eight => 1,
            BitDepth::Sixteen => 2,
        };
        self.components.len() * per_component
    }
}

/// A channel that stays at one value: just `255`, or
/// `{ name = "Dimmer", value = 255 }`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(from = "FixedText")]
pub struct FixedChannel {
    /// What the manual calls it. Only there to be read.
    pub name: String,
    pub value: u8,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "a channel is a value from 0 to 255, or { name = \"Dimmer\", value = 255 }"
)]
enum FixedText {
    Value(u8),
    Named { name: String, value: u8 },
}

impl From<FixedText> for FixedChannel {
    fn from(text: FixedText) -> Self {
        match text {
            FixedText::Value(value) => Self {
                name: String::new(),
                value,
            },
            FixedText::Named { name, value } => Self { name, value },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub enum Component {
    #[serde(rename = "r")]
    Red,
    #[serde(rename = "g")]
    Green,
    #[serde(rename = "b")]
    Blue,
    /// The part red, green and blue have in common, which they then don't show.
    #[serde(rename = "w")]
    White,
    /// White of about 3000 K. Next to a plain white, which can also stand for
    /// cool white, the two are balanced to match.
    #[serde(rename = "ww")]
    WarmWhite,
    #[serde(rename = "a")]
    Amber,
    #[serde(rename = "lime")]
    Lime,
    #[serde(rename = "cyan")]
    Cyan,
    /// Follows how violet the picture is, as video has no ultraviolet. Doesn't
    /// take anything away from the other colours.
    #[serde(rename = "uv")]
    Uv,
    /// Overall brightness, for single-colour fixtures.
    #[serde(rename = "i")]
    Intensity,
    /// A channel to leave at zero.
    #[serde(rename = "off")]
    Off,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(try_from = "u8")]
pub enum BitDepth {
    #[default]
    Eight,
    /// Two channels per component, coarse then fine.
    Sixteen,
}

impl TryFrom<u8> for BitDepth {
    type Error = String;

    fn try_from(bits: u8) -> Result<Self, String> {
        match bits {
            8 => Ok(Self::Eight),
            16 => Ok(Self::Sixteen),
            _ => Err(format!("bit_depth must be 8 or 16, not {bits}")),
        }
    }
}

/// Moves and turns everything placed in it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub name: String,
    /// Another group that this one is part of.
    pub group: Option<String>,
    #[serde(default)]
    pub position: [f32; 2],
    #[serde(default)]
    pub depth: f32,
    #[serde(default)]
    pub rotation: f32,
    /// Lays out the fixtures that are directly in the group, in the order they
    /// are listed. See [`crate::arrange`].
    pub arrangement: Option<Arrangement>,
    /// Have at least this many spots, to leave some at the end empty.
    pub spots: Option<u32>,
    /// Turns each fixture on the spot. `rotation` turns the whole group.
    #[serde(default)]
    pub member_rotation: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Arrangement {
    Line {
        /// From one spot to the next.
        step: [f32; 2],
        /// Extra rotation from one spot to the next.
        #[serde(default)]
        rotation_step: f32,
    },
    /// Numbered along the top row first, left to right.
    Grid {
        columns: u32,
        /// Between columns, then between rows.
        spacing: [f32; 2],
    },
    Circle {
        radius: f32,
        /// Where spot 1 is: 0 is the right, 90 the top.
        #[serde(default = "top")]
        start: f32,
        /// Degrees to spread over. Negative goes clockwise.
        #[serde(default = "full_turn")]
        arc: f32,
        /// Turn fixtures so that their tops face outwards.
        #[serde(default = "yes")]
        rotate: bool,
    },
}

/// The one after the highest ID, or once there is none, the lowest that is free.
pub fn next_id(ids: &[u32]) -> u32 {
    let highest = ids.iter().copied().max().unwrap_or(0);
    highest.checked_add(1).unwrap_or_else(|| {
        let taken: HashSet<u32> = ids.iter().copied().collect();
        (1..highest).find(|id| !taken.contains(id)).unwrap_or(1)
    })
}

/// Gives everything without an ID, which is 0, one of its own. The same list
/// always gets the same ones.
pub fn fill_ids(ids: &mut [u32]) {
    let mut next = next_id(ids);
    for i in 0..ids.len() {
        if ids[i] == 0 {
            ids[i] = next;
            next = next.checked_add(1).unwrap_or_else(|| next_id(ids));
        }
    }
}

fn with_ids<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Fixture>, D::Error> {
    let mut fixtures = Vec::<Fixture>::deserialize(deserializer)?;
    let mut ids: Vec<u32> = fixtures.iter().map(|f| f.id).collect();
    fill_ids(&mut ids);
    for (fixture, id) in fixtures.iter_mut().zip(ids) {
        fixture.id = id;
    }
    Ok(fixtures)
}

/// One fixture.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fixture {
    /// A number to find it by, from 1. Those without one are given the next
    /// that is free when a project is read, so 0 is only for new ones.
    #[serde(default)]
    pub id: u32,
    pub name: String,
    pub profile: String,
    /// Defaults to the profile's first mode.
    pub mode: Option<String>,
    /// Its first channel, such as `"3.101"`. The universe is one of
    /// [`UNIVERSES`]. A fixture without an address is placed, but not sent.
    pub address: Option<Address>,
    /// Mirror the pixels left to right, before any rotation. For fixtures that
    /// are mounted the other way around, or whose data goes in at the far end.
    #[serde(default)]
    pub flip_horizontal: bool,
    /// The same from top to bottom.
    #[serde(default)]
    pub flip_vertical: bool,
    /// Let a pixel start in one universe and end in the next.
    #[serde(default)]
    pub split_pixels: bool,
    pub group: Option<String>,
    /// Which spot of an arranged group to take, counting from 1. Defaults to
    /// the one after the fixture before it.
    pub spot: Option<u32>,
    /// The middle of the fixture, from the middle of its group or from its
    /// spot in that.
    #[serde(default)]
    pub position: [f32; 2],
    #[serde(default)]
    pub depth: f32,
    /// Added to the rotation of its spot.
    #[serde(default)]
    pub rotation: f32,
    /// How wide and high the whole fixture is, in metres and before any
    /// rotation, if that isn't what its profile says.
    pub size: Option<[f32; 2]>,
    #[serde(default = "one")]
    pub brightness: f32,
    /// Red, green and blue multipliers, for matching fixtures to each other.
    #[serde(default = "full_gain")]
    pub gain: [f32; 3],
}

impl Fixture {
    pub fn new(name: &str, profile: &str) -> Self {
        Self {
            id: 0,
            name: name.to_owned(),
            profile: profile.to_owned(),
            mode: None,
            address: None,
            flip_horizontal: false,
            flip_vertical: false,
            split_pixels: false,
            group: None,
            spot: None,
            position: [0.0; 2],
            depth: 0.0,
            rotation: 0.0,
            size: None,
            brightness: one(),
            gain: full_gain(),
        }
    }
}

/// Our own universe numbers, which count from 1 and are shared by the whole rig.
/// Nodes decide what they are called on the network.
pub const UNIVERSES: RangeInclusive<u16> = 1..=63_999;

/// Somewhere to send to: a node, or everyone who listens.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub name: String,
    #[serde(default)]
    pub protocol: Protocol,
    /// Send only here. Without an address, whoever is on the network gets it:
    /// by multicast for sACN, and broadcast for Art-Net.
    pub address: Option<IpAddr>,
    /// The network to send on, by name (`"en0"`) or by this computer's address
    /// on it. Defaults to whichever leads to the address, or to all of them.
    pub interface: Option<String>,
    /// Turn off to keep its settings, but dark.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// Added to the number that universes go out as, for any that `ports`
    /// doesn't decide. Without it, universe 1 is Art-Net 0 or sACN 1.
    #[serde(default, alias = "artnet_start")]
    pub offset: i32,
    /// Does nothing. Projects from when there was ArtSync may still have it.
    #[serde(default, rename = "sync")]
    pub unused_sync: de::IgnoredAny,
    /// Receivers that hear several sources follow the highest, up to 200. Only
    /// for sACN.
    #[serde(default = "usual_priority")]
    pub priority: u8,
    /// What to send, with as many ports as you like. Defaults to every universe
    /// that has something on it.
    pub ports: Option<Vec<Port>>,
}

impl Node {
    /// Sends everything to everyone.
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            protocol: Protocol::default(),
            address: None,
            interface: None,
            enabled: true,
            offset: 0,
            unused_sync: de::IgnoredAny,
            priority: usual_priority(),
            ports: None,
        }
    }

    /// The number a universe has on the network unless its port says otherwise,
    /// if the protocol has it.
    pub fn usual_number(&self, universe: u16) -> Option<u16> {
        let first = match self.protocol {
            Protocol::ArtNet => 0,
            Protocol::Sacn => 1,
        };
        let number = i64::from(universe) - 1 + first + i64::from(self.offset);
        let number = u16::try_from(number).ok()?;
        self.protocol
            .universes()
            .contains(&number)
            .then_some(number)
    }
}

/// One output of a node. Can be written as just the universe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Port {
    /// Which of our universes it gets. Several ports can get the same one.
    pub universe: u16,
    /// What the node knows it as, if not [`Node::usual_number`].
    pub sent_as: Option<u16>,
}

impl<'de> Deserialize<'de> for Port {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Table {
            universe: u16,
            sent_as: Option<u16>,
        }

        struct NumberOrTable;
        impl<'de> Visitor<'de> for NumberOrTable {
            type Value = Port;

            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a universe or a table")
            }

            fn visit_i64<E: de::Error>(self, number: i64) -> Result<Port, E> {
                let universe = u16::try_from(number)
                    .map_err(|_| E::custom(format!("there is no universe {number}")))?;
                Ok(Port {
                    universe,
                    sent_as: None,
                })
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Port, A::Error> {
                let t = Table::deserialize(MapAccessDeserializer::new(map))?;
                Ok(Port {
                    universe: t.universe,
                    sent_as: t.sent_as,
                })
            }
        }
        deserializer.deserialize_any(NumberOrTable)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    ArtNet,
    Sacn,
}

impl Protocol {
    pub const ALL: [Self; 2] = [Self::ArtNet, Self::Sacn];

    pub fn name(self) -> &'static str {
        match self {
            Self::ArtNet => "Art-Net",
            Self::Sacn => "sACN",
        }
    }

    /// The universe numbers there are on the network.
    pub fn universes(self) -> RangeInclusive<u16> {
        match self {
            Self::ArtNet => 0..=0x7FFF,
            Self::Sacn => 1..=63_999,
        }
    }
}

impl Project {
    /// Reads a project and any profiles it uses from separate files.
    ///
    /// Also returns every path that mattered, even after an error, so that a
    /// caller can watch them and try again when one changes.
    pub fn load(path: &Path) -> (Vec<PathBuf>, Result<Self, LoadError>) {
        let (mut paths, result) = match read_text(path) {
            Ok(text) => Self::parse(&text, path, |path| std::fs::read_to_string(path)),
            Err(e) => (Vec::new(), Err(e)),
        };
        paths.insert(0, path.to_owned());
        (paths, result)
    }

    /// As [`Self::load`], for text that would be saved at `path`, with `read`
    /// supplying the profiles. The paths returned are just those of profiles.
    pub fn parse(
        text: &str,
        path: &Path,
        read: impl FnMut(&Path) -> io::Result<String>,
    ) -> (Vec<PathBuf>, Result<Self, LoadError>) {
        let mut paths = Vec::new();
        let result = Self::parse_tracking(text, path, read, &mut paths);
        (paths, result)
    }

    fn parse_tracking(
        text: &str,
        path: &Path,
        mut read: impl FnMut(&Path) -> io::Result<String>,
        paths: &mut Vec<PathBuf>,
    ) -> Result<Self, LoadError> {
        let mut project: Self = parse(text, path)?;
        let dir = project.profile_folder(path);
        for fixture in &project.fixtures {
            let name = &fixture.profile;
            if !project.profiles.contains_key(name) {
                let path = dir.join(format!("{name}.toml"));
                paths.push(path.clone());
                let text = read(&path).map_err(|source| LoadError::Read {
                    path: path.clone(),
                    source,
                })?;
                let profile = parse(&text, &path)?;
                project.profiles.insert(name.clone(), profile);
            }
        }
        Ok(project)
    }

    /// Part of a project, without looking for the profiles it mentions.
    pub fn parse_part(text: &str) -> Option<Self> {
        toml::from_str(text).ok()
    }

    /// Where profiles are, for a project saved at `path`.
    pub fn profile_folder(&self, path: &Path) -> PathBuf {
        path.parent()
            .unwrap_or(Path::new(""))
            .join(&self.profile_dir)
    }
}

impl Profile {
    /// Reads the text of a profile's own file.
    pub fn parse(text: &str, path: &Path) -> Result<Self, LoadError> {
        parse(text, path)
    }
}

fn read_text(path: &Path) -> Result<String, LoadError> {
    std::fs::read_to_string(path).map_err(|source| LoadError::Read {
        path: path.to_owned(),
        source,
    })
}

fn parse<T: serde::de::DeserializeOwned>(text: &str, path: &Path) -> Result<T, LoadError> {
    toml::from_str(text).map_err(|source| LoadError::Parse {
        path: path.to_owned(),
        source: Box::new(source),
    })
}

fn default_fps() -> f64 {
    40.0
}
fn default_profile_dir() -> PathBuf {
    "profiles".into()
}
fn one() -> f32 {
    1.0
}
fn full_gain() -> [f32; 3] {
    [1.0; 3]
}
fn full_crop() -> [f32; 4] {
    [0.0, 0.0, 1.0, 1.0]
}
fn top() -> f32 {
    90.0
}
fn full_turn() -> f32 {
    360.0
}
fn yes() -> bool {
    true
}
fn usual_priority() -> u8 {
    100
}
