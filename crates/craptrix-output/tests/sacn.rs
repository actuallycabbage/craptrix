use craptrix_core::dmx::{UNIVERSE_SIZE, Universe};
use craptrix_output::sacn::{decode, encode};

fn universe() -> Universe {
    let data = std::array::from_fn::<u8, UNIVERSE_SIZE, _>(|i| (i % 251) as u8);
    Universe {
        number: 0x1234,
        data,
    }
}

/// Wireshark reads packets of this layout as intended, with all three layers.
#[test]
fn packet_matches_the_specification() {
    let packet = encode(&universe(), 9, 120, false);
    assert_eq!(packet.len(), 638);
    assert_eq!(&packet[..16], b"\x00\x10\x00\x00ASC-E1.17\0\0\0");
    // Lengths of 622, 600 and 523, each with the flags 0x7.
    assert_eq!(packet[16..22], [0x72, 0x6E, 0, 0, 0, 4]);
    assert_eq!(packet[38..44], [0x72, 0x58, 0, 0, 0, 2]);
    assert_eq!(&packet[44..53], b"Craptrix\0");
    // Priority, no sync universe, sequence, options, universe.
    assert_eq!(packet[108..115], [120, 0, 0, 9, 0, 0x12, 0x34]);
    assert_eq!(
        packet[115..126],
        [0x72, 0x0B, 0x02, 0xA1, 0, 0, 0, 1, 0x02, 0x01, 0]
    );
    assert_eq!(packet[126..], universe().data);
    // Receivers tell sources apart by this, so it has to stay the same.
    assert_eq!(packet[22..38], encode(&universe(), 10, 100, true)[22..38]);
}

#[test]
fn decoding_rejects_malformed_packets() {
    let good = encode(&universe(), 9, 100, false);
    assert_eq!(decode(&good), Some((9, universe())));
    assert_eq!(decode(&good[..300]), None);
    assert_eq!(decode(b"hello"), None);
    for (at, value) in [(4, 0), (21, 8), (43, 1), (125, 0xDD), (123, 9), (112, 0x40)] {
        let mut bad = good;
        bad[at] = value;
        assert_eq!(decode(&bad), None, "byte {at}");
    }
    let mut empty = good;
    empty[123..125].fill(0);
    assert_eq!(decode(&empty), None);
}
