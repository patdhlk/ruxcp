//! Memory seam between the command handlers and whatever backs the
//! virtual address space.
//!
//! ISSUE_0003 replaces [`StubMemory`] with the real ASAM segment/page
//! model (ADR_0003/ADR_0004); command handlers only ever go through
//! the [`Memory`] trait, so they stay untouched by that swap.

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

/// Read access to the slave's virtual address space.
pub trait Memory {
    /// Reads `buf.len()` bytes starting at virtual address `addr`.
    fn read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange>;
}

/// A single byte buffer registered at a base address in the virtual
/// address space (the ISSUE_0001 tracer-bullet memory model).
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
}
