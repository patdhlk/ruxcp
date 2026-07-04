//! Sans-io XCP slave protocol core.
//!
//! Pure state machine per ADR_0002: feed incoming CMD packets in as
//! bytes, get response packets back as bytes. No I/O, no clocks, no
//! async — transports drive this from the outside.

mod daq;
mod memory;
mod registry;
mod segmented;
mod slave;

pub use daq::{DAQ_QUEUE_CAPACITY, Direction, EventChannel, UnknownEvent};
pub use memory::{
    Accessor, Memory, OutOfRange, PageError, SegmentInfo, StubMemory, WriteError, WriteTarget,
};
pub use registry::{
    Conversion, EntryInfo, EntryOptions, Handle, Registry, RegistryError, Scalar, SegmentDecl,
    XcpValue,
};
pub use segmented::{
    LayoutError, MemoryRegion, PageAccess, PageDecl, PageSpec, SegmentedMemory,
    SegmentedMemoryBuilder,
};
pub use slave::{
    MAX_CTO, MAX_DTO, PENDING_WRITE_CAPACITY, PROTOCOL_LAYER_VERSION, Slave,
    TRANSPORT_LAYER_VERSION,
};

/// XCP command PIDs handled by this slave.
pub mod cmd {
    pub const CONNECT: u8 = 0xFF;
    pub const DISCONNECT: u8 = 0xFE;
    pub const GET_STATUS: u8 = 0xFD;
    pub const SET_MTA: u8 = 0xF6;
    pub const UPLOAD: u8 = 0xF5;
    pub const SHORT_UPLOAD: u8 = 0xF4;
    pub const DOWNLOAD: u8 = 0xF0;
    pub const DOWNLOAD_NEXT: u8 = 0xEF;
    pub const MODIFY_BITS: u8 = 0xEC;
    pub const SET_CAL_PAGE: u8 = 0xEB;
    pub const GET_CAL_PAGE: u8 = 0xEA;
    pub const GET_PAG_PROCESSOR_INFO: u8 = 0xE9;
    pub const GET_SEGMENT_INFO: u8 = 0xE8;
    pub const COPY_CAL_PAGE: u8 = 0xE4;
    pub const SET_DAQ_PTR: u8 = 0xE2;
    pub const WRITE_DAQ: u8 = 0xE1;
    pub const SET_DAQ_LIST_MODE: u8 = 0xE0;
    pub const GET_DAQ_LIST_MODE: u8 = 0xDF;
    pub const START_STOP_DAQ_LIST: u8 = 0xDE;
    pub const START_STOP_SYNCH: u8 = 0xDD;
    pub const GET_DAQ_CLOCK: u8 = 0xDC;
    pub const GET_DAQ_PROCESSOR_INFO: u8 = 0xDA;
    pub const GET_DAQ_RESOLUTION_INFO: u8 = 0xD9;
    pub const GET_DAQ_EVENT_INFO: u8 = 0xD7;
    pub const FREE_DAQ: u8 = 0xD6;
    pub const ALLOC_DAQ: u8 = 0xD5;
    pub const ALLOC_ODT: u8 = 0xD4;
    pub const ALLOC_ODT_ENTRY: u8 = 0xD3;
}

/// Packet identifier of a positive response (RES).
pub const PID_RES: u8 = 0xFF;
/// Packet identifier of an error response (ERR).
pub const PID_ERR: u8 = 0xFE;

/// XCP error codes carried in ERR packets.
pub mod err {
    pub const CMD_UNKNOWN: u8 = 0x20;
    pub const CMD_SYNTAX: u8 = 0x21;
    pub const OUT_OF_RANGE: u8 = 0x22;
    pub const WRITE_PROTECTED: u8 = 0x23;
    pub const PAGE_NOT_VALID: u8 = 0x26;
    pub const MODE_NOT_VALID: u8 = 0x27;
    pub const SEGMENT_NOT_VALID: u8 = 0x28;
    pub const SEQUENCE: u8 = 0x29;
    pub const MEMORY_OVERFLOW: u8 = 0x30;
}
