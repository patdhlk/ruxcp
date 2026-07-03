//! XCPonEth over TCP: one master connection at a time, the byte
//! stream reframed into XCP messages via the LEN/CTR header.

use std::io;
use std::net::SocketAddr;

use ruxcp_core::{Memory, Slave, cmd};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, ToSocketAddrs};

use crate::frame;

/// Read buffer for one stream chunk; generous next to MAX_CTO.
const READ_BUF_LEN: usize = 1500;

/// A TCP server driving one sans-io [`Slave`].
///
/// Single-master: one connection is accepted and served at a time;
/// further connection attempts stay unaccepted in the listener
/// backlog until XCP DISCONNECT or a socket close frees the slot. A
/// socket close while a session is live resets the slave session so
/// the next master can CONNECT.
pub struct TcpServer {
    listener: TcpListener,
}

impl TcpServer {
    /// Binds the listening socket.
    pub async fn bind(addr: impl ToSocketAddrs) -> io::Result<Self> {
        Ok(Self {
            listener: TcpListener::bind(addr).await?,
        })
    }

    /// The bound local address (useful after binding port 0).
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Serves the slave until the listener fails; per-connection I/O
    /// errors only end that connection's session.
    pub async fn serve<M: Memory>(self, mut slave: Slave<M>) -> io::Result<()> {
        let mut ctr: u16 = 0;
        loop {
            let (stream, _peer) = self.listener.accept().await?;
            // A connection error is an abrupt disconnect, not a
            // server failure — treat it like a socket close.
            let _ = serve_connection(stream, &mut slave, &mut ctr).await;
            // The master is gone (DISCONNECT, close, or error): end a
            // session it may have left open so the next one can
            // CONNECT.
            if slave.is_connected() {
                slave.handle_command(&[cmd::DISCONNECT]);
            }
        }
    }
}

/// Serves one master connection until XCP DISCONNECT, socket close,
/// or an I/O error.
async fn serve_connection<M: Memory>(
    mut stream: TcpStream,
    slave: &mut Slave<M>,
    ctr: &mut u16,
) -> io::Result<()> {
    let mut reframer = frame::Reframer::new();
    let mut buf = [0u8; READ_BUF_LEN];
    loop {
        let n = stream.read(&mut buf).await?;
        if n == 0 {
            return Ok(()); // master closed the stream
        }
        reframer.push(&buf[..n]);
        while let Some((_ctr, packet)) = reframer.next_message() {
            // The sans-io core decides whether to respond at all:
            // while disconnected it only answers CONNECT.
            let Some(response) = slave.handle_command(&packet) else {
                continue;
            };
            let message = frame::encode(*ctr, &response);
            *ctr = ctr.wrapping_add(1);
            stream.write_all(&message).await?;
            if !slave.is_connected() {
                return Ok(()); // DISCONNECT frees the connection slot
            }
        }
    }
}
