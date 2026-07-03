//! ruxcp: an XCP slave (ASAM MCD-1 XCP) with virtualized memory for
//! measurement and calibration of virtual ECUs.
//!
//! This facade re-exports the turnkey path — declare ASAM segments
//! with pages and DAQ event channels, build a slave over them, keep a
//! cheap cloneable [`SharedSlave`] handle for the vECU's sim loop,
//! and serve the socket concurrently (swap in [`TcpServer`] for XCP
//! over TCP):
//!
//! ```no_run
//! use ruxcp::{
//!     EventChannel, PageAccess, PageSpec, SegmentedMemory, SharedSlave, Slave, UdpServer,
//! };
//!
//! # async fn serve() -> Result<(), Box<dyn std::error::Error>> {
//! let memory = SegmentedMemory::builder()
//!     .segment(0, 0x1000, 64, vec![PageSpec::blank(PageAccess::ReadWrite)])
//!     .build()?;
//! let slave = Slave::with_events(memory, vec![EventChannel::new(0, "10ms")]);
//! let shared = SharedSlave::new(slave);
//! let trigger = shared.clone();
//! let server = UdpServer::bind("0.0.0.0:5555").await?;
//! tokio::spawn(server.serve(shared));
//! // ... on the sim thread, once per 10ms step at sim time `t_us`:
//! trigger.trigger_event(0, /* t_us */ 10_000)?;
//! # Ok(())
//! # }
//! ```

mod a2lgen;

pub use a2lgen::{A2lConfig, generate_a2l};
pub use ruxcp_core::{
    Accessor, Conversion, DAQ_QUEUE_CAPACITY, Direction, EntryInfo, EntryOptions, EventChannel,
    Handle, LayoutError, MAX_CTO, MAX_DTO, Memory, OutOfRange, PENDING_WRITE_CAPACITY, PID_ERR,
    PID_RES, PageAccess, PageError, PageSpec, Registry, RegistryError, Scalar, SegmentDecl,
    SegmentInfo, SegmentedMemory, SegmentedMemoryBuilder, Slave, StubMemory, UnknownEvent,
    WriteError, WriteTarget, XcpValue, cmd, err,
};
pub use ruxcp_transport::{SharedSlave, TcpServer, Transport, UdpServer, frame};
