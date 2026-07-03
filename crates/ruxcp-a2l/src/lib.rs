//! Zero-dependency ASAM MCD-2 MC (A2L) handling (ADR_0006, REQ_0009,
//! REQ_0010).
//!
//! This crate speaks only its own plain description structs — no
//! external crates and no workspace crates: callers (the `ruxcp`
//! facade) map their registry into an [`A2l`] value and
//! [`A2l::emit`] it, or read an existing file back into the same
//! model with [`A2l::parse`] to mimic a real ECU's memory layout.
//! The emitted dialect is the honest subset a
//! standard master needs to connect, measure and calibrate: the
//! PROJECT/HEADER/MODULE skeleton, MOD_COMMON, MOD_PAR with
//! MEMORY_SEGMENTs (page permissions in IF_DATA XCP),
//! RECORD_LAYOUTs, COMPU_METHODs, CHARACTERISTICs, MEASUREMENTs, and
//! the module-level IF_DATA XCP (PROTOCOL_LAYER, dynamic DAQ with
//! events, XCP_ON_UDP_IP / XCP_ON_TCP_IP).
//!
//! # Canonical layout (the ISSUE_0008 round-trip contract)
//!
//! The emitter produces exactly one formatting, so a parser can be
//! tested against byte-identical round trips:
//!
//! - two-space indentation per `/begin` nesting level; every
//!   `/begin` and `/end` on its own line;
//! - addresses and segment lengths as `0x%08X`, segment and page
//!   numbers as `0x%02X`, event channel numbers as `0x%04X`,
//!   MAX_CTO as `0x%02X` and MAX_DTO as `0x%04X`; ports and
//!   alignments in decimal;
//! - limits and conversion coefficients via [`fmt_num`]: shortest
//!   `{}` float formatting, switching to `{:e}` at magnitudes
//!   ≥ 1e15 or < 1e-6;
//! - block order inside MODULE: MOD_COMMON, MOD_PAR, RECORD_LAYOUTs
//!   (sorted by datatype keyword, only those used), COMPU_METHODs
//!   (entry order: measurements then characteristics),
//!   CHARACTERISTICs, MEASUREMENTs, IF_DATA XCP;
//! - a COMPU_METHOD named `CM_<entry>` is emitted iff the entry has
//!   a unit or a linear conversion; otherwise the entry references
//!   `NO_COMPU_METHOD`.

mod emit;
mod parse;

pub use parse::ParseError;

/// The eight ASAM scalar datatypes carried by measurements and
/// characteristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DataType {
    /// `UBYTE` — unsigned 8 bit.
    Ubyte,
    /// `SBYTE` — signed 8 bit.
    Sbyte,
    /// `UWORD` — unsigned 16 bit.
    Uword,
    /// `SWORD` — signed 16 bit.
    Sword,
    /// `ULONG` — unsigned 32 bit.
    Ulong,
    /// `SLONG` — signed 32 bit.
    Slong,
    /// `FLOAT32_IEEE`.
    Float32Ieee,
    /// `FLOAT64_IEEE`.
    Float64Ieee,
}

impl DataType {
    /// The A2L datatype keyword.
    pub fn keyword(self) -> &'static str {
        match self {
            Self::Ubyte => "UBYTE",
            Self::Sbyte => "SBYTE",
            Self::Uword => "UWORD",
            Self::Sword => "SWORD",
            Self::Ulong => "ULONG",
            Self::Slong => "SLONG",
            Self::Float32Ieee => "FLOAT32_IEEE",
            Self::Float64Ieee => "FLOAT64_IEEE",
        }
    }

    /// The datatype for an A2L datatype keyword.
    pub fn from_keyword(keyword: &str) -> Option<Self> {
        Some(match keyword {
            "UBYTE" => Self::Ubyte,
            "SBYTE" => Self::Sbyte,
            "UWORD" => Self::Uword,
            "SWORD" => Self::Sword,
            "ULONG" => Self::Ulong,
            "SLONG" => Self::Slong,
            "FLOAT32_IEEE" => Self::Float32Ieee,
            "FLOAT64_IEEE" => Self::Float64Ieee,
            _ => return None,
        })
    }

    /// The canonical RECORD_LAYOUT name for a scalar VALUE
    /// characteristic of this datatype (`RL_<keyword>`).
    pub fn record_layout(self) -> String {
        format!("RL_{}", self.keyword())
    }

    /// Size in bytes.
    pub fn size(self) -> u32 {
        match self {
            Self::Ubyte | Self::Sbyte => 1,
            Self::Uword | Self::Sword => 2,
            Self::Ulong | Self::Slong | Self::Float32Ieee => 4,
            Self::Float64Ieee => 8,
        }
    }
}

