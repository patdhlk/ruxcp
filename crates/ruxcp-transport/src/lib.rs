//! XCPonEth transport layer for ruxcp: tokio-based drivers that move
//! framed XCP messages between the network and the sans-io core.
//!
//! Framing lives in [`frame`], deliberately separate from the socket
//! drivers: the UDP server maps one message per datagram, while the
//! TCP server reframes the byte stream through [`frame::Reframer`].

pub mod frame;
mod tcp;
mod udp;

pub use tcp::TcpServer;
pub use udp::UdpServer;
