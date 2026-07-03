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

/// Read and write access to the slave's virtual address space.
pub trait Memory {
    /// Reads `buf.len()` bytes starting at virtual address `addr`.
    fn read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange>;

    /// Writes `data` starting at virtual address `addr`. On any
    /// error the memory is left unchanged.
    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), WriteError>;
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

    /// All-RAM semantics: every backed byte is writable.
    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), WriteError> {
        let offset = addr.checked_sub(self.base).ok_or(OutOfRange)? as usize;
        let end = offset.checked_add(data.len()).ok_or(OutOfRange)?;
        let dst = self.data.get_mut(offset..end).ok_or(OutOfRange)?;
        dst.copy_from_slice(data);
        Ok(())
    }
}
