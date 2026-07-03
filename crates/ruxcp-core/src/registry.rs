//! The typed registration API (ADR_0009, REQ_0009): one source of
//! truth declaring ASAM segments, DAQ event channels, and the
//! measurements/characteristics living in them.
//!
//! ruxcp assigns the addresses: entries are laid out inside their
//! declared segment in registration order, aligned to their scalar
//! size, and the same declarations build both the
//! [`SegmentedMemory`]-backed [`Slave`] and the A2L description — the
//! turnkey path is consistent by construction.
//!
//! vECU side: write measurements through their [`Handle`] between
//! event triggers (via [`Slave::memory_mut`] under the shared-slave
//! lock), read characteristics through it (via the ECU-access page,
//! [`Memory::ecu_read`]); XCP calibration writes land at the sync
//! point ([`Slave::trigger_event`] / [`Slave::apply_pending_writes`]).

use crate::daq::EventChannel;
use crate::memory::{Memory, OutOfRange, WriteError};
use crate::segmented::{LayoutError, PageAccess, PageSpec, SegmentedMemory};
use crate::slave::Slave;

/// The XCP scalar shape of a registered entry — the eight ASAM
/// MCD-2 MC scalar datatypes. Multi-byte values are little-endian in
/// the virtual address space (COMM_MODE_BASIC declares Intel order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scalar {
    U8,
    I8,
    U16,
    I16,
    U32,
    I32,
    F32,
    F64,
}

impl Scalar {
    /// Size in bytes; entries are also aligned to this.
    pub fn size(self) -> u32 {
        match self {
            Self::U8 | Self::I8 => 1,
            Self::U16 | Self::I16 => 2,
            Self::U32 | Self::I32 | Self::F32 => 4,
            Self::F64 => 8,
        }
    }

    /// The representable range, used as default limits.
    pub fn default_limits(self) -> (f64, f64) {
        match self {
            Self::U8 => (0.0, f64::from(u8::MAX)),
            Self::I8 => (f64::from(i8::MIN), f64::from(i8::MAX)),
            Self::U16 => (0.0, f64::from(u16::MAX)),
            Self::I16 => (f64::from(i16::MIN), f64::from(i16::MAX)),
            Self::U32 => (0.0, f64::from(u32::MAX)),
            Self::I32 => (f64::from(i32::MIN), f64::from(i32::MAX)),
            Self::F32 => (f64::from(f32::MIN), f64::from(f32::MAX)),
            Self::F64 => (f64::MIN, f64::MAX),
        }
    }
}

/// A Rust value type registrable as an XCP measurement or
/// characteristic; encodes to/from the little-endian bytes stored in
/// the virtual address space.
pub trait XcpValue: Copy {
    /// The XCP scalar shape of this type.
    const SCALAR: Scalar;

    /// The little-endian encoding ([`Scalar::size`] bytes).
    fn to_le(self) -> Vec<u8>;

    /// Decodes from little-endian bytes; `bytes` has exactly
    /// [`Scalar::size`] bytes.
    fn from_le(bytes: &[u8]) -> Self;
}

macro_rules! impl_xcp_value {
    ($($ty:ty => $scalar:ident),* $(,)?) => {$(
        impl XcpValue for $ty {
            const SCALAR: Scalar = Scalar::$scalar;

            fn to_le(self) -> Vec<u8> {
                self.to_le_bytes().to_vec()
            }

            fn from_le(bytes: &[u8]) -> Self {
                let mut raw = [0u8; size_of::<$ty>()];
                raw.copy_from_slice(bytes);
                Self::from_le_bytes(raw)
            }
        }
    )*};
}

impl_xcp_value! {
    u8 => U8, i8 => I8, u16 => U16, i16 => I16,
    u32 => U32, i32 => I32, f32 => F32, f64 => F64,
}

/// Linear physical-value conversion of an entry (A2L COMPU_METHOD):
/// `phys = factor * raw + offset`; [`Conversion::Identity`] means
/// phys == raw.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Conversion {
    /// Physical value equals the raw value.
    #[default]
    Identity,
    /// `phys = factor * raw + offset`.
    Linear {
        /// Multiplier applied to the raw value.
        factor: f64,
        /// Offset added after the multiplication.
        offset: f64,
    },
}

/// Optional per-entry metadata for the A2L; `Default` is no unit,
/// the scalar's representable range as limits, and identity
/// conversion.
#[derive(Debug, Clone, Default)]
pub struct EntryOptions {
    /// Physical unit string (e.g. `"km/h"`).
    pub unit: Option<String>,
    /// Physical lower/upper limits; the scalar's range when `None`.
    pub limits: Option<(f64, f64)>,
    /// Raw-to-physical conversion.
    pub conversion: Conversion,
}