/// One calibration page of a memory segment; page numbers are the
/// vector indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Page {
    /// Whether XCP may write this page (working page) or not
    /// (read-only reference page).
    pub writable: bool,
}

/// One MOD_PAR MEMORY_SEGMENT with its page permissions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemorySegment {
    /// A2L identifier of the segment block.
    pub name: String,
    /// Logical XCP segment number (SET_CAL_PAGE et al.).
    pub number: u8,
    /// Base address in the slave's virtual address space.
    pub address: u32,
    /// Length in bytes.
    pub length: u32,
    /// Pages, page number = index; the first page starts active.
    pub pages: Vec<Page>,
}

/// One DAQ event channel (IF_DATA XCP DAQ EVENT block).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// Event channel number.
    pub id: u16,
    /// Event channel name.
    pub name: String,
}

/// Raw-to-physical conversion of an entry.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Conversion {
    /// Physical value equals the raw value.
    Identity,
    /// `phys = factor * raw + offset` (emitted as a RAT_FUNC
    /// COMPU_METHOD).
    Linear {
        /// Multiplier applied to the raw value.
        factor: f64,
        /// Offset added after the multiplication.
        offset: f64,
    },
}

/// One MEASUREMENT block.
#[derive(Debug, Clone, PartialEq)]
pub struct Measurement {
    /// A2L identifier.
    pub name: String,
    /// Scalar datatype.
    pub datatype: DataType,
    /// ECU_ADDRESS in the virtual address space.
    pub address: u32,
    /// Physical unit (carried by the entry's COMPU_METHOD).
    pub unit: Option<String>,
    /// Physical lower limit.
    pub lower_limit: f64,
    /// Physical upper limit.
    pub upper_limit: f64,
    /// Raw-to-physical conversion.
    pub conversion: Conversion,
    /// Event channels the measurement is sampled on (IF_DATA
    /// DAQ_EVENT FIXED_EVENT_LIST).
    pub events: Vec<u16>,
}

/// One scalar VALUE CHARACTERISTIC block.
#[derive(Debug, Clone, PartialEq)]
pub struct Characteristic {
    /// A2L identifier.
    pub name: String,
    /// Scalar datatype (selects the RECORD_LAYOUT).
    pub datatype: DataType,
    /// Address in the virtual address space.
    pub address: u32,
    /// Physical unit (carried by the entry's COMPU_METHOD).
    pub unit: Option<String>,
    /// Physical lower limit.
    pub lower_limit: f64,
    /// Physical upper limit.
    pub upper_limit: f64,
    /// Raw-to-physical conversion.
    pub conversion: Conversion,
}

/// Transport parameters for one XCP_ON_UDP_IP / XCP_ON_TCP_IP block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportIp {
    /// IP address string emitted as `ADDRESS "..."`.
    pub address: String,
    /// Port number.
    pub port: u16,
}

/// The plain description an A2L file is emitted from — the facade
/// maps its registry into this.
#[derive(Debug, Clone, PartialEq)]
pub struct A2l {
    /// PROJECT identifier.
    pub project: String,
    /// MODULE identifier.
    pub module: String,
    /// MOD_PAR memory segments.
    pub segments: Vec<MemorySegment>,
    /// DAQ event channels.
    pub events: Vec<Event>,
    /// MEASUREMENT blocks.
    pub measurements: Vec<Measurement>,
    /// CHARACTERISTIC blocks.
    pub characteristics: Vec<Characteristic>,
    /// PROTOCOL_LAYER MAX_CTO in bytes.
    pub max_cto: u8,
    /// PROTOCOL_LAYER MAX_DTO in bytes.
    pub max_dto: u16,
    /// XCP-on-UDP transport block, if served.
    pub udp: Option<TransportIp>,
    /// XCP-on-TCP transport block, if served.
    pub tcp: Option<TransportIp>,
}
