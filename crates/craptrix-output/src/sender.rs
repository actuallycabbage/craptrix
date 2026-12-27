//! Sending universes to one receiver, or to everyone who is interested.

use std::{
    collections::HashMap,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
};

use craptrix_core::{dmx::Universe, project::Protocol};
use socket2::SockRef;

use crate::{artnet, network::Network, sacn};

/// Receivers can miss a packet, so the end of a stream is said this often.
const GOODBYES: usize = 3;

#[derive(Debug, thiserror::Error)]
pub enum SendError {
    #[error("{} has no universe {number}", protocol.name())]
    NoSuchUniverse { protocol: Protocol, number: u16 },
    #[error("could not send from {from}: {source}")]
    Open { from: Ipv4Addr, source: io::Error },
    #[error("could not send to {to}: {source}{}", hint(source))]
    Send { to: SocketAddr, source: io::Error },
}

/// macOS reports a missing permission as if the receiver weren't there.
fn hint(error: &io::Error) -> &'static str {
    if cfg!(target_os = "macos") && error.kind() == io::ErrorKind::HostUnreachable {
        ". If the network is up, macOS may be blocking it. Allow Craptrix under System Settings > \
         Privacy & Security > Local Network"
    } else {
        ""
    }
}

/// The standard port.
pub fn port(protocol: Protocol) -> u16 {
    match protocol {
        Protocol::ArtNet => artnet::PORT,
        Protocol::Sacn => sacn::PORT,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    Address(SocketAddr),
    /// Each sACN universe has a group of its own that receivers join.
    Multicast,
}

/// One way out. Several get a copy each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    /// The local address to send from, or `UNSPECIFIED` for the OS to choose.
    pub from: Ipv4Addr,
    pub to: To,
}

impl Target {
    pub fn one(protocol: Protocol, from: Ipv4Addr, address: IpAddr) -> Self {
        Self {
            from,
            to: To::Address((address, port(protocol)).into()),
        }
    }

    /// Reaches everyone on `networks`, and other software on this computer.
    pub fn everyone(protocol: Protocol, networks: &[Network]) -> Vec<Self> {
        let port = port(protocol);
        let network = |n: &Network| {
            let to = match (protocol, n.broadcast) {
                // Multicast doesn't reliably reach this computer itself, and
                // neither does broadcast, but this does.
                (_, None) => To::Address((n.address, port).into()),
                (Protocol::Sacn, _) => To::Multicast,
                (Protocol::ArtNet, Some(broadcast)) => To::Address((broadcast, port).into()),
            };
            Target {
                from: n.address,
                to,
            }
        };
        // Two connections can lead to the same network, such as cable and
        // Wi-Fi, and then everything would arrive twice.
        let is_new = |(i, n): &(usize, &Network)| {
            let mut before = networks[..*i].iter();
            n.broadcast.is_none() || before.all(|b| b.broadcast != n.broadcast)
        };
        let networks = networks.iter().enumerate().filter(is_new);
        networks.map(|(_, n)| network(n)).collect()
    }
}

/// How to send a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Options {
    /// Of sACN, where the highest wins.
    pub priority: u8,
}

pub struct Sender {
    protocol: Protocol,
    routes: Vec<(Target, UdpSocket)>,
    sequences: HashMap<u16, u8>,
}

impl Sender {
    pub fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            routes: Vec::new(),
            sequences: HashMap::new(),
        }
    }

    /// Changes where to send to. Sequence numbers carry on, as receivers may
    /// ignore packets that seem to jump back in time.
    pub fn set_targets(&mut self, targets: &[Target]) -> Result<(), SendError> {
        let open = |target: &Target| {
            let from = target.from;
            // The source port is arbitrary, so that other software on this
            // machine can keep the standard one.
            let open = || {
                let socket = UdpSocket::bind((from, 0))?;
                socket.set_broadcast(true)?;
                if target.to == To::Multicast {
                    SockRef::from(&socket).set_multicast_if_v4(&from)?;
                }
                Ok(socket)
            };
            match open() {
                Ok(socket) => Ok((*target, socket)),
                Err(source) => Err(SendError::Open { from, source }),
            }
        };
        self.routes = targets.iter().map(open).collect::<Result<_, _>>()?;
        Ok(())
    }

    /// Sends one frame. Call this at a steady rate even when nothing changes:
    /// receivers treat silence as a lost controller.
    ///
    /// With several targets, some may well be networks without any lights, so
    /// it is only a failure if none of the ones outside this computer works.
    pub fn send(&mut self, universes: &[Universe], options: Options) -> Result<(), SendError> {
        self.send_all(universes, options, false)
    }

    /// Tells receivers that nothing more is coming, where there is a way to.
    pub fn say_goodbye(&mut self, universes: &[Universe], options: Options) {
        if self.protocol == Protocol::Sacn {
            for _ in 0..GOODBYES {
                let _ = self.send_all(universes, options, true);
            }
        }
    }

    fn send_all(
        &mut self,
        universes: &[Universe],
        options: Options,
        last: bool,
    ) -> Result<(), SendError> {
        let known = self.protocol.universes();
        if let Some(bad) = universes.iter().find(|u| !known.contains(&u.number)) {
            return Err(SendError::NoSuchUniverse {
                protocol: self.protocol,
                number: bad.number,
            });
        }
        let mut result = Ok(());
        for universe in universes {
            let sequence = self.sequences.entry(universe.number).or_insert(0);
            let (artnet, sacn);
            let packet: &[u8] = match self.protocol {
                Protocol::ArtNet => {
                    // Wraps from 255 to 1, because 0 means "unordered".
                    *sequence = *sequence % 255 + 1;
                    artnet = artnet::encode_dmx(universe, *sequence);
                    &artnet
                }
                Protocol::Sacn => {
                    *sequence = sequence.wrapping_add(1);
                    sacn = sacn::encode(universe, *sequence, options.priority, last);
                    &sacn
                }
            };
            let sent = self.routes.iter();
            let sent = sent.map(|route| transmit(route, Some(universe.number), packet));
            // One lost universe is no reason to hold back the rest.
            result = result.and(check(sent));
        }
        result
    }
}

/// Whether it worked, for one route.
struct Sent {
    is_local: bool,
    result: Result<(), SendError>,
}

fn transmit((target, socket): &(Target, UdpSocket), universe: Option<u16>, packet: &[u8]) -> Sent {
    let to = match target.to {
        To::Address(address) => address,
        To::Multicast => {
            let group = sacn::multicast_group(universe.unwrap_or_default());
            (group, sacn::PORT).into()
        }
    };
    let result = socket.send_to(packet, to);
    Sent {
        is_local: to.ip().is_loopback(),
        result: result
            .map(drop)
            .map_err(|source| SendError::Send { to, source }),
    }
}

fn check(sent: impl Iterator<Item = Sent>) -> Result<(), SendError> {
    let (local, away): (Vec<Sent>, Vec<Sent>) = sent.partition(|s| s.is_local);
    let sent = if away.is_empty() { local } else { away };
    if sent.iter().any(|s| s.result.is_ok()) {
        return Ok(());
    }
    sent.into_iter().next().map_or(Ok(()), |s| s.result)
}
