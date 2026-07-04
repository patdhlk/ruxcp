//! The ASAM segment/page virtual memory model (ADR_0003, ADR_0004).
//!
//! The 32-bit virtual address space (address extension 0) is organized
//! as declared segments; each segment owns N pages, byte buffers of
//! the segment's length with a per-page access permission. Each
//! segment tracks independent ECU-access and XCP-access active-page
//! selectors (ADR_0004): the XCP command path resolves through the
//! XCP selector (the [`Memory`] impl), the vECU binding through the
//! ECU selector ([`SegmentedMemory::ecu_read`]).

use crate::memory::{
    Accessor, Memory, OutOfRange, PageError, SegmentInfo, WriteError, WriteTarget,
};

/// Access permission of one calibration page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageAccess {
    /// ROM/FLASH-like reference page: XCP writes are rejected with
    /// `ERR_WRITE_PROTECTED`.
    ReadOnly,
    /// RAM-like working page: readable and writable.
    ReadWrite,
}

/// User-supplied storage backing a single calibration page — the
/// region-granular escape hatch ADR_0003 promises (REQ_0003): back one
/// page with your own buffer (e.g. zero-copy onto an existing sim's
/// state) while every other page stays ruxcp-owned and page switching,
/// permissions, COPY_CAL_PAGE, the pending-write overlay, and DAQ
/// sampling all keep working uniformly over it.
///
/// Contract: [`Self::read`] and [`Self::write`] are always called with
/// `offset + slice.len() <= self.len()`. [`crate::SegmentedMemory`]
/// resolves and bounds-checks every access against the declared segment
/// length *before* delegating, so both are infallible within those
/// bounds — an implementor may index its buffer directly. Writes take
/// `&mut self`; a region shared with a sim thread keeps its own interior
/// mutability (e.g. an `Arc<Mutex<..>>`). `Send` is required so a
/// user-backed memory still serves under `SharedSlave`.
pub trait MemoryRegion: Send {
    /// The region's length in bytes. It must equal the declared segment
    /// length; a mismatch is a build-time
    /// [`LayoutError::RegionLengthMismatch`].
    fn len(&self) -> usize;

    /// Whether the region is empty (length zero). Zero-length segments
    /// are rejected at build time, so this is never true for a region
    /// that reaches [`SegmentedMemory`].
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reads `buf.len()` bytes starting at byte `offset` within the
    /// region into `buf`. Called only with `offset + buf.len() <=`
    /// [`Self::len`].
    fn read(&self, offset: usize, buf: &mut [u8]);

    /// Writes `data` starting at byte `offset` within the region.
    /// Called only with `offset + data.len() <=` [`Self::len`], and
    /// only after the targeted page's permission was checked, so it
    /// cannot fail.
    fn write(&mut self, offset: usize, data: &[u8]);
}

/// Backing storage of one calibration page: a ruxcp-owned contiguous
/// buffer (the common case) or user-supplied storage behind a
/// [`MemoryRegion`]. The owned variant is a plain `Vec<u8>` reached by
/// direct slice access — no dynamic dispatch on the hot read/write/DAQ
/// path; only user-backed pages pay one virtual call per access.
enum PageStore {
    /// ruxcp-owned bytes of the segment's length.
    Owned(Vec<u8>),
    /// User storage, one virtual call per access.
    User(Box<dyn MemoryRegion>),
}

impl PageStore {
    /// Reads into `buf` at byte `offset`; the caller guarantees the
    /// range is within the page.
    fn read_into(&self, offset: usize, buf: &mut [u8]) {
        match self {
            Self::Owned(v) => buf.copy_from_slice(&v[offset..offset + buf.len()]),
            Self::User(r) => r.read(offset, buf),
        }
    }

    /// Writes `data` at byte `offset`; the caller guarantees the range
    /// is within the page and the page is writable.
    fn write_from(&mut self, offset: usize, data: &[u8]) {
        match self {
            Self::Owned(v) => v[offset..offset + data.len()].copy_from_slice(data),
            Self::User(r) => r.write(offset, data),
        }
    }

