//! The ASAM segment/page virtual memory model (ADR_0003, ADR_0004).
//!
//! The 32-bit virtual address space (address extension 0) is organized
//! as declared segments; each segment owns N pages, byte buffers of
//! the segment's length with a per-page access permission. One page
//! per segment is active and serves all accesses — ISSUE_0004 splits
//! that single selector into independent ECU-access and XCP-access
//! selectors, which is why "which page serves this access" lives in
//! one place ([`Segment::active_page`]).

use crate::memory::{Memory, OutOfRange, WriteError};

/// Access permission of one calibration page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageAccess {
    /// ROM/FLASH-like reference page: XCP writes are rejected with
    /// `ERR_WRITE_PROTECTED`.
    ReadOnly,
    /// RAM-like working page: readable and writable.
    ReadWrite,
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
        }
    }
}

impl core::error::Error for LayoutError {}

/// One calibration page: a ruxcp-owned buffer of the segment's length
/// with its access permission.
#[derive(Debug)]
struct Page {
    access: PageAccess,
    data: Vec<u8>,
}

/// One ASAM segment: an address container with N pages.
#[derive(Debug)]
struct Segment {
    base: u32,
    length: u32,
    pages: Vec<Page>,
    /// Index of the page serving accesses. A single selector for now;
    /// ISSUE_0004 splits it into ECU-access and XCP-access selectors.
    active: usize,
}

impl Segment {
    /// The page serving this access. ISSUE_0004 parameterizes this by
    /// accessor (ECU vs XCP) — keep every access resolution routed
    /// through here.
    fn active_page(&self) -> &Page {
        &self.pages[self.active]
    }

    fn active_page_mut(&mut self) -> &mut Page {
        &mut self.pages[self.active]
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
}

impl Memory for SegmentedMemory {
    fn read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange> {
        let (i, offset) = self.resolve(addr, buf.len())?;
        let data = &self.segments[i].active_page().data;
        buf.copy_from_slice(&data[offset..offset + buf.len()]);
        Ok(())
    }

    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), WriteError> {
        let (i, offset) = self.resolve(addr, data.len())?;
        let page = self.segments[i].active_page_mut();
        if page.access == PageAccess::ReadOnly {
            return Err(WriteError::WriteProtected);
        }
        page.data[offset..offset + data.len()].copy_from_slice(data);
        Ok(())
    }
}

struct SegmentSpec {
    number: u8,
    base: u32,
    length: u32,
    pages: Vec<PageSpec>,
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
    pub fn segment(mut self, number: u8, base: u32, length: u32, pages: Vec<PageSpec>) -> Self {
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
        let mut segments = Vec::with_capacity(self.specs.len());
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
            let mut pages = Vec::with_capacity(spec.pages.len());
            for (p, page) in spec.pages.iter().enumerate() {
                let data = match &page.contents {
                    Some(contents) if contents.len() as u64 != u64::from(spec.length) => {
                        return Err(LayoutError::PageContentsLengthMismatch {
                            segment: spec.number,
                            page: p,
                        });
                    }
                    Some(contents) => contents.clone(),
                    None => vec![0u8; spec.length as usize],
                };
                pages.push(Page {
                    access: page.access,
                    data,
                });
            }
            segments.push(Segment {
                base: spec.base,
                length: spec.length,
                pages,
                active: 0,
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
