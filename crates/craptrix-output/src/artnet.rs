//! Art-Net 4 packets: ArtDmx data, and ArtPoll with its replies.

use std::{net::Ipv4Addr, ops::Range};

use craptrix_core::{
    dmx::{UNIVERSE_SIZE, Universe},
    project::Protocol,
};

pub const PORT: u16 = 6454;

const ID: &[u8; 8] = b"Art-Net\0";
const PROTOCOL_VERSION: u8 = 14;
const OP_POLL: u16 = 0x2000;
const OP_POLL_REPLY: u16 = 0x2100;
const OP_DMX: u16 = 0x5000;
const DMX_HEADER: usize = 18;
pub const DMX_PACKET_SIZE: usize = DMX_HEADER + UNIVERSE_SIZE;

// Parts of ArtPollReply.
pub const REPLY_SIZE: usize = 239;
const SHORTEST_REPLY: usize = 207;
const REPLY_PORTS: usize = 4;
const SHORT_NAME: Range<usize> = 26..44;
const LONG_NAME: Range<usize> = 44..108;
const PORT_TYPES: usize = 174;
const SW_OUT: usize = 190;
const BIND_INDEX: usize = 211;
const IS_OUTPUT: u8 = 1 << 7;

/// `sequence` is 1 to 255, or 0 to tell receivers not to check packet order.
pub fn encode_dmx(universe: &Universe, sequence: u8) -> [u8; DMX_PACKET_SIZE] {
    let mut packet = [0; DMX_PACKET_SIZE];
    packet[..8].copy_from_slice(ID);
    packet[8..10].copy_from_slice(&OP_DMX.to_le_bytes());
    packet[11] = PROTOCOL_VERSION;
    packet[12] = sequence;
    // 13 is the physical input port, which is informational only.
    packet[14..16].copy_from_slice(&universe.number.to_le_bytes());
    packet[16..18].copy_from_slice(&(UNIVERSE_SIZE as u16).to_be_bytes());
    packet[DMX_HEADER..].copy_from_slice(&universe.data);
    packet
}

/// Reads an ArtDmx packet, returning its sequence number and data. Anything
/// else, including other Art-Net packets, gives `None`.
pub fn decode_dmx(packet: &[u8]) -> Option<(u8, Universe)> {
    let (header, payload) = packet.split_at_checked(DMX_HEADER)?;
    if &header[..8] != ID || header[8..10] != OP_DMX.to_le_bytes() {
        return None;
    }
    let length = u16::from_be_bytes([header[16], header[17]]) as usize;
    let values = payload.get(..length)?;
    let mut data = [0; UNIVERSE_SIZE];
    data.get_mut(..length)?.copy_from_slice(values);
    let number = u16::from_le_bytes([header[14], header[15]]) & Protocol::ArtNet.universes().end();
    Some((header[12], Universe { number, data }))
}

/// Asks every device on the network to introduce itself.
pub fn encode_poll() -> [u8; 14] {
    let mut packet = [0; 14];
    packet[..8].copy_from_slice(ID);
    packet[8..10].copy_from_slice(&OP_POLL.to_le_bytes());
    packet[11] = PROTOCOL_VERSION;
    // 12 has flags, none of which we want: no diagnostics, and no replies
    // that weren't asked for.
    packet
}

pub fn is_poll(packet: &[u8]) -> bool {
    packet.len() >= 14 && &packet[..8] == ID && packet[8..10] == OP_POLL.to_le_bytes()
}

/// What a device says about itself. One with more than four ports, or with
/// ports far apart, sends several of these.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PollReply {
    pub address: Ipv4Addr,
    pub name: String,
    pub description: String,
    /// The Art-Net universes that it puts out as DMX.
    pub outputs: Vec<u16>,
    /// Tells the replies of one device apart.
    pub index: u8,
}

pub fn decode_poll_reply(packet: &[u8]) -> Option<PollReply> {
    // Whatever comes after this was added over the years.
    if packet.len() < SHORTEST_REPLY
        || &packet[..8] != ID
        || packet[8..10] != OP_POLL_REPLY.to_le_bytes()
    {
        return None;
    }
    let base = u16::from(packet[18] & 0x7f) << 8 | u16::from(packet[19] & 0xf) << 4;
    let outputs = (0..REPLY_PORTS)
        .filter(|port| packet[PORT_TYPES + port] & IS_OUTPUT != 0)
        .map(|port| base | u16::from(packet[SW_OUT + port] & 0xf));
    Some(PollReply {
        address: Ipv4Addr::new(packet[10], packet[11], packet[12], packet[13]),
        name: text(&packet[SHORT_NAME]),
        description: text(&packet[LONG_NAME]),
        outputs: outputs.collect(),
        index: packet.get(BIND_INDEX).copied().unwrap_or(0),
    })
}

/// Introduces a device with any number of outputs.
pub fn encode_poll_replies(
    address: Ipv4Addr,
    name: &str,
    description: &str,
    outputs: &[u16],
) -> Vec<[u8; REPLY_SIZE]> {
    // The ports of one reply only differ in the last four bits.
    let mut groups: Vec<&[u16]> = outputs
        .chunk_by(|a, b| a >> 4 == b >> 4)
        .flat_map(|same| same.chunks(REPLY_PORTS))
        .collect();
    if groups.is_empty() {
        groups.push(&[]);
    }
    let reply = |(n, ports): (usize, &[u16])| {
        let mut packet = [0; REPLY_SIZE];
        packet[..8].copy_from_slice(ID);
        packet[8..10].copy_from_slice(&OP_POLL_REPLY.to_le_bytes());
        packet[10..14].copy_from_slice(&address.octets());
        packet[14..16].copy_from_slice(&PORT.to_le_bytes());
        // Cut to leave a zero at the end.
        for (field, text) in [(SHORT_NAME, name), (LONG_NAME, description)] {
            let field = &mut packet[field];
            let room = field.len() - 1;
            for (to, from) in field[..room].iter_mut().zip(text.bytes()) {
                *to = from;
            }
        }
        packet[173] = ports.len() as u8;
        for (i, port) in ports.iter().enumerate() {
            packet[18] = (port >> 8) as u8 & 0x7f;
            packet[19] = (port >> 4) as u8 & 0xf;
            packet[PORT_TYPES + i] = IS_OUTPUT;
            packet[SW_OUT + i] = *port as u8 & 0xf;
        }
        packet[207..211].copy_from_slice(&address.octets());
        packet[BIND_INDEX] = u8::try_from(n + 1).unwrap_or(u8::MAX);
        packet[212] = 1 << 3; // Knows all 32,768 universes.
        packet
    };
    groups.into_iter().enumerate().map(reply).collect()
}

/// Names come from the network, so they could be anything.
fn text(field: &[u8]) -> String {
    let end = field.iter().position(|b| *b == 0).unwrap_or(field.len());
    let text = String::from_utf8_lossy(&field[..end]);
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    text.trim().to_owned()
}