/// A registered measurement or characteristic, as the A2L generator
/// sees it.
#[derive(Debug, Clone)]
pub struct EntryInfo {
    /// A2L identifier (validated: `[A-Za-z_][A-Za-z0-9_]*`).
    pub name: String,
    /// Scalar shape.
    pub scalar: Scalar,
    /// Declared segment number the entry lives in.
    pub segment: u8,
    /// Assigned virtual address.
    pub address: u32,
    /// Event channels the measurement is sampled on (A2L DAQ_EVENT
    /// linkage); always empty for characteristics.
    pub events: Vec<u16>,
    /// Physical unit string.
    pub unit: Option<String>,
    /// Physical lower limit.
    pub lower_limit: f64,
    /// Physical upper limit.
    pub upper_limit: f64,
    /// Raw-to-physical conversion.
    pub conversion: Conversion,
}

/// One declared segment, as the A2L generator sees it. The private
/// cursor tracks layout; only [`Registry`] constructs these.
#[derive(Debug, Clone)]
pub struct SegmentDecl {
    /// Declared ASAM segment number.
    pub number: u8,
    /// Base address in the virtual address space.
    pub base: u32,
    /// Length in bytes.
    pub length: u32,
    /// Page declarations (the first page starts active).
    pub pages: Vec<PageSpec>,
    /// Next free offset for entry layout.
    cursor: u32,
}

/// A registration failed; nothing was registered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    /// The segment declaration is invalid (same checks as
    /// [`crate::SegmentedMemoryBuilder::build`]).
    Layout(LayoutError),
    /// An event channel with this id was already declared.
    DuplicateEvent {
        /// The already-declared event channel number.
        event: u16,
    },
    /// A measurement or characteristic with this name already exists
    /// (one namespace across both).
    DuplicateName {
        /// The already-registered name.
        name: String,
    },
    /// The name is not a valid A2L identifier
    /// (`[A-Za-z_][A-Za-z0-9_]*`).
    InvalidName {
        /// The rejected name.
        name: String,
    },
    /// No segment with this number was declared.
    UnknownSegment {
        /// The undeclared segment number.
        segment: u8,
    },
    /// No event channel with this id was declared.
    UnknownEvent {
        /// The undeclared event channel number.
        event: u16,
    },
    /// The entry does not fit in the remaining space of its segment
    /// (alignment padding included).
    SegmentOverflow {
        /// The full segment.
        segment: u8,
        /// The entry that did not fit.
        name: String,
    },
    /// A characteristic was registered in a segment whose initially
    /// active page is read-only — it could never be calibrated.
    NotWritable {
        /// The rejected segment number.
        segment: u8,
    },
}

impl core::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Layout(e) => e.fmt(f),
            Self::DuplicateEvent { event } => {
                write!(f, "event channel {event} is declared twice")
            }
            Self::DuplicateName { name } => {
                write!(f, "an entry named {name:?} is already registered")
            }
            Self::InvalidName { name } => {
                write!(f, "{name:?} is not a valid A2L identifier")
            }
            Self::UnknownSegment { segment } => {
                write!(f, "segment {segment} was not declared")
            }
            Self::UnknownEvent { event } => {
                write!(f, "event channel {event} was not declared")
            }
            Self::SegmentOverflow { segment, name } => {
                write!(f, "entry {name:?} does not fit in segment {segment}")
            }
            Self::NotWritable { segment } => write!(
                f,
                "segment {segment}: initially active page is read-only, \
                 characteristics could never be calibrated"
            ),
        }
    }
}

impl core::error::Error for RegistryError {}

impl From<LayoutError> for RegistryError {
    fn from(e: LayoutError) -> Self {
        Self::Layout(e)
    }
}

/// A typed handle to one registered entry: the vECU-side accessor
/// that reads/writes the entry's value at its assigned address
/// without hand-computing offsets.
///
/// For a **measurement**, call [`Handle::set`] from the sim loop
/// (under the shared-slave lock) before triggering the entry's event.
/// For a **characteristic**, call [`Handle::get`] to read the value
/// the sim sees — through the ECU-access page, so master-driven page
/// switches and sync-pointed calibration writes behave as declared.
#[derive(Debug, Clone, Copy)]
pub struct Handle<T> {
    address: u32,
    _value: core::marker::PhantomData<fn() -> T>,
}

