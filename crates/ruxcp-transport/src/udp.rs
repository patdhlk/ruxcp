//! XCPonEth over UDP: one XCP message per datagram, single master.

use std::io;
use std::net::SocketAddr;

use ruxcp_core::{Memory, Slave};
use tokio::net::{ToSocketAddrs, UdpSocket};

use crate::frame;

/// Upper bound for one incoming datagram; generous next to MAX_CTO.
const RECV_BUF_LEN: usize = 1500;

/// A UDP server driving one sans-io [`Slave`].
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

    /// Serves the slave until a socket error occurs.
    pub async fn serve<M: Memory>(self, mut slave: Slave<M>) -> io::Result<()> {
        let mut locked_peer: Option<SocketAddr> = None;
        let mut ctr: u16 = 0;
        let mut buf = [0u8; RECV_BUF_LEN];
        loop {
            let (n, peer) = self.socket.recv_from(&mut buf).await?;
            if locked_peer.is_some_and(|locked| locked != peer) {
                continue;
            }
            let Some((_ctr, packet)) = frame::decode(&buf[..n]) else {
                continue;
            };
            // The sans-io core decides whether to respond at all:
            // while disconnected (= unlocked) it only answers CONNECT.
            let Some(response) = slave.handle_command(packet) else {
                continue;
            };
            let message = frame::encode(ctr, &response);
            ctr = ctr.wrapping_add(1);
            self.socket.send_to(&message, peer).await?;
            locked_peer = slave.is_connected().then_some(peer);
        }
    }
}
