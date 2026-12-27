//! The output side of the frame loop: whatever is newest, sent on time.

use std::{
    collections::HashMap,
    net::Ipv4Addr,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use craptrix_core::{
    dmx::{UNIVERSE_SIZE, Universe},
    patch::{Output, Patch, Route},
};
use craptrix_output::{
    network::{Network, networks},
    sender::{Options, Sender, Target},
};

use crate::{
    clock::{Ticker, make_thread_realtime},
    engine::{Shared, lock},
};

const NETWORK_CHECK: Duration = Duration::from_secs(2);
const REOPEN_INTERVAL: Duration = Duration::from_secs(1);
/// Nodes hold the last thing they hear, and UDP can lose packets.
const FAREWELLS: u32 = 3;

/// One moment of output, and the patch it was made with.
#[derive(Clone)]
pub struct Frame {
    pub patch: Arc<Patch>,
    /// What was sampled for each of the patch's pixels, in linear light.
    pub colors: Arc<Vec<[f32; 4]>>,
    /// Matches `patch.outputs`.
    pub universes: Vec<Vec<Universe>>,
}

impl Frame {
    pub fn new(patch: &Arc<Patch>, colors: Vec<[f32; 4]>) -> Self {
        let packed = patch.pack(&colors);
        Self {
            universes: patch.select(&packed),
            colors: Arc::new(colors),
            patch: patch.clone(),
        }
    }

    pub fn black(patch: &Arc<Patch>) -> Self {
        Self::new(patch, vec![[0.0; 4]; patch.pixels.len()])
    }
}

pub fn run(shared: &Shared, mut ticker: Ticker, period: Duration, finished: &AtomicBool) {
    make_thread_realtime(period);
    let mut links = Links::default();
    while !finished.load(Ordering::Relaxed) {
        ticker.wait();
        let frame = lock(&shared.frame).clone();
        // Networks come and go, so note any problems and keep trying.
        let problem = links.send(&frame);
        *lock(&shared.problem) = problem;
        shared.sent.fetch_add(1, Ordering::Relaxed);
    }
    let black = Frame::black(&lock(&shared.frame).patch);
    for _ in 0..FAREWELLS {
        ticker.wait();
        links.send(&black);
    }
    links.say_goodbye(&black);
}

/// Everything open, kept across patches so that sequence numbers carry on: a
/// node may ignore packets that seem to jump back in time.
#[derive(Default)]
struct Links {
    open: HashMap<Route, Link>,
    patch: Option<Arc<Patch>>,
    networks: Vec<Network>,
    networks_checked: Option<Instant>,
}

struct Link {
    sender: Sender,
    options: Options,
    targets: Vec<Target>,
    /// Why the targets couldn't be opened, and when to try again.
    broken: Option<(String, Instant)>,
    /// Blackouts for universes that have left the patch, and how many to send.
    retired: Vec<Universe>,
    farewells: u32,
}

fn active(patch: &Patch) -> impl Iterator<Item = (usize, &Output)> {
    let outputs = patch.outputs.iter().enumerate();
    outputs.filter(|(_, output)| output.enabled)
}

impl Links {
    fn send(&mut self, frame: &Frame) -> Option<String> {
        if !self
            .patch
            .as_ref()
            .is_some_and(|p| Arc::ptr_eq(p, &frame.patch))
        {
            self.repatch(&frame.patch);
        }
        // Cables get plugged in, and addresses change.
        if self
            .networks_checked
            .is_none_or(|at| at.elapsed() >= NETWORK_CHECK)
        {
            self.networks = networks().unwrap_or_default();
            self.networks_checked = Some(Instant::now());
        }
        let mut problems = Vec::new();
        for (i, output) in active(&frame.patch) {
            let link = self
                .open
                .entry(output.route.clone())
                .or_insert_with(|| Link::new(output));
            link.options = options(output);
            if let Err(e) = link.send(&output.route, &self.networks, &frame.universes[i]) {
                problems.push(format!("{}: {e}", output.name));
            }
        }
        for link in self.open.values_mut().filter(|link| link.farewells > 0) {
            link.farewells -= 1;
            let options = link.options;
            let _ = link.sender.send(&link.retired, options);
            if link.farewells == 0 {
                link.sender.say_goodbye(&link.retired, options);
                link.retired.clear();
            }
        }
        (!problems.is_empty()).then(|| problems.join("; "))
    }

    fn repatch(&mut self, patch: &Arc<Patch>) {
        // A blackout must not reach anyone who still gets that universe.
        let in_use = |route: &Route, number: u16| {
            active(patch).any(|(_, o)| o.route.overlaps(route) && o.uses(number))
        };
        // Anything still being retired may have come back into use.
        for (route, link) in &mut self.open {
            link.retired.retain(|u| !in_use(route, u.number));
        }
        if let Some(old) = self.patch.replace(patch.clone()) {
            for (_, output) in active(&old) {
                let Some(link) = self.open.get_mut(&output.route) else {
                    continue;
                };
                for number in output.feeds.iter().map(|f| f.sent_as) {
                    let is_noted = link.retired.iter().any(|u| u.number == number);
                    if !is_noted && !in_use(&output.route, number) {
                        link.retired.push(Universe {
                            number,
                            data: [0; UNIVERSE_SIZE],
                        });
                        link.farewells = FAREWELLS;
                    }
                }
            }
        }
    }

    /// The end of the show.
    fn say_goodbye(&mut self, frame: &Frame) {
        for (i, output) in active(&frame.patch) {
            if let Some(link) = self.open.get_mut(&output.route) {
                let options = link.options;
                link.sender.say_goodbye(&frame.universes[i], options);
            }
        }
    }
}

fn options(output: &Output) -> Options {
    Options {
        priority: output.priority,
    }
}

/// Where to send for a route, given the networks there are right now.
fn targets(route: &Route, networks: &[Network]) -> Result<Vec<Target>, String> {
    let chosen = match &route.interface {
        None => None,
        Some(name) => {
            let found = networks.iter().find(|n| n.is(name));
            Some(found.ok_or_else(|| format!("this computer has no network {name:?} right now"))?)
        }
    };
    if let Some(address) = route.address {
        let from = chosen.map_or(Ipv4Addr::UNSPECIFIED, |n| n.address);
        return Ok(vec![Target::one(route.protocol, from, address)]);
    }
    // Always including this computer, for visualisers and `monitor`.
    let wanted: Vec<Network> = networks
        .iter()
        .filter(|n| n.broadcast.is_none() || chosen.is_none_or(|chosen| chosen == *n))
        .cloned()
        .collect();
    Ok(Target::everyone(route.protocol, &wanted))
}

impl Link {
    fn new(output: &Output) -> Self {
        Self {
            sender: Sender::new(output.route.protocol),
            options: options(output),
            targets: Vec::new(),
            broken: None,
            retired: Vec::new(),
            farewells: 0,
        }
    }

    fn send(
        &mut self,
        route: &Route,
        networks: &[Network],
        universes: &[Universe],
    ) -> Result<(), String> {
        let targets = targets(route, networks)?;
        let retry = self
            .broken
            .as_ref()
            .is_some_and(|(_, at)| Instant::now() >= *at);
        if targets != self.targets || retry {
            let opened = self.sender.set_targets(&targets);
            self.targets = targets;
            self.broken = opened
                .err()
                .map(|e| (e.to_string(), Instant::now() + REOPEN_INTERVAL));
        }
        if let Some((problem, _)) = &self.broken {
            return Err(problem.clone());
        }
        self.sender
            .send(universes, self.options)
            .map_err(|e| e.to_string())?;
        let is_alone = networks.iter().all(|n| n.broadcast.is_none());
        if route.address.is_none() && route.interface.is_none() && is_alone {
            return Err("not on a network, so only this computer gets it".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use craptrix_core::project::Protocol;
    use craptrix_output::sender::To;

    use super::*;

    fn network(name: &str, address: [u8; 4], broadcast: Option<[u8; 4]>) -> Network {
        Network {
            name: name.into(),
            address: address.into(),
            broadcast: broadcast.map(Ipv4Addr::from),
        }
    }

    #[test]
    fn finds_its_way_out() {
        let networks = [
            network("en0", [192, 168, 1, 50], Some([192, 168, 1, 255])),
            network("en6", [192, 168, 1, 68], Some([192, 168, 1, 255])),
            network("en7", [2, 0, 0, 5], Some([2, 255, 255, 255])),
            network("lo0", [127, 0, 0, 1], None),
        ];
        let go = |protocol, address: Option<&str>, interface: Option<&str>| {
            let route = Route {
                protocol,
                address: address.map(|a| a.parse().unwrap()),
                interface: interface.map(str::to_owned),
            };
            let targets = targets(&route, &networks)?;
            let text = |t: Target| match t.to {
                To::Multicast => format!("{} multicast", t.from),
                To::Address(to) => format!("{} {to}", t.from),
            };
            Ok::<_, String>(targets.into_iter().map(text).collect::<Vec<_>>())
        };
        use Protocol::{ArtNet, Sacn};
        // Once per network, though two connections lead to the first.
        assert_eq!(
            go(ArtNet, None, None).unwrap(),
            [
                "192.168.1.50 192.168.1.255:6454",
                "2.0.0.5 2.255.255.255:6454",
                "127.0.0.1 127.0.0.1:6454"
            ]
        );
        assert_eq!(
            go(Sacn, None, None).unwrap(),
            [
                "192.168.1.50 multicast",
                "2.0.0.5 multicast",
                "127.0.0.1 127.0.0.1:5568"
            ]
        );
        assert_eq!(
            go(Sacn, None, Some("en6")).unwrap(),
            ["192.168.1.68 multicast", "127.0.0.1 127.0.0.1:5568"]
        );
        assert_eq!(
            go(Sacn, Some("2.0.0.9"), None).unwrap(),
            ["0.0.0.0 2.0.0.9:5568"]
        );
        assert_eq!(
            go(ArtNet, Some("2.0.0.9"), Some("2.0.0.5")).unwrap(),
            ["2.0.0.5 2.0.0.9:6454"]
        );
        assert!(go(ArtNet, None, Some("en9")).is_err());
    }
}
