//! XCPonEth transport layer for ruxcp: tokio-based drivers that move
//! framed XCP messages between the network and the sans-io core.
//!
//! Framing lives in [`frame`], deliberately separate from the socket
//! drivers: the UDP server maps one message per datagram, while the
//! TCP server reframes the byte stream through [`frame::Reframer`].
//! Both share the protocol drive (packet in, framed response out,
//! free-running CTR) and differ only in socket handling, which is
//! what the [`Transport`] trait abstracts over.

use std::future::Future;
use std::io;

use ruxcp_core::{Memory, Slave};

mod driver;
pub mod frame;
mod tcp;
mod udp;

pub use tcp::TcpServer;
pub use udp::UdpServer;

/// A bound transport server that can drive one sans-io [`Slave`].
///
/// The trait absorbs the datagram-vs-stream asymmetry: callers spawn
/// any transport the same way, and the implementations keep their
/// socket semantics (UDP peer lock-on, TCP single connection) to
/// themselves — nothing transport-specific leaks into the core.
pub trait Transport {
    /// Serves the slave until a fatal error on the bound socket.
    fn serve<M: Memory + Send>(
        self,
        slave: Slave<M>,
    ) -> impl Future<Output = io::Result<()>> + Send;
}

impl Transport for UdpServer {
    fn serve<M: Memory + Send>(
        self,
        slave: Slave<M>,
    ) -> impl Future<Output = io::Result<()>> + Send {
        UdpServer::serve(self, slave)
    }
}

impl Transport for TcpServer {
    fn serve<M: Memory + Send>(
        self,
        slave: Slave<M>,
    ) -> impl Future<Output = io::Result<()>> + Send {
        TcpServer::serve(self, slave)
    }
}
