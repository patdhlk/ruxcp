//! ruxcp: an XCP slave (ASAM MCD-1 XCP) with virtualized memory for
//! measurement and calibration of virtual ECUs.
//!
//! This facade re-exports the turnkey path — declare ASAM segments
//! with pages, build a slave over them and serve it on a UDP socket
//! in a few lines (swap in [`TcpServer`] for XCP over TCP):
//!
//! ```no_run
//! use ruxcp::{PageAccess, PageSpec, SegmentedMemory, Slave, UdpServer};
//!
//! # async fn serve() -> Result<(), Box<dyn std::error::Error>> {
//! let memory = SegmentedMemory::builder()
//!     .segment(0, 0x1000, 64, vec![PageSpec::blank(PageAccess::ReadWrite)])
//!     .build()?;
//! let server = UdpServer::bind("0.0.0.0:5555").await?;
//! server.serve(Slave::new(memory)).await?;
//! # Ok(())
//! # }
//! ```

pub use ruxcp_core::{
    Accessor, LayoutError, Memory, OutOfRange, PID_ERR, PID_RES, PageAccess, PageError, PageSpec,
    SegmentInfo, SegmentedMemory, SegmentedMemoryBuilder, Slave, StubMemory, WriteError, cmd, err,
};
pub use ruxcp_transport::{TcpServer, Transport, UdpServer, frame};
