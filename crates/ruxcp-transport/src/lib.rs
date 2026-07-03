//! XCPonEth transport layer for ruxcp: tokio-based drivers that move
//! framed XCP messages between the network and the sans-io core.
//!
//! Framing lives in [`frame`], deliberately separate from the UDP
//! driver so a stream transport (TCP, ISSUE_0002) can reuse it when
//! reframing a byte stream into XCP messages.

pub mod frame;
mod udp;

pub use udp::UdpServer;
