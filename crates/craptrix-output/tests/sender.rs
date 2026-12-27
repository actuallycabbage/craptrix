//! Everything here stays on this computer.

use std::{
    net::{IpAddr, Ipv4Addr, UdpSocket},
    time::Duration,
};

use craptrix_core::{
    dmx::{UNIVERSE_SIZE, Universe},
    project::Protocol,
};
use craptrix_output::{
    artnet, sacn,
    sender::{Options, SendError, Sender, Target, To},
};

const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;

fn universe(number: u16) -> Universe {
    let mut data = [0; UNIVERSE_SIZE];
    for (i, slot) in data.iter_mut().enumerate() {
        *slot = (i % 251) as u8;
    }
    Universe { number, data }
}

fn node() -> UdpSocket {
    let node = UdpSocket::bind((HERE, 0)).unwrap();
    node.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    node
}

fn target(node: &UdpSocket) -> Target {
    Target {
        from: HERE,
        to: To::Address(node.local_addr().unwrap()),
    }
}

const OPTIONS: Options = Options { priority: 120 };

#[test]
fn artnet_frames_are_in_order() {
    let node = node();
    let mut sender = Sender::new(Protocol::ArtNet);
    sender.set_targets(&[target(&node)]).unwrap();
    let frame = [universe(0), universe(1)];
    let mut buffer = [0; 1024];
    // Far enough to see the sequence wrap past 255.
    for i in 0..300u32 {
        sender.send(&frame, OPTIONS).unwrap();
        let sequence = (i % 255 + 1) as u8;
        for expected in &frame {
            let length = node.recv(&mut buffer).unwrap();
            assert_eq!(
                artnet::decode_dmx(&buffer[..length]),
                Some((sequence, expected.clone()))
            );
        }
    }
}

#[test]
fn sacn_streams_have_an_end_and_sequences_outlast_a_new_target() {
    let (first, second) = (node(), node());
    let mut sender = Sender::new(Protocol::Sacn);
    sender.set_targets(&[target(&first)]).unwrap();
    let mut buffer = [0; 1024];
    for i in 1..=300u32 {
        sender.send(&[universe(7)], OPTIONS).unwrap();
        let length = first.recv(&mut buffer).unwrap();
        let want = Some((i as u8, universe(7)));
        assert_eq!(sacn::decode(&buffer[..length]), want);
        assert_eq!(buffer[108], 120, "priority");
    }
    // Everyone gets a copy.
    sender
        .set_targets(&[target(&first), target(&second)])
        .unwrap();
    sender.send(&[universe(7)], OPTIONS).unwrap();
    for node in [&first, &second] {
        let length = node.recv(&mut buffer).unwrap();
        assert_eq!(sacn::decode(&buffer[..length]).unwrap().0, 301u32 as u8);
    }
    sender.say_goodbye(&[universe(7)], OPTIONS);
    for _ in 0..3 {
        let length = second.recv(&mut buffer).unwrap();
        assert_eq!(buffer[112], 0x40);
        assert_eq!(sacn::decode(&buffer[..length]), None);
    }
}

#[test]
fn multicast_reaches_whoever_joined() {
    // The standard port, as that is part of what multicast means here. Kept to
    // the loopback network by the interface it is sent from.
    let Ok(node) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, sacn::PORT)) else {
        eprintln!("skipped: other sACN software is running");
        return;
    };
    node.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let number = 63_321;
    assert_eq!(sacn::multicast_group(1), Ipv4Addr::new(239, 255, 0, 1));
    assert_eq!(sacn::multicast_group(256), Ipv4Addr::new(239, 255, 1, 0));
    node.join_multicast_v4(&sacn::multicast_group(number), &HERE)
        .unwrap();
    let mut sender = Sender::new(Protocol::Sacn);
    let to = To::Multicast;
    sender.set_targets(&[Target { from: HERE, to }]).unwrap();
    sender.send(&[universe(number)], OPTIONS).unwrap();
    let mut buffer = [0; 1024];
    let length = node.recv(&mut buffer).unwrap();
    assert_eq!(sacn::decode(&buffer[..length]), Some((1, universe(number))));
}

#[test]
fn refuses_universes_that_do_not_exist() {
    for (protocol, number) in [
        (Protocol::ArtNet, 0x8000),
        (Protocol::Sacn, 0),
        (Protocol::Sacn, 64_000),
    ] {
        let mut sender = Sender::new(protocol);
        let target = Target::one(protocol, HERE, IpAddr::V4(HERE));
        sender.set_targets(&[target]).unwrap();
        let result = sender.send(&[universe(number)], OPTIONS);
        assert!(matches!(result, Err(SendError::NoSuchUniverse { .. })));
    }
}
