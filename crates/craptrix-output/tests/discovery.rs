//! Everything here stays on this computer.

use std::{
    net::{Ipv4Addr, UdpSocket},
    thread,
    time::{Duration, Instant},
};

use artnet_protocol::{ArtCommand, PollReply as Independent};
use craptrix_output::{
    artnet::{decode_poll_reply, encode_poll, encode_poll_replies, is_poll},
    discovery::{Device, Discovery},
    network::Network,
};

const HERE: Ipv4Addr = Ipv4Addr::LOCALHOST;

#[test]
fn poll_matches_an_independent_implementation() {
    let packet = encode_poll();
    let ArtCommand::Poll(poll) = ArtCommand::from_buffer(&packet).unwrap() else {
        panic!("not parsed as ArtPoll");
    };
    assert_eq!(poll.version, [0, 14]);
    assert!(is_poll(&packet));
    assert!(!is_poll(&packet[..13]) && !is_poll(b"Art-Net\0\x00\x21\x00\x0e\x00\x00"));
}

#[test]
fn reads_replies_of_an_independent_implementation() {
    let mut reply = Independent {
        address: Ipv4Addr::new(10, 0, 0, 5),
        port_address: [0x12, 0x03],
        num_ports: [0, 4],
        // Out, in, both, and nothing.
        port_types: [0x80, 0x40, 0xc0, 0],
        swin: [9; 4],
        swout: [4, 5, 6, 7],
        bind_index: 2,
        ..Default::default()
    };
    reply.short_name[..6].copy_from_slice(b" Node\n");
    reply.long_name = [b'x'; 64];
    let packet = ArtCommand::PollReply(Box::new(reply))
        .write_to_buffer()
        .unwrap();
    let read = decode_poll_reply(&packet).unwrap();
    assert_eq!(read.address, Ipv4Addr::new(10, 0, 0, 5));
    assert_eq!((read.name.as_str(), read.description.len()), ("Node", 64));
    assert_eq!((read.outputs, read.index), (vec![0x1234, 0x1236], 2));
    // The shortest there may be, from before devices had an index.
    assert_eq!(decode_poll_reply(&packet[..207]).unwrap().index, 0);
    assert_eq!(decode_poll_reply(&packet[..206]), None);
    assert_eq!(decode_poll_reply(&encode_poll()), None);
}

#[test]
fn an_independent_implementation_reads_our_replies() {
    // Six in a row, with a change of subnet in the middle, and one far off.
    let outputs = [13, 14, 15, 16, 17, 18, 0x1234];
    let long = "a name that is far too long";
    let packets = encode_poll_replies(HERE, long, "", &outputs);
    assert_eq!(packets.len(), 3);
    let mut ports = Vec::new();
    for (n, packet) in packets.iter().enumerate() {
        let ArtCommand::PollReply(read) = ArtCommand::from_buffer(packet).unwrap() else {
            panic!("not parsed as ArtPollReply");
        };
        assert_eq!((read.address, read.port), (HERE, 6454));
        assert_eq!(&read.short_name, b"a name that is fa\0");
        assert_eq!(usize::from(read.bind_index), n + 1);
        ports.push(usize::from(read.num_ports[1]));
        let ours = decode_poll_reply(packet).unwrap();
        assert_eq!(ours.outputs.len(), ports[n]);
    }
    assert_eq!(ports, [3, 3, 1]);
    assert_eq!(encode_poll_replies(HERE, "none", "", &[]).len(), 1);
}

#[test]
fn finds_devices() {
    let node = UdpSocket::bind((HERE, 0)).unwrap();
    let port = node.local_addr().unwrap().port();
    let networks = [Network {
        name: "lo0".into(),
        address: HERE,
        broadcast: None,
    }];
    let mut discovery = Discovery::new(port);
    discovery.update(&networks);
    assert_eq!(discovery.answers(HERE.into()), None, "too early to say");

    let mut packet = [0; 100];
    node.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let (length, from) = node.recv_from(&mut packet).unwrap();
    assert!(is_poll(&packet[..length]));
    node.send_to(b"something else", from).unwrap();
    // Out of order, as they may well arrive.
    let outputs: Vec<u16> = (0..6).collect();
    let replies = encode_poll_replies(Ipv4Addr::UNSPECIFIED, "six", "Six ports", &outputs);
    for reply in replies.iter().rev() {
        node.send_to(reply, from).unwrap();
    }
    let started = Instant::now();
    while discovery
        .devices()
        .first()
        .is_none_or(|d| d.outputs.len() < 6)
    {
        assert!(started.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(5));
        discovery.update(&networks);
    }
    let found = Device {
        address: HERE,
        name: "six".into(),
        description: "Six ports".into(),
        outputs,
    };
    assert_eq!(discovery.devices(), [found]);
    assert_eq!(discovery.answers(HERE.into()), Some(true));
    assert_eq!(discovery.problem(), None);
    discovery.stop();
    assert!(discovery.devices().is_empty());
}
