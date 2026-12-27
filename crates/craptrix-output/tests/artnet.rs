use artnet_protocol::ArtCommand;
use craptrix_core::dmx::{UNIVERSE_SIZE, Universe};
use craptrix_output::artnet::{decode_dmx, encode_dmx};

fn universe(number: u16) -> Universe {
    let mut data = [0; UNIVERSE_SIZE];
    for (i, slot) in data.iter_mut().enumerate() {
        *slot = (i % 251) as u8;
    }
    Universe { number, data }
}

#[test]
fn dmx_packet_matches_an_independent_implementation() {
    let sent = universe(0x1234);
    let packet = encode_dmx(&sent, 9);
    let ArtCommand::Output(output) = ArtCommand::from_buffer(&packet).unwrap() else {
        panic!("not parsed as ArtDmx");
    };
    assert_eq!(output.version, [0, 14]);
    assert_eq!(output.sequence, 9);
    assert_eq!(u16::from(output.port_address), 0x1234);
    assert_eq!(output.data.as_ref()[..], sent.data);

    // And byte for byte when the other library encodes the same thing.
    assert_eq!(
        ArtCommand::Output(output).write_to_buffer().unwrap(),
        packet
    );
}

#[test]
fn decoding_rejects_malformed_packets() {
    let good = encode_dmx(&universe(3), 1);
    assert_eq!(decode_dmx(&good), Some((1, universe(3))));
    assert_eq!(decode_dmx(&good[..100]), None);
    assert_eq!(decode_dmx(b"hello"), None);
    let mut oversized = good.to_vec();
    oversized.resize(2000, 0);
    oversized[16..18].copy_from_slice(&1000u16.to_be_bytes());
    assert_eq!(decode_dmx(&oversized), None);
}
