//! XCPonEth over UDP: one XCP message per datagram, single master.

use std::io;
use std::net::SocketAddr;

use ruxcp_core::Memory;
use tokio::net::{ToSocketAddrs, UdpSocket};

use crate::driver::Driver;
use crate::frame;
use crate::shared::SharedSlave;

/// Upper bound for one incoming datagram; generous next to MAX_CTO.
const RECV_BUF_LEN: usize = 1500;

/// A UDP server driving one sans-io [`ruxcp_core::Slave`].
///
/// Single-master: the server locks onto the peer address of the
/// datagram that establishes the session (CONNECT) and ignores all
/// other peers until DISCONNECT releases the lock.
pub struct UdpServer {
    socket: UdpSocket,
}

impl UdpServer {
    /// Binds the server socket.
    pub async fn bind(addr: impl ToSocketAddrs) -> io::Result<Self> {
        Ok(Self {
            socket: UdpSocket::bind(addr).await?,
        })
    }

    /// The bound local address (useful after binding port 0).
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// Serves the slave until a socket error occurs. Takes a
    /// [`SharedSlave`] (or a bare [`ruxcp_core::Slave`], converted)
    /// so a clone of the handle can keep triggering DAQ events from
    /// the sim thread; queued DTOs are sent to the locked master as
    /// datagrams, interleaved with responses on the same CTR.
    pub async fn serve<M: Memory>(self, slave: impl Into<SharedSlave<M>> + Send) -> io::Result<()> {
        let shared = slave.into();
        let mut driver = Driver::new(shared.clone());
        let mut locked_peer: Option<SocketAddr> = None;
        let mut buf = [0u8; RECV_BUF_LEN];
        loop {
            tokio::select! {
                received = self.socket.recv_from(&mut buf) => {
                    let (n, peer) = received?;
                    if locked_peer.is_some_and(|locked| locked != peer) {
                        continue;
                    }
                    let Some((_ctr, packet)) = frame::decode(&buf[..n]) else {
                        continue;
                    };
                    let Some(message) = driver.handle_packet(packet) else {
                        continue;
                    };
                    self.socket.send_to(&message, peer).await?;
                    locked_peer = driver.is_connected().then_some(peer);
                }
                () = shared.dto_ready() => {
                    // DAQ lists only run inside a session, and the
                    // session locks a peer — so a missing peer means
                    // stale wakeup, nothing to send.
                    let Some(peer) = locked_peer else { continue };
                    for message in driver.drain_dtos() {
                        self.socket.send_to(&message, peer).await?;
                    }
                }
            }
        }
    }
}
