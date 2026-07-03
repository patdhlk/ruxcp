//! XCPonEth framing: LEN (u16 LE, XCP packet length) + CTR (u16 LE),
//! then the XCP packet.

use ruxcp_transport::frame;

#[test]
fn encode_prefixes_len_and_ctr_little_endian() {
    let datagram = frame::encode(0x0201, &[0xFF, 0x00]);
    assert_eq!(datagram, [0x02, 0x00, 0x01, 0x02, 0xFF, 0x00]);
}

#[test]
fn decode_returns_ctr_and_packet() {
    assert_eq!(
        frame::decode(&[0x02, 0x00, 0x34, 0x12, 0xFF, 0x00]),
        Some((0x1234, &[0xFF, 0x00][..]))
    );
}

#[test]
fn decode_round_trips_encode() {
    let packet = [0xF6, 0x00, 0x00, 0x00, 0x78, 0x56, 0x34, 0x12];
    let datagram = frame::encode(0xBEEF, &packet);
    assert_eq!(frame::decode(&datagram), Some((0xBEEF, &packet[..])));
}

#[test]
fn decode_rejects_truncated_or_inconsistent_datagrams() {
    // Shorter than the 4-byte header.
    assert_eq!(frame::decode(&[0x01, 0x00, 0x00]), None);
    // LEN claims more bytes than the datagram carries.
    assert_eq!(frame::decode(&[0x05, 0x00, 0x00, 0x00, 0xFF]), None);
    // Zero-length packet is well-formed framing but carries nothing.
    assert_eq!(frame::decode(&[0x00, 0x00, 0x07, 0x00]), Some((7, &[][..])));
}