    /// The whole page as a fresh buffer — how COPY_CAL_PAGE reads its
    /// source, through the trait when the source is user-backed.
    fn to_vec(&self) -> Vec<u8> {
        match self {
            Self::Owned(v) => v.clone(),
            Self::User(r) => {
                let mut buf = vec![0u8; r.len()];
                r.read(0, &mut buf);
                buf
            }
        }
    }
}

impl core::fmt::Debug for PageStore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Owned(v) => f.debug_tuple("Owned").field(v).finish(),
            Self::User(r) => f
                .debug_struct("User")
                .field("len", &r.len())
                .finish_non_exhaustive(),
        }
    }
}

/// Declaration of one page inside a segment: its access permission
/// and optional initial contents (zero-filled when omitted). Initial
/// contents must match the segment length exactly.
#[derive(Debug, Clone)]
pub struct PageSpec {
    /// Access permission of the page.
    pub access: PageAccess,
    /// Initial contents; zero-filled when `None`.
    pub contents: Option<Vec<u8>>,
}

impl PageSpec {
    /// A zero-filled page with the given access permission.
    pub fn blank(access: PageAccess) -> Self {
        Self {
            access,
            contents: None,
        }
    }

    /// A page initialized with `contents` (length must equal the
    /// segment length, checked by [`SegmentedMemoryBuilder::build`]).
    pub fn initialized(access: PageAccess, contents: Vec<u8>) -> Self {
        Self {
            access,
            contents: Some(contents),
        }
    }
}

/// Declaration of one page for [`SegmentedMemoryBuilder::segment_backed`]:
/// either a ruxcp-owned page ([`PageSpec`]) or one backed by user
/// storage through a [`MemoryRegion`]. A single segment may mix both —
/// e.g. a ruxcp-owned ROM reference page in front of a user-backed RAM
/// working page.
///
/// Unlike [`PageSpec`], this is not `Clone`: a boxed [`MemoryRegion`]
/// has no general clone, which is why the [`crate::Registry`] path
/// (which clones page declarations to build both the slave and the A2L)
/// stays on `PageSpec` and this variant plugs in only through the
/// builder.
pub enum PageDecl {
    /// A ruxcp-owned page.
    Owned(PageSpec),
    /// A user-backed page: its access permission and the storage.
    Backed {
        /// Access permission of the page.
        access: PageAccess,
        /// User storage; its length must equal the segment length.
        region: Box<dyn MemoryRegion>,
    },
}

impl PageDecl {
    /// A ruxcp-owned page from a [`PageSpec`].
    pub fn owned(spec: PageSpec) -> Self {
        Self::Owned(spec)
    }

    /// A page backed by user storage with the given access permission.
    pub fn backed(access: PageAccess, region: Box<dyn MemoryRegion>) -> Self {
        Self::Backed { access, region }
    }
}

impl From<PageSpec> for PageDecl {
    fn from(spec: PageSpec) -> Self {
        Self::Owned(spec)
    }
}

/// A segment declaration is invalid; nothing is built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutError {
    /// Two segments were declared with the same segment number.
    DuplicateSegmentNumber { segment: u8 },
    /// Two segments' address ranges intersect.
    OverlappingSegments { first: u8, second: u8 },
    /// The segment runs past the end of the 32-bit address space.
    AddressOverflow { segment: u8 },
    /// The segment has length zero.
    ZeroLength { segment: u8 },
    /// The segment declares no pages.
    NoPages { segment: u8 },
    /// A page's initial contents don't match the segment length.
    PageContentsLengthMismatch { segment: u8, page: usize },
    /// A user-backed page's [`MemoryRegion`] length doesn't match the
    /// segment length.
    RegionLengthMismatch { segment: u8, page: usize },
}

impl core::fmt::Display for LayoutError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match *self {
            Self::DuplicateSegmentNumber { segment } => {
                write!(f, "segment number {segment} is declared twice")
            }
            Self::OverlappingSegments { first, second } => {
                write!(
                    f,
                    "segments {first} and {second} overlap in the address space"
                )
            }
            Self::AddressOverflow { segment } => {
                write!(f, "segment {segment} runs past the 32-bit address space")
            }
            Self::ZeroLength { segment } => write!(f, "segment {segment} has length zero"),
            Self::NoPages { segment } => write!(f, "segment {segment} declares no pages"),
            Self::PageContentsLengthMismatch { segment, page } => write!(
                f,
                "segment {segment} page {page}: initial contents don't match the segment length"
            ),
            Self::RegionLengthMismatch { segment, page } => write!(
                f,
                "segment {segment} page {page}: user region length doesn't match the segment length"
            ),
        }
    }
}

