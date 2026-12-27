//! A stand-in for real lights: draws incoming Art-Net and sACN in the terminal.

use std::{
    collections::BTreeMap,
    io::{self, Write, stdout},
    net::{Ipv4Addr, UdpSocket},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use craptrix_core::{dmx::UNIVERSE_SIZE, image::linear_to_srgb, patch::Patch, project::Protocol};
use craptrix_output::{artnet, sacn, sender::port};
use glam::{Vec2, Vec3};

const REDRAW: Duration = Duration::from_millis(50);
const PIXELS_PER_LINE: usize = 60;
const HOME: &str = "\x1b[H";
const CLEAR_LINE: &str = "\x1b[K";
const CLEAR_BELOW: &str = "\x1b[J";
const RESET: &str = "\x1b[0m";

/// The universes of each protocol, as last heard.
type Heard = BTreeMap<Protocol, BTreeMap<u16, [u8; UNIVERSE_SIZE]>>;

/// Opens the standard port. `groups` are the sACN universes to ask for.
fn open(listen: Ipv4Addr, protocol: Protocol, groups: &[u16]) -> io::Result<UdpSocket> {
    // Broadcast and multicast only arrive if we listen on every address.
    let bind = match listen.is_loopback() {
        true => listen,
        false => Ipv4Addr::UNSPECIFIED,
    };
    let socket = UdpSocket::bind((bind, port(protocol)))?;
    if protocol == Protocol::Sacn && !listen.is_loopback() {
        for universe in groups {
            socket.join_multicast_v4(&sacn::multicast_group(*universe), &listen)?;
        }
    }
    Ok(socket)
}

/// Listens until interrupted. With a patch, draws its fixtures in place, up to
/// `width` characters across. Without one, shows channels as raw RGB.
pub fn run(listen: Ipv4Addr, patch: Option<&Patch>, width: usize) -> Result<()> {
    let outputs = patch.map_or(&[][..], |p| &p.outputs);
    let sacn = outputs
        .iter()
        .filter(|o| o.route.protocol == Protocol::Sacn);
    let mut groups: Vec<u16> = sacn
        .flat_map(|o| o.feeds.iter().map(|f| f.sent_as))
        .collect();
    groups.sort_unstable();
    groups.dedup();

    // Answer when asked who is there, as any node would.
    let artnet = outputs
        .iter()
        .filter(|o| o.route.protocol == Protocol::ArtNet);
    let mut numbers: Vec<u16> = artnet
        .flat_map(|o| o.feeds.iter().map(|f| f.sent_as))
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    let replies = artnet::encode_poll_replies(listen, "monitor", "Craptrix monitor", &numbers);

    let (sender, received) = mpsc::channel();
    let mut listening = Vec::new();
    for protocol in Protocol::ALL {
        let socket = match open(listen, protocol, &groups) {
            Ok(socket) => socket,
            Err(e) => {
                eprintln!(
                    "Not listening for {}, as other software may be: {e}",
                    protocol.name()
                );
                continue;
            }
        };
        listening.push(protocol.name());
        let sender = sender.clone();
        let replies = replies.clone();
        thread::spawn(move || {
            let mut packet = [0; 2048];
            while let Ok((length, from)) = socket.recv_from(&mut packet) {
                if protocol == Protocol::ArtNet && artnet::is_poll(&packet[..length]) {
                    for reply in &replies {
                        let _ = socket.send_to(reply, from);
                    }
                    continue;
                }
                let decoded = match protocol {
                    Protocol::ArtNet => artnet::decode_dmx(&packet[..length]),
                    Protocol::Sacn => sacn::decode(&packet[..length]),
                };
                if let Some((_, universe)) = decoded
                    && sender.send((protocol, universe)).is_err()
                {
                    return;
                }
            }
        });
    }
    drop(sender);
    anyhow::ensure!(!listening.is_empty(), "there is nothing to listen on");
    println!(
        "Listening for {} on {listen}. Ctrl-C to stop.",
        listening.join(" and ")
    );

    let mut heard = Heard::new();
    let mut packets = 0u32;
    let mut rate = 0.0;
    let mut drawn = Instant::now();
    let mut counted = Instant::now();
    loop {
        match received.recv_timeout(REDRAW) {
            Ok((protocol, universe)) => {
                let universes = heard.entry(protocol).or_default();
                universes.insert(universe.number, universe.data);
                packets += 1;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => anyhow::bail!("the network went away"),
        }
        let elapsed = counted.elapsed();
        if elapsed >= Duration::from_secs(1) {
            rate = packets as f64 / elapsed.as_secs_f64();
            packets = 0;
            counted = Instant::now();
        }
        if drawn.elapsed() >= REDRAW && !heard.is_empty() {
            // Redrawing over the top, rather than clearing first, avoids flicker.
            let mut screen = format!(
                "{HOME}{} universes, {rate:.0} packets/s{CLEAR_LINE}\n",
                heard.values().map(BTreeMap::len).sum::<usize>()
            );
            match patch {
                Some(patch) => draw_patch(&mut screen, patch, &heard, width),
                None => draw_channels(&mut screen, &heard),
            }
            screen += CLEAR_BELOW;
            let mut out = stdout().lock();
            out.write_all(screen.as_bytes())?;
            out.flush()?;
            drawn = Instant::now();
        }
    }
}

fn draw_channels(screen: &mut String, heard: &Heard) {
    let all = heard.iter();
    let all = all.flat_map(|(protocol, universes)| universes.iter().map(move |u| (protocol, u)));
    for (protocol, (number, data)) in all {
        *screen += &format!("{} universe {number}{CLEAR_LINE}\n", protocol.name());
        let used = data.iter().rposition(|v| *v != 0).map_or(1, |i| i / 3 + 1);
        let shown = (used * 3).min(UNIVERSE_SIZE);
        for line in data[..shown].chunks(PIXELS_PER_LINE * 3) {
            for [r, g, b] in line.as_chunks::<3>().0 {
                *screen += &format!("\x1b[48;2;{r};{g};{b}m ");
            }
            *screen += &format!("{RESET}{CLEAR_LINE}\n");
        }
    }
}

/// Draws a front view. Each character is two square dots, one above the other.
fn draw_patch(screen: &mut String, patch: &Patch, heard: &Heard, width: usize) {
    let mut light = vec![Vec3::ZERO; patch.pixels.len()];
    let mut universes = BTreeMap::new();
    for output in &patch.outputs {
        if let Some(heard) = heard.get(&output.route.protocol) {
            output.restore(heard, &mut universes);
        }
    }
    patch.unpack(&universes, &mut light);
    let spots: Vec<Vec2> = patch
        .pixels
        .iter()
        .map(|p| Vec2::new(p.center.x, -p.center.z))
        .collect();
    let Some(first) = spots.first() else {
        return;
    };
    let (min, max) = spots
        .iter()
        .fold((*first, *first), |(lo, hi), p| (lo.min(*p), hi.max(*p)));
    // Tall rigs are limited by height, so that they stay on the screen.
    let limit = Vec2::new(width as f32 - 1.0, width as f32 - 1.0);
    let scale = (limit / (max - min).max(Vec2::splat(1e-3))).min_element();
    let columns = ((max.x - min.x) * scale).round() as usize + 1;
    let rows = ((max.y - min.y) * scale).round() as usize + 1;

    // The average of the lit dots that share a place, if there are any.
    let mut dots = vec![(Vec3::ZERO, 0u32); columns * rows];
    for (spot, color) in spots.iter().zip(&light) {
        let at = ((*spot - min) * scale).round();
        let dot = &mut dots[at.y as usize * columns + at.x as usize];
        dot.0 += *color;
        dot.1 += 1;
    }
    let shown = |x: usize, y: usize| {
        let (sum, count) = dots.get(y * columns + x).copied().filter(|d| d.1 > 0)?;
        let rgb = (sum / count as f32).to_array();
        Some(rgb.map(|v| (linear_to_srgb(v.min(1.0)) * 255.0).round() as u8))
    };
    for y in (0..rows).step_by(2) {
        for x in 0..columns {
            let color = |layer: u8, [r, g, b]: [u8; 3]| format!("\x1b[{layer};2;{r};{g};{b}m");
            *screen += &match (shown(x, y), shown(x, y + 1)) {
                (None, None) => " ".to_owned(),
                (Some(top), None) => format!("{}▀{RESET}", color(38, top)),
                (None, Some(bottom)) => format!("{}▄{RESET}", color(38, bottom)),
                (Some(top), Some(bottom)) => {
                    format!("{}{}▀{RESET}", color(38, top), color(48, bottom))
                }
            };
        }
        *screen += &format!("{CLEAR_LINE}\n");
    }
}
