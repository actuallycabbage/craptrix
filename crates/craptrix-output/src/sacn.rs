//! Streaming ACN (ANSI E1.31) data packets.

use std::{
    hash::{BuildHasher, RandomState},
    net::Ipv4Addr,
    sync::OnceLock,
};

use craptrix_core::dmx::{UNIVERSE_SIZE, Universe};

pub const PORT: u16 = 5568;
pub const PACKET_SIZE: usize = DATA + UNIVERSE_SIZE;

const PREAMBLE: [u8; 16] = *b"\x00\x10\x00\x00ASC-E1.17\0\0\0";
const SOURCE_NAME: &[u8] = b"Craptrix";
const DATA: usize = 126;
/// The options bit for the end of a stream.
const TERMINATED: u8 = 0x40;

/// Identifies this run of the program to receivers.
fn component_id() -> &'static [u8; 16] {
    static ID: OnceLock<[u8; 16]> = OnceLock::new();
    ID.get_or_init(|| {
        // The standard library's hashers are seeded at random.
        let random = [0, 1].map(|n| RandomState::new().hash_one(n).to_be_bytes());
        let mut id = [0; 16];
        id.copy_from_slice(random.as_flattened());
        // Marks it as a random UUID.
        id[6] = id[6] & 0x0F | 0x40;
        id[8] = id[8] & 0x3F | 0x80;
        id
    })
}

/// Where receivers of a universe listen for it.
pub fn multicast_group(universe: u16) -> Ipv4Addr {
    let [high, low] = universe.to_be_bytes();
    Ipv4Addr::new(239, 255, high, low)
}

/// `last` tells receivers that this source is done with the universe, so that
/// they needn't wait for it to time out.
pub fn encode(universe: &Universe, sequence: u8, priority: u8, last: bool) -> [u8; PACKET_SIZE] {
    let mut packet = [0; PACKET_SIZE];
    let mut put = |at: usize, bytes: &[u8]| packet[at..at + bytes.len()].copy_from_slice(bytes);
    // Each layer starts with its length to the end of the packet.
    let length = |from: usize| (0x7000 | (PACKET_SIZE - from) as u16).to_be_bytes();
    // Root layer
    put(0, &PREAMBLE);
    put(16, &length(16));
    put(18, &4u32.to_be_bytes());
    put(22, component_id());
    // Framing layer
    put(38, &length(38));
    put(40, &2u32.to_be_bytes());
    put(44, SOURCE_NAME);
    put(108, &[priority]);
    put(111, &[sequence, if last { TERMINATED } else { 0 }]);
    put(113, &universe.number.to_be_bytes());
    // DMP layer: 513 values, of which the first is DMX's start code
    put(115, &length(115));
    put(117, &[0x02, 0xA1]);
    put(121, &1u16.to_be_bytes());
    put(123, &(UNIVERSE_SIZE as u16 + 1).to_be_bytes());
    put(DATA, &universe.data);
    packet
}

/// Reads a data packet, returning its sequence number and data. Anything else,
/// the end of a stream included, gives `None`.
pub fn decode(packet: &[u8]) -> Option<(u8, Universe)> {
    let (header, payload) = packet.split_at_checked(DATA)?;
    let is_dmx = header[..16] == PREAMBLE
        && header[18..22] == 4u32.to_be_bytes()
        && header[40..44] == 2u32.to_be_bytes()
        && header[117..119] == [0x02, 0xA1]
        && header[125] == 0
        && header[112] & TERMINATED == 0;
    if !is_dmx {
        return None;
    }
    let count = u16::from_be_bytes([header[123], header[124]]) as usize;
    let values = payload.get(..count.checked_sub(1)?)?;
    let mut data = [0; UNIVERSE_SIZE];
    data.get_mut(..values.len())?.copy_from_slice(values);
    let number = u16::from_be_bytes([header[113], header[114]]);
    Some((header[111], Universe { number, data }))
}