impl core::error::Error for LayoutError {}

/// One calibration page: its access permission and backing storage
/// (ruxcp-owned or user-supplied — see [`PageStore`]).
#[derive(Debug)]
struct Page {
    access: PageAccess,
    store: PageStore,
}

/// One ASAM segment: an address container with N pages and one
/// active-page selector per accessor.
#[derive(Debug)]
struct Segment {
    /// The declared ASAM segment number (PAG commands address
    /// segments by this, not by declaration order).
    number: u8,
    base: u32,
    length: u32,
    pages: Vec<Page>,
    /// Index of the page serving ECU-side (vECU binding) accesses.
    ecu_page: usize,
    /// Index of the page serving XCP-side (command path) accesses.
    xcp_page: usize,
}

impl Segment {
    fn selector(&self, accessor: Accessor) -> usize {
        match accessor {
            Accessor::Ecu => self.ecu_page,
            Accessor::Xcp => self.xcp_page,
        }
    }

    /// The page serving an access by `accessor` — every access
    /// resolution routes through here.
    fn active_page(&self, accessor: Accessor) -> &Page {
        &self.pages[self.selector(accessor)]
    }

    fn active_page_mut(&mut self, accessor: Accessor) -> &mut Page {
        let i = self.selector(accessor);
        &mut self.pages[i]
    }
}

/// The slave's virtual address space, built from declared segments.
#[derive(Debug)]
pub struct SegmentedMemory {
    segments: Vec<Segment>,
}

impl SegmentedMemory {
    /// Starts declaring segments; finish with
    /// [`SegmentedMemoryBuilder::build`].
    pub fn builder() -> SegmentedMemoryBuilder {
        SegmentedMemoryBuilder { specs: Vec::new() }
    }

    /// Resolves an access of `len` bytes at virtual address `addr` to
    /// (segment index, offset). The whole access must fall inside one
    /// segment; crossing a segment boundary — even into an adjacent
    /// segment — or touching undeclared addresses is out of range.
    fn resolve(&self, addr: u32, len: usize) -> Result<(usize, usize), OutOfRange> {
        let start = u64::from(addr);
        let end = start + len as u64;
        for (i, seg) in self.segments.iter().enumerate() {
            let base = u64::from(seg.base);
            if start >= base && end <= base + u64::from(seg.length) {
                return Ok((i, (addr - seg.base) as usize));
            }
        }
        Err(OutOfRange)
    }

    /// Reads through the active page of the given accessor.
    fn read_via(&self, accessor: Accessor, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange> {
        let (i, offset) = self.resolve(addr, buf.len())?;
        self.segments[i]
            .active_page(accessor)
            .store
            .read_into(offset, buf);
        Ok(())
    }

    /// Reads `buf.len()` bytes at `addr` through the **ECU-access**
    /// page selectors — the vECU-facing read path. The XCP command
    /// path reads through [`Memory::read`] (XCP selectors) instead.
    pub fn ecu_read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange> {
        self.read_via(Accessor::Ecu, addr, buf)
    }

    /// The segment with the declared ASAM number `number`.
    fn segment_mut(&mut self, number: u8) -> Result<&mut Segment, PageError> {
        self.segments
            .iter_mut()
            .find(|s| s.number == number)
            .ok_or(PageError::SegmentNotValid)
    }

    fn segment(&self, number: u8) -> Result<&Segment, PageError> {
        self.segments
            .iter()
            .find(|s| s.number == number)
            .ok_or(PageError::SegmentNotValid)
    }
}

/// Switches one segment's selector for `accessor` to `page`,
/// assuming `page` was already validated against the segment.
fn switch(seg: &mut Segment, accessor: Accessor, page: u8) {
    match accessor {
        Accessor::Ecu => seg.ecu_page = usize::from(page),
        Accessor::Xcp => seg.xcp_page = usize::from(page),
    }
}

impl Memory for SegmentedMemory {
    fn read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange> {
        self.read_via(Accessor::Xcp, addr, buf)
    }

