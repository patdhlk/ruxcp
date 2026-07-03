//! ruxcp: an XCP slave (ASAM MCD-1 XCP) with virtualized memory for
//! measurement and calibration of virtual ECUs.
//!
//! This facade re-exports the turnkey path — build a slave over a
//! stub memory region and serve it on a UDP socket in a few lines
//! (swap in [`TcpServer`] for XCP over TCP):
//!
//! ```no_run
//! use ruxcp::{Slave, StubMemory, UdpServer};
//!
//! # async fn serve() -> std::io::Result<()> {
//! let server = UdpServer::bind("0.0.0.0:5555").await?;
//! let slave = Slave::new(StubMemory::new(0x1000, vec![0u8; 64]));
//! server.serve(slave).await
//! # }
//! ```

pub use ruxcp_core::{Memory, OutOfRange, PID_ERR, PID_RES, Slave, StubMemory, cmd, err};
pub use ruxcp_transport::{TcpServer, Transport, UdpServer, frame};
