//! Finding the Art-Net devices on the network.

use std::{
    collections::BTreeMap,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

use crate::{
    artnet::{self, PollReply},
    network::Network,
    sender::SendError,
};

/// As the specification asks for.
const POLL_INTERVAL: Duration = Duration::from_millis(2500);
/// Devices have up to 3 seconds to reply.
const PATIENCE: Duration = Duration::from_millis(3500);
/// Three polls without a reply, as packets can get lost.
const FORGET_AFTER: Duration = Duration::from_secs(9);
/// A flood of packets mustn't hold up whoever is calling.
const MAX_PACKETS: usize = 1000;

/// Something that speaks Art-Net.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub address: Ipv4Addr,
    pub name: String,
    pub description: String,
    /// The Art-Net universes it puts out as DMX, by port.
    pub outputs: Vec<u16>,
}

struct Socket {
    socket: UdpSocket,
    /// Where to ask, if this isn't just for listening.
    ask: Option<SocketAddr>,
}

/// Asks around for as long as [`Self::update`] is called.
pub struct Discovery {
    port: u16,
    networks: Vec<Network>,
    sockets: Vec<Socket>,
    since: Option<Instant>,
    polled: Option<Instant>,
    /// By where it came from, as devices can be wrong about their address.
    heard: BTreeMap<(Ipv4Addr, u8), (Instant, PollReply)>,
    problem: Option<String>,
}

impl Default for Discovery {
    fn default() -> Self {
        Self::new(artnet::PORT)
    }
}

impl Discovery {
    /// Art-Net only ever uses the one port, but tests need their own.
    pub fn new(port: u16) -> Self {
        Self {
            port,
            networks: Vec::new(),
            sockets: Vec::new(),
            since: None,
            polled: None,
            heard: BTreeMap::new(),
            problem: None,
        }
    }

    /// Frees the port for others, until the next update.
    pub fn stop(&mut self) {
        if self.since.is_some() {
            *self = Self::new(self.port);
        }
    }

    /// Takes in replies, and asks again if it is time to. Never waits.
    pub fn update(&mut self, networks: &[Network]) {
        let now = Instant::now();
        self.since.get_or_insert(now);
        if self.networks != networks {
            self.networks = networks.to_vec();
            self.sockets.clear();
            self.polled = None;
        }
        if self.polled.is_none_or(|last| now - last >= POLL_INTERVAL) {
            self.polled = Some(now);
            self.problem = None;
            if self.sockets.is_empty() {
                self.open();
            }
            self.ask();
        }
        self.listen(now);
        self.heard.retain(|_, (last, _)| now - *last < FORGET_AFTER);
    }

    fn open(&mut self) {
        let mut add = |socket: UdpSocket, ask| {
            let ready = socket
                .set_nonblocking(true)
                .and_then(|()| socket.set_broadcast(true));
            if ready.is_ok() {
                self.sockets.push(Socket { socket, ask });
            }
        };
        for network in &self.networks {
            let address = network.address;
            let Some(broadcast) = network.broadcast else {
                // Software on this computer, which would have the port itself.
                if let Ok(socket) = UdpSocket::bind((address, 0)) {
                    add(socket, Some((address, self.port).into()));
                }
                continue;
            };
            let ask = Some((broadcast, self.port).into());
            // Replies come to the standard port. We don't insist on it, or we
            // would take the packets of whoever has it already.
            match UdpSocket::bind((address, self.port)) {
                Ok(socket) => add(socket, ask),
                Err(e) => {
                    if e.kind() == io::ErrorKind::AddrInUse {
                        self.problem = Some(
                            "Other software here is using Art-Net's port, so some nodes may \
                             not show up."
                                .into(),
                        );
                    }
                    // Some reply to wherever they were asked from.
                    if let Ok(socket) = UdpSocket::bind((address, 0)) {
                        add(socket, ask);
                    }
                }
            }
            // Before Art-Net 4, replies went to everyone. If this fails, it is
            // for the reason above, or as two connections lead to one network.
            if let Ok(socket) = UdpSocket::bind((broadcast, self.port)) {
                add(socket, None);
            }
        }
    }

    fn ask(&mut self) {
        let mut failed = false;
        for Socket { socket, ask } in &self.sockets {
            let Some(to) = *ask else {
                continue;
            };
            if let Err(source) = socket.send_to(&artnet::encode_poll(), to)
                // Nothing on this computer is listening, which is fine.
                && !to.ip().is_loopback()
            {
                self.problem = Some(SendError::Send { to, source }.to_string());
                failed = true;
            }
        }
        if failed {
            // Try with new ones next time.
            self.sockets.clear();
        }
    }

    fn listen(&mut self, now: Instant) {
        let mut packet = [0; 2048];
        for Socket { socket, .. } in &self.sockets {
            for _ in 0..MAX_PACKETS {
                let (length, from) = match socket.recv_from(&mut packet) {
                    Ok(received) => received,
                    // What an earlier packet ran into, not the end.
                    Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => continue,
                    Err(_) => break,
                };
                if let IpAddr::V4(from) = from.ip()
                    && let Some(reply) = artnet::decode_poll_reply(&packet[..length])
                {
                    self.heard.insert((from, reply.index), (now, reply));
                }
            }
        }
    }

    /// Everything that has answered lately, by address.
    pub fn devices(&self) -> Vec<Device> {
        let mut devices: Vec<Device> = Vec::new();
        for ((address, _), (_, reply)) in &self.heard {
            match devices.last_mut().filter(|d| d.address == *address) {
                Some(device) => device.outputs.extend(&reply.outputs),
                None => devices.push(Device {
                    address: *address,
                    name: reply.name.clone(),
                    description: reply.description.clone(),
                    outputs: reply.outputs.clone(),
                }),
            }
        }
        devices
    }

    /// Whether there is anything at an address, or `None` if it is too early to
    /// say.
    pub fn answers(&self, address: IpAddr) -> Option<bool> {
        let mut heard = self.heard.keys();
        if heard.any(|(a, _)| IpAddr::V4(*a) == address) {
            return Some(true);
        }
        self.is_settled().then_some(false)
    }

    /// Whether everyone has had time to answer.
    pub fn is_settled(&self) -> bool {
        self.since.is_some_and(|since| since.elapsed() >= PATIENCE)
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }
}