    fn ecu_read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange> {
        SegmentedMemory::ecu_read(self, addr, buf)
    }

    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), WriteError> {
        let (i, offset) = self.resolve(addr, data.len())?;
        let page = self.segments[i].active_page_mut(Accessor::Xcp);
        if page.access == PageAccess::ReadOnly {
            return Err(WriteError::WriteProtected);
        }
        page.store.write_from(offset, data);
        Ok(())
    }

    fn resolve_write(&self, addr: u32, len: usize) -> Result<WriteTarget, WriteError> {
        let (i, _) = self.resolve(addr, len)?;
        let seg = &self.segments[i];
        if seg.active_page(Accessor::Xcp).access == PageAccess::ReadOnly {
            return Err(WriteError::WriteProtected);
        }
        // Selectors are only ever set from u8 page numbers.
        Ok(WriteTarget::pinned(seg.number, seg.xcp_page as u8))
    }

    fn write_pinned(
        &mut self,
        target: WriteTarget,
        addr: u32,
        data: &[u8],
    ) -> Result<(), WriteError> {
        let Some((_, page)) = target.segment_page else {
            return self.write(addr, data);
        };
        let (i, offset) = self.resolve(addr, data.len())?;
        let page = self.segments[i]
            .pages
            .get_mut(usize::from(page))
            .ok_or(WriteError::OutOfRange)?;
        if page.access == PageAccess::ReadOnly {
            return Err(WriteError::WriteProtected);
        }
        page.store.write_from(offset, data);
        Ok(())
    }

    fn set_page(&mut self, accessor: Accessor, segment: u8, page: u8) -> Result<(), PageError> {
        let seg = self.segment_mut(segment)?;
        if usize::from(page) >= seg.pages.len() {
            return Err(PageError::PageNotValid);
        }
        switch(seg, accessor, page);
        Ok(())
    }

    fn set_page_all(&mut self, accessor: Accessor, page: u8) -> Result<(), PageError> {
        // Validate first so either every segment switches or none.
        if self
            .segments
            .iter()
            .any(|s| usize::from(page) >= s.pages.len())
        {
            return Err(PageError::PageNotValid);
        }
        for seg in &mut self.segments {
            switch(seg, accessor, page);
        }
        Ok(())
    }

    fn get_page(&self, accessor: Accessor, segment: u8) -> Result<u8, PageError> {
        // Selectors are only ever set from u8 page numbers, so the
        // index always fits back into one.
        Ok(self.segment(segment)?.selector(accessor) as u8)
    }

    fn copy_page(
        &mut self,
        src_segment: u8,
        src_page: u8,
        dst_segment: u8,
        dst_page: u8,
    ) -> Result<(), PageError> {
        let src_seg = self.segment(src_segment)?;
        let src_len = src_seg.length;
        let data = src_seg
            .pages
            .get(usize::from(src_page))
            .ok_or(PageError::PageNotValid)?
            .store
            .to_vec();
        let dst_seg = self.segment_mut(dst_segment)?;
        // All pages of one segment are length-equal by construction;
        // across segments only equal-length pairs form a valid copy.
        if dst_seg.length != src_len {
            return Err(PageError::SegmentNotValid);
        }
        let dst = dst_seg
            .pages
            .get_mut(usize::from(dst_page))
            .ok_or(PageError::PageNotValid)?;
        if dst.access == PageAccess::ReadOnly {
            return Err(PageError::WriteProtected);
        }
        dst.store.write_from(0, &data);
        Ok(())
    }

    fn segment_count(&self) -> u8 {
        // Segment numbers are u8 and unique, so at most 256 exist;
        // saturate the count into the protocol's u8 field.
        u8::try_from(self.segments.len()).unwrap_or(u8::MAX)
    }

    fn segment_info(&self, segment: u8) -> Option<SegmentInfo> {
        let seg = self.segment(segment).ok()?;
        Some(SegmentInfo {
            base: seg.base,
            length: seg.length,
            pages: u8::try_from(seg.pages.len()).unwrap_or(u8::MAX),
        })
    }
}

struct SegmentSpec {
    number: u8,
    base: u32,
    length: u32,
    pages: Vec<PageDecl>,
}