impl<T: XcpValue> Handle<T> {
    /// A handle bound at an explicitly known address — the vECU
    /// binding surface for entries taken from a **parsed** A2L
    /// (REQ_0010): the description's measurements/characteristics
    /// carry name, address, and datatype; a vECU mimicking that file
    /// binds its typed handles at those addresses. Registry-assigned
    /// entries hand out validated handles instead; an address that
    /// falls outside the built layout simply errors on access.
    pub fn at(address: u32) -> Self {
        handle(address)
    }

    /// The assigned virtual address of the entry.
    pub fn address(&self) -> u32 {
        self.address
    }

    /// Writes the value at the entry's address (little-endian),
    /// through the memory's write path — the sim-loop update for
    /// measurements.
    pub fn set<M: Memory>(&self, slave: &mut Slave<M>, value: T) -> Result<(), WriteError> {
        slave.memory_mut().write(self.address, &value.to_le())
    }

    /// Reads the value at the entry's address through the
    /// **ECU-access** view ([`Memory::ecu_read`]) — what the sim
    /// (and DAQ sampling) sees.
    pub fn get<M: Memory>(&self, slave: &Slave<M>) -> Result<T, OutOfRange> {
        let mut buf = vec![0u8; T::SCALAR.size() as usize];
        slave.memory().ecu_read(self.address, &mut buf)?;
        Ok(T::from_le(&buf))
    }
}

