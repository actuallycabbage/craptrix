//! The networks this computer is on.

use std::{io, net::Ipv4Addr};

use if_addrs::IfAddr;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Network {
    /// What the system calls it, such as `en0`.
    pub name: String,
    /// This computer's address on it.
    pub address: Ipv4Addr,
    /// Reaches everyone on it. Loopback has none.
    pub broadcast: Option<Ipv4Addr>,
}

impl Network {
    /// Whether this is what `interface = "..."` means: a name or an address.
    pub fn is(&self, interface: &str) -> bool {
        self.name == interface || self.address.to_string() == interface
    }
}

/// Every network that lights could be on, then loopback. Leaves out VPNs and
/// the like.
pub fn networks() -> io::Result<Vec<Network>> {
    let mut found: Vec<Network> = Vec::new();
    let mut local = Vec::new();
    for interface in if_addrs::get_if_addrs()? {
        let IfAddr::V4(v4) = &interface.addr else {
            continue;
        };
        let network = |broadcast| Network {
            name: interface.name.clone(),
            address: v4.ip,
            broadcast,
        };
        if interface.is_loopback() {
            local.push(network(None));
        } else if let Some(broadcast) = v4.broadcast
            && broadcast != v4.ip
        {
            found.push(network(Some(broadcast)));
        }
    }
    found.extend(local);
    Ok(found)
}
