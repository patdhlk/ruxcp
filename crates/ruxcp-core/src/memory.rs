//! Memory seam between the command handlers and whatever backs the
//! virtual address space.
//!
//! ISSUE_0003 replaces [`StubMemory`] with the real ASAM segment/page
//! model (ADR_0003/ADR_0004); command handlers only ever go through
//! the [`Memory`] trait, so they stay untouched by that swap.

/// Which side's active-page selector an access resolves through:
/// the vECU binding reads via [`Accessor::Ecu`], the XCP command
/// path (UPLOAD/DOWNLOAD/...) via [`Accessor::Xcp`] — matching the
/// SET_CAL_PAGE mode bits 0x01 (ECU) and 0x02 (XCP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accessor {
    /// The simulation side (vECU binding).
    Ecu,
    /// The XCP master side (command path).
    Xcp,
}

/// A calibration page operation (PAG command group) failed; command
/// handlers map the variants to distinct XCP error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageError {
    /// No segment with the given number (`ERR_SEGMENT_NOT_VALID`).
    SegmentNotValid,
    /// The segment has no such page (`ERR_PAGE_NOT_VALID`).
    PageNotValid,
    /// The destination page is read-only (`ERR_WRITE_PROTECTED`).
    WriteProtected,
}

impl core::fmt::Display for PageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::SegmentNotValid => f.write_str("no segment with this number"),
            Self::PageNotValid => f.write_str("the segment has no such page"),
            Self::WriteProtected => f.write_str("the destination page is read-only"),
        }
    }
}

impl core::error::Error for PageError {}

/// The declared shape of one segment, served to GET_SEGMENT_INFO.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentInfo {
    /// Base address in the virtual address space.
    pub base: u32,
    /// Length in bytes.
    pub length: u32,
    /// Number of pages (MAX_PAGES).
    pub pages: u8,
}

/// An access touched an address not backed by the region; command
/// handlers map this to `ERR_OUT_OF_RANGE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfRange;

impl core::fmt::Display for OutOfRange {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("address range is not backed by the memory region")
    }
}

impl core::error::Error for OutOfRange {}

/// A write access failed; command handlers map the variants to
/// distinct XCP error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteError {
    /// The write touched an address not backed by the memory
    /// (`ERR_OUT_OF_RANGE`).
    OutOfRange,
    /// The write targeted a read-only page (`ERR_WRITE_PROTECTED`).
    WriteProtected,
}

impl core::fmt::Display for WriteError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::OutOfRange => f.write_str("address range is not backed by the memory region"),
            Self::WriteProtected => f.write_str("the targeted page is read-only"),
        }
    }
}

impl core::error::Error for WriteError {}

impl From<OutOfRange> for WriteError {
    fn from(_: OutOfRange) -> Self {
        Self::OutOfRange
    }
}

/// Where a validated XCP write will land, resolved at command time:
/// queued calibration writes bind to the segment and page they
/// resolved to when the command was accepted (REQ_0006), so a page
/// switch between acknowledgment and the vECU's sync point cannot
/// redirect them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WriteTarget {
    /// `(declared segment number, page index)`, or `None` for
    /// memories without pages.
    pub(crate) segment_page: Option<(u8, u8)>,
}

impl WriteTarget {
    /// The target in a memory without pages (like [`StubMemory`]).
    pub fn unpaged() -> Self {
        Self { segment_page: None }
    }

    /// A target pinned to page index `page` of the segment declared
    /// with number `segment`.
    pub fn pinned(segment: u8, page: u8) -> Self {
        Self {
            segment_page: Some((segment, page)),
        }
    }
}

/// Read and write access to the slave's virtual address space, plus
/// the calibration page operations of the PAG command group.
///
/// The page operations have honest defaults for memories that
/// declare no segments (like [`StubMemory`]): every segment lookup
/// fails with [`PageError::SegmentNotValid`].
pub trait Memory {
    /// Reads `buf.len()` bytes starting at virtual address `addr`.
    fn read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange>;

    /// Reads like [`Self::read`] but through the **ECU-side** view of
    /// the memory — the path DAQ sampling takes on the sim thread
    /// (REQ_0005). Memories without per-accessor state (like
    /// [`StubMemory`]) have a single view, hence the default;
    /// [`crate::SegmentedMemory`] resolves through its ECU-access
    /// page selectors instead.
    fn ecu_read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange> {
        self.read(addr, buf)
    }

