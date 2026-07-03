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

/// Incrementally reframes a byte stream into XCPonEth messages.
///
/// Stream transports (TCP) deliver arbitrary chunks: one message may
/// arrive split across several chunks, and one chunk may carry several
/// messages. Feed chunks in with [`push`](Self::push) and drain
/// complete messages with [`next_message`](Self::next_message); the
/// yielded sequence is independent of the chunk boundaries.
#[derive(Debug, Default)]
pub struct Reframer {
    buf: Vec<u8>,
}

impl Reframer {
    /// Creates an empty reframer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Appends one received chunk to the internal buffer.
    pub fn push(&mut self, chunk: &[u8]) {
        self.buf.extend_from_slice(chunk);
    }

    /// Removes and returns the next complete message as
    /// `(ctr, xcp packet)`, or `None` until more bytes arrive.
    pub fn next_message(&mut self) -> Option<(u16, Vec<u8>)> {
        let (ctr, packet) = decode(&self.buf)?;
        let packet = packet.to_vec();
        self.buf.drain(..HEADER_LEN + packet.len());
        Some((ctr, packet))
    }
}
