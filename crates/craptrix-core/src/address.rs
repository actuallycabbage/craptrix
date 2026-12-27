//! Where fixtures are in the DMX address space: 512 channels to a universe,
//! both counting from 1, on one list of universes for the whole rig.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, de};

use crate::{
    dmx::UNIVERSE_SIZE,
    project::{Mode, UNIVERSES},
};

pub const CHANNELS: u64 = UNIVERSE_SIZE as u64;

/// Written as `3.101`, for channel 101 of universe 3.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Address {
    pub universe: u16,
    pub channel: u16,
}

impl Address {
    /// Channels from the start of the address space, or rather from where
    /// universe 0 would be.
    pub fn position(self) -> u64 {
        u64::from(self.universe) * CHANNELS + u64::from(self.channel) - 1
    }

    /// The reverse of [`Self::position`], or `None` past the last universe.
    pub fn at(position: u64) -> Option<Self> {
        let universe = u16::try_from(position / CHANNELS).ok()?;
        UNIVERSES.contains(&universe).then_some(Self {
            universe,
            channel: (position % CHANNELS) as u16 + 1,
        })
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}", self.universe, self.channel)
    }
}

#[derive(Debug, thiserror::Error)]
#[error("{0:?} isn't an address. Write the universe and channel, like 3.101")]
pub struct NotAnAddress(String);

impl FromStr for Address {
    type Err = NotAnAddress;

    /// Takes `3.101`, `3/101` or `3 101`, or just `3` for its first channel.
    fn from_str(text: &str) -> Result<Self, NotAnAddress> {
        let parse = || {
            let (universe, channel) = match text.trim().split_once(['.', '/', ' ']) {
                Some((universe, channel)) => (universe, channel.trim().parse().ok()?),
                None => (text, 1),
            };
            let universe = universe.trim().parse().ok()?;
            let ok = UNIVERSES.contains(&universe) && (1..=512).contains(&channel);
            ok.then_some(Self { universe, channel })
        };
        parse().ok_or_else(|| NotAnAddress(text.to_owned()))
    }
}

impl<'de> Deserialize<'de> for Address {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Text;
        impl de::Visitor<'_> for Text {
            type Value = Address;

            // As a number, 3.1 and 3.10 would be the same.
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("an address in quotes, like \"3.101\"")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Address, E> {
                text.parse().map_err(E::custom)
            }
        }
        deserializer.deserialize_any(Text)
    }
}

/// Moves `next` past `width` channels, and says where they start. They are kept
/// in one universe unless `split`.
pub(crate) fn take(next: &mut u64, width: u64, split: bool) -> u64 {
    if !split && *next % CHANNELS + width > CHANNELS {
        *next = next.next_multiple_of(CHANNELS);
    }
    let start = *next;
    *next += width;
    start
}

/// The position after the last channel of a fixture that starts at `start`.
pub fn end(mode: &Mode, split_pixels: bool, start: u64) -> u64 {
    let mut next = start + mode.before.len() as u64;
    let width = mode.pixel_channels() as u64;
    for _ in 0..mode.layout.count() {
        take(&mut next, width, split_pixels);
    }
    next + mode.after.len() as u64
}