/// The registration collector: declare segments and event channels,
/// register typed measurements and characteristics, then
/// [`Registry::build_slave`] and hand the same registry to the A2L
/// generator.
#[derive(Debug, Default)]
pub struct Registry {
    segments: Vec<SegmentDecl>,
    events: Vec<EventChannel>,
    measurements: Vec<EntryInfo>,
    characteristics: Vec<EntryInfo>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Declares one segment (validated eagerly with the same rules as
    /// [`crate::SegmentedMemoryBuilder::build`], so registration and
    /// [`Self::build_slave`] cannot fail on layout later).
    pub fn segment(
        &mut self,
        number: u8,
        base: u32,
        length: u32,
        pages: Vec<PageSpec>,
    ) -> Result<(), RegistryError> {
        if length == 0 {
            return Err(LayoutError::ZeroLength { segment: number }.into());
        }
        if u64::from(base) + u64::from(length) > 1 << 32 {
            return Err(LayoutError::AddressOverflow { segment: number }.into());
        }
        if pages.is_empty() {
            return Err(LayoutError::NoPages { segment: number }.into());
        }
        for (p, page) in pages.iter().enumerate() {
            if let Some(contents) = &page.contents
                && contents.len() as u64 != u64::from(length)
            {
                return Err(LayoutError::PageContentsLengthMismatch {
                    segment: number,
                    page: p,
                }
                .into());
            }
        }
        for earlier in &self.segments {
            if earlier.number == number {
                return Err(LayoutError::DuplicateSegmentNumber { segment: number }.into());
            }
            let (a, b) = (u64::from(earlier.base), u64::from(base));
            if a < b + u64::from(length) && b < a + u64::from(earlier.length) {
                return Err(LayoutError::OverlappingSegments {
                    first: earlier.number,
                    second: number,
                }
                .into());
            }
        }
        self.segments.push(SegmentDecl {
            number,
            base,
            length,
            pages,
            cursor: 0,
        });
        Ok(())
    }

    /// Declares one DAQ event channel. Dense ids from 0 are
    /// recommended: GET_DAQ_PROCESSOR_INFO advertises the declared
    /// *count* as MAX_EVENT_CHANNEL.
    pub fn event(&mut self, id: u16, name: impl Into<String>) -> Result<(), RegistryError> {
        if self.events.iter().any(|e| e.id == id) {
            return Err(RegistryError::DuplicateEvent { event: id });
        }
        self.events.push(EventChannel::new(id, name));
        Ok(())
    }

    /// Registers a measurement of type `T` in `segment`, sampled on
    /// the given event channels (A2L DAQ_EVENT linkage; may be
    /// empty for poll-only values), with default metadata.
    pub fn measurement<T: XcpValue>(
        &mut self,
        name: &str,
        segment: u8,
        events: &[u16],
    ) -> Result<Handle<T>, RegistryError> {
        self.measurement_with(name, segment, events, EntryOptions::default())
    }

    /// Registers a measurement with explicit metadata.
    pub fn measurement_with<T: XcpValue>(
        &mut self,
        name: &str,
        segment: u8,
        events: &[u16],
        options: EntryOptions,
    ) -> Result<Handle<T>, RegistryError> {
        for &event in events {
            if !self.events.iter().any(|e| e.id == event) {
                return Err(RegistryError::UnknownEvent { event });
            }
        }
        let entry = self.lay_out(name, T::SCALAR, segment, events.to_vec(), options)?;
        let address = entry.address;
        self.measurements.push(entry);
        Ok(handle(address))
    }

    /// Registers a characteristic (calibratable value) of type `T` in
    /// `segment`, with default metadata. The segment's initially
    /// active page must be writable ([`PageAccess::ReadWrite`]) —
    /// typically a RAM working page in front of a read-only reference
    /// page.
    pub fn characteristic<T: XcpValue>(
        &mut self,
        name: &str,
        segment: u8,
    ) -> Result<Handle<T>, RegistryError> {
        self.characteristic_with(name, segment, EntryOptions::default())
    }

    /// Registers a characteristic with explicit metadata.
    pub fn characteristic_with<T: XcpValue>(
        &mut self,
        name: &str,
        segment: u8,
        options: EntryOptions,
    ) -> Result<Handle<T>, RegistryError> {
        let decl = self
            .segments
            .iter()
            .find(|s| s.number == segment)
            .ok_or(RegistryError::UnknownSegment { segment })?;
        if decl.pages[0].access != PageAccess::ReadWrite {
            return Err(RegistryError::NotWritable { segment });
        }
        let entry = self.lay_out(name, T::SCALAR, segment, Vec::new(), options)?;
        let address = entry.address;
        self.characteristics.push(entry);
        Ok(handle(address))
    }

    /// Validates the name and assigns the next aligned address in the
    /// segment.
    fn lay_out(
        &mut self,
        name: &str,
        scalar: Scalar,
        segment: u8,
        events: Vec<u16>,
        options: EntryOptions,
    ) -> Result<EntryInfo, RegistryError> {
        if !valid_ident(name) {
            return Err(RegistryError::InvalidName { name: name.into() });
        }
        if self
            .measurements
            .iter()
            .chain(&self.characteristics)
            .any(|e| e.name == name)
        {
            return Err(RegistryError::DuplicateName { name: name.into() });
        }
        let decl = self
            .segments
            .iter_mut()
            .find(|s| s.number == segment)
            .ok_or(RegistryError::UnknownSegment { segment })?;
        let size = scalar.size();
        // Align the cursor up to the scalar size (1/2/4/8, so the
        // u64 arithmetic never overflows for u32 inputs).
        let aligned = u64::from(decl.cursor).div_ceil(u64::from(size)) * u64::from(size);
        if aligned + u64::from(size) > u64::from(decl.length) {
            return Err(RegistryError::SegmentOverflow {
                segment,
                name: name.into(),
            });
        }
        // Fits within the segment length, so this stays in u32 range.
        decl.cursor = (aligned + u64::from(size)) as u32;
        let (default_lower, default_upper) = scalar.default_limits();
        let (lower_limit, upper_limit) = options.limits.unwrap_or((default_lower, default_upper));
        Ok(EntryInfo {
            name: name.into(),
            scalar,
            segment,
            address: decl.base + aligned as u32,
            events,
            unit: options.unit,
            lower_limit,
            upper_limit,
            conversion: options.conversion,
        })
    }

    /// The declared segments, in declaration order.
    pub fn segments(&self) -> &[SegmentDecl] {
        &self.segments
    }

    /// The declared event channels, in declaration order.
    pub fn events(&self) -> &[EventChannel] {
        &self.events
    }

    /// The registered measurements, in registration order.
    pub fn measurements(&self) -> &[EntryInfo] {
        &self.measurements
    }

    /// The registered characteristics, in registration order.
    pub fn characteristics(&self) -> &[EntryInfo] {
        &self.characteristics
    }

    /// Builds the [`SegmentedMemory`] and the [`Slave`] over it from
    /// the declarations — infallible because every declaration was
    /// validated when it was made.
    pub fn build_slave(&self) -> Slave<SegmentedMemory> {
        let mut builder = SegmentedMemory::builder();
        for seg in &self.segments {
            builder = builder.segment(seg.number, seg.base, seg.length, seg.pages.clone());
        }
        let memory = builder
            .build()
            .expect("segment declarations were validated at registration time");
        Slave::with_events(memory, self.events.clone())
    }
}

fn handle<T: XcpValue>(address: u32) -> Handle<T> {
    Handle {
        address,
        _value: core::marker::PhantomData,
    }
}

/// A2L identifier: `[A-Za-z_][A-Za-z0-9_]*`.
fn valid_ident(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}