    /// Writes `data` starting at virtual address `addr`. On any
    /// error the memory is left unchanged.
    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), WriteError>;

    /// Resolves — without mutating anything — where a write of `len`
    /// bytes at `addr` through the XCP-side view would land right
    /// now. [`crate::Slave`] validates queued calibration writes with
    /// this at command time (REQ_0006): a write that would fail still
    /// gets its error response immediately, and a write that succeeds
    /// is pinned to the returned target for the sync-point apply.
    ///
    /// The default probes the address range with a read and answers
    /// [`WriteTarget::unpaged`]: correct for all-RAM memories like
    /// [`StubMemory`]. Memories with pages and write protection (like
    /// [`crate::SegmentedMemory`]) must override it to check the
    /// targeted page's permission and pin it.
    fn resolve_write(&self, addr: u32, len: usize) -> Result<WriteTarget, WriteError> {
        let mut probe = vec![0u8; len];
        self.read(addr, &mut probe)?;
        Ok(WriteTarget::unpaged())
    }

    /// Writes `data` at `addr` into the page pinned by `target` (a
    /// [`Self::resolve_write`] result), regardless of where the
    /// XCP-access page selector points *now* — queued writes land on
    /// the page the master targeted, not the page it later switched
    /// to. The default ignores the target and delegates to
    /// [`Self::write`]; memories with pages must override it.
    fn write_pinned(
        &mut self,
        target: WriteTarget,
        addr: u32,
        data: &[u8],
    ) -> Result<(), WriteError> {
        let _ = target;
        self.write(addr, data)
    }

    /// Switches the active page of `accessor` in the segment with
    /// the declared number `segment` to `page` (SET_CAL_PAGE).
    fn set_page(&mut self, accessor: Accessor, segment: u8, page: u8) -> Result<(), PageError> {
        let _ = (accessor, segment, page);
        Err(PageError::SegmentNotValid)
    }

    /// Switches the active page of `accessor` in **all** segments to
    /// `page` (SET_CAL_PAGE with the ALL-segments mode bit, 0x80).
    /// Either every segment is switched or none is.
    fn set_page_all(&mut self, accessor: Accessor, page: u8) -> Result<(), PageError> {
        let _ = (accessor, page);
        Err(PageError::SegmentNotValid)
    }

    /// The active page of `accessor` in the segment with the
    /// declared number `segment` (GET_CAL_PAGE).
    fn get_page(&self, accessor: Accessor, segment: u8) -> Result<u8, PageError> {
        let _ = (accessor, segment);
        Err(PageError::SegmentNotValid)
    }

    /// Copies the contents of one page onto another (COPY_CAL_PAGE),
    /// e.g. reference page onto working page. On any error the
    /// destination is left unchanged.
    fn copy_page(
        &mut self,
        src_segment: u8,
        src_page: u8,
        dst_segment: u8,
        dst_page: u8,
    ) -> Result<(), PageError> {
        let _ = (src_segment, src_page, dst_segment, dst_page);
        Err(PageError::SegmentNotValid)
    }

    /// Number of declared segments (GET_PAG_PROCESSOR_INFO's
    /// MAX_SEGMENT).
    fn segment_count(&self) -> u8 {
        0
    }

    /// The declared shape of the segment with number `segment`, or
    /// `None` if there is no such segment (GET_SEGMENT_INFO).
    fn segment_info(&self, segment: u8) -> Option<SegmentInfo> {
        let _ = segment;
        None
    }
}

/// A test/bring-up stub: a single byte buffer registered at a base
/// address in the virtual address space (the ISSUE_0001 tracer-bullet
/// memory model).
///
/// It declares no segments and enforces no page permissions — every
/// byte is plain RAM, readable and writable. Real deployments use
/// [`crate::SegmentedMemory`]; this type exists for protocol tests and
/// first-contact bring-up only, and is deliberately not re-exported
/// by the `ruxcp` facade.
pub struct StubMemory {
    base: u32,
    data: Vec<u8>,
}

impl StubMemory {
    /// Creates a region covering `base .. base + data.len()`.
    pub fn new(base: u32, data: Vec<u8>) -> Self {
        Self { base, data }
    }
}

impl Memory for StubMemory {
    fn read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange> {
        let offset = addr.checked_sub(self.base).ok_or(OutOfRange)? as usize;
        let end = offset.checked_add(buf.len()).ok_or(OutOfRange)?;
        let src = self.data.get(offset..end).ok_or(OutOfRange)?;
        buf.copy_from_slice(src);
        Ok(())
    }

    /// All-RAM semantics: every backed byte is writable.
    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), WriteError> {
        let offset = addr.checked_sub(self.base).ok_or(OutOfRange)? as usize;
        let end = offset.checked_add(data.len()).ok_or(OutOfRange)?;
        let dst = self.data.get_mut(offset..end).ok_or(OutOfRange)?;
        dst.copy_from_slice(data);
        Ok(())
    }
}
