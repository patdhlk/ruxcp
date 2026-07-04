//! ruxcp: an XCP slave (ASAM MCD-1 XCP) with virtualized memory for
//! measurement and calibration of virtual ECUs.
//!
//! This facade re-exports the turnkey path — declare segments, DAQ
//! event channels, and typed measurements/characteristics on a
//! [`Registry`] (ruxcp assigns the addresses), build the slave from
//! it, serve the socket concurrently, and generate the matching A2L
//! from the very same declarations (swap in [`TcpServer`] for XCP
//! over TCP):
//!
//! ```no_run
//! use ruxcp::{A2lConfig, PageAccess, PageSpec, Registry, SharedSlave, UdpServer, generate_a2l};
//!
//! # async fn serve() -> Result<(), Box<dyn std::error::Error>> {
//! let mut reg = Registry::new();
//! reg.segment(0, 0x1000, 64, vec![PageSpec::blank(PageAccess::ReadWrite)])?;
//! reg.event(0, "10ms")?;
//! let speed = reg.measurement::<f32>("speed", 0, &[0])?;
//! let gain = reg.characteristic::<f32>("gain", 0)?;
//!
//! let shared = SharedSlave::new(reg.build_slave());
//! let sim = shared.clone();
//! let server = UdpServer::bind("0.0.0.0:5555").await?;
//! tokio::spawn(server.serve(shared));
//!
//! let a2l = generate_a2l(
//!     &reg,
//!     &A2lConfig {
//!         project: "vecu".into(),
//!         module: "ecu".into(),
//!         host: "192.0.2.1".into(),
//!         udp_port: Some(5555),
//!         tcp_port: None,
//!     },
//! );
//! std::fs::write("vecu.a2l", a2l)?;
//!
//! // ... on the sim thread, once per 10ms step at sim time `t_us`:
//! sim.with_slave(|s| {
//!     let g: f32 = gain.get(s)?; // calibrated value, ECU view
//!     speed.set(s, 3.6 * g) // update the measurement
//! })?;
//! sim.trigger_event(0, /* t_us */ 10_000)?; // sync point + sampling
//! # Ok(())
//! # }
//! ```

mod a2lgen;
mod a2limport;

/// The A2L description model, emitter, and parser (re-export of the
/// zero-dependency `ruxcp-a2l` crate): [`a2l::A2l::parse`] reads an
/// existing file, [`memory_from_a2l`]/[`slave_from_a2l`] lay ruxcp's
/// virtual memory out to match it (REQ_0010).
pub use ruxcp_a2l as a2l;

pub use a2lgen::{A2lConfig, generate_a2l};
pub use a2limport::{memory_from_a2l, slave_from_a2l};
pub use ruxcp_core::{
    Accessor, Conversion, DAQ_QUEUE_CAPACITY, Direction, EntryInfo, EntryOptions, EventChannel,
    Handle, LayoutError, MAX_CTO, MAX_DTO, Memory, MemoryRegion, OutOfRange,
    PENDING_WRITE_CAPACITY, PID_ERR, PID_RES, PageAccess, PageDecl, PageError, PageSpec, Registry,
    RegistryError, Scalar, SegmentDecl, SegmentInfo, SegmentedMemory, SegmentedMemoryBuilder,
    Slave, UnknownEvent, WriteError, WriteTarget, XcpValue, cmd, err,
};
pub use ruxcp_transport::{SharedSlave, TcpServer, Transport, UdpServer, frame};
