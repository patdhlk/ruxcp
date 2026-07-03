//! XCPonEth message framing (ASAM XCP transport layer, Ethernet).
//!
//! Every XCP message is prefixed by a 4-byte header: LEN (u16 LE,
//! length of the XCP packet only) and CTR (u16 LE, free-running
//! counter). Pure functions — no sockets — so both datagram and
//! stream transports can share them.

/// Size of the XCPonEth header in bytes.
pub const HEADER_LEN: usize = 4;

/// Wraps one XCP packet in an XCPonEth message.
pub fn encode(ctr: u16, packet: &[u8]) -> Vec<u8> {
    let len = u16::try_from(packet.len()).expect("XCP packet longer than u16::MAX");
    let mut message = Vec::with_capacity(HEADER_LEN + packet.len());
    message.extend_from_slice(&len.to_le_bytes());
    message.extend_from_slice(&ctr.to_le_bytes());
    message.extend_from_slice(packet);
    message
}

/// Parses one XCPonEth message, returning `(ctr, xcp packet)`.
///
/// Returns `None` if the buffer is shorter than the header or LEN
/// claims more bytes than the buffer carries.
pub fn decode(message: &[u8]) -> Option<(u16, &[u8])> {
    let ([l0, l1, c0, c1], rest) = message.split_first_chunk()?;
    let len = usize::from(u16::from_le_bytes([*l0, *l1]));
    let ctr = u16::from_le_bytes([*c0, *c1]);
    let packet = rest.get(..len)?;
    Some((ctr, packet))
}