/// Collects segment declarations and validates them into a
/// [`SegmentedMemory`].
pub struct SegmentedMemoryBuilder {
    specs: Vec<SegmentSpec>,
}

impl SegmentedMemoryBuilder {
    /// Declares one segment: its ASAM segment number, base address and
    /// length in the virtual address space, and its pages (the first
    /// declared page starts active).
    pub fn segment(self, number: u8, base: u32, length: u32, pages: Vec<PageSpec>) -> Self {
        self.segment_backed(
            number,
            base,
            length,
            pages.into_iter().map(PageDecl::Owned).collect(),
        )
    }

    /// Declares one segment whose pages may mix ruxcp-owned and
    /// user-backed storage ([`PageDecl`]) — the region-granular escape
    /// hatch of ADR_0003. Same layout validation as [`Self::segment`],
    /// plus each user-backed page's [`MemoryRegion`] length must equal
    /// the segment length ([`LayoutError::RegionLengthMismatch`]).
    pub fn segment_backed(
        mut self,
        number: u8,
        base: u32,
        length: u32,
        pages: Vec<PageDecl>,
    ) -> Self {
        self.specs.push(SegmentSpec {
            number,
            base,
            length,
            pages,
        });
        self
    }

    /// Validates the declared layout and builds the memory.
    pub fn build(self) -> Result<SegmentedMemory, LayoutError> {
        // Segment-level validation over references first: it needs
        // pairwise access to every declaration (duplicate numbers,
        // overlapping ranges), and all it reads is Copy metadata.
        for (i, spec) in self.specs.iter().enumerate() {
            if spec.length == 0 {
                return Err(LayoutError::ZeroLength {
                    segment: spec.number,
                });
            }
            if u64::from(spec.base) + u64::from(spec.length) > 1 << 32 {
                return Err(LayoutError::AddressOverflow {
                    segment: spec.number,
                });
            }
            if spec.pages.is_empty() {
                return Err(LayoutError::NoPages {
                    segment: spec.number,
                });
            }
            for earlier in &self.specs[..i] {
                if earlier.number == spec.number {
                    return Err(LayoutError::DuplicateSegmentNumber {
                        segment: spec.number,
                    });
                }
                if ranges_overlap(earlier, spec) {
                    return Err(LayoutError::OverlappingSegments {
                        first: earlier.number,
                        second: spec.number,
                    });
                }
            }
        }
        // Construction pass consumes the declarations so user-backed
        // regions move (rather than clone) into their pages.
        let mut segments = Vec::with_capacity(self.specs.len());
        for spec in self.specs {
            let mut pages = Vec::with_capacity(spec.pages.len());
            for (p, page) in spec.pages.into_iter().enumerate() {
                let (access, store) = match page {
                    PageDecl::Owned(PageSpec { access, contents }) => {
                        let data = match contents {
                            Some(contents) if contents.len() as u64 != u64::from(spec.length) => {
                                return Err(LayoutError::PageContentsLengthMismatch {
                                    segment: spec.number,
                                    page: p,
                                });
                            }
                            Some(contents) => contents,
                            None => vec![0u8; spec.length as usize],
                        };
                        (access, PageStore::Owned(data))
                    }
                    PageDecl::Backed { access, region } => {
                        if region.len() as u64 != u64::from(spec.length) {
                            return Err(LayoutError::RegionLengthMismatch {
                                segment: spec.number,
                                page: p,
                            });
                        }
                        (access, PageStore::User(region))
                    }
                };
                pages.push(Page { access, store });
            }
            segments.push(Segment {
                number: spec.number,
                base: spec.base,
                length: spec.length,
                pages,
                // Both selectors start on the first declared page.
                ecu_page: 0,
                xcp_page: 0,
            });
        }
        Ok(SegmentedMemory { segments })
    }
}

fn ranges_overlap(a: &SegmentSpec, b: &SegmentSpec) -> bool {
    let (a_start, a_end) = (u64::from(a.base), u64::from(a.base) + u64::from(a.length));
    let (b_start, b_end) = (u64::from(b.base), u64::from(b.base) + u64::from(b.length));
    a_start < b_end && b_start < a_end
}
