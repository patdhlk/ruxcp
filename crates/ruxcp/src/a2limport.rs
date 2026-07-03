//! The A2L import path (ISSUE_0008, REQ_0010): from a parsed
//! [`ruxcp_a2l::A2l`] description to a matching virtual memory
//! layout, so a vECU can mimic a real ECU's calibration data layout.
//!
//! Parse with [`ruxcp_a2l::A2l::parse`] (re-exported as
//! [`crate::a2l`]), then build:
//!
//! - [`memory_from_a2l`] — the [`SegmentedMemory`] with the file's
//!   segment numbers, base addresses, lengths, and page permissions
//!   (writable pages become [`ruxcp_core::PageAccess::ReadWrite`],
//!   others read-only reference pages, all zero-filled);
//! - [`slave_from_a2l`] — a full [`Slave`] over that memory with
//!   the file's DAQ event channels.
//!
//! Entry addresses parsed from the file are exposed on the
//! description's `measurements`/`characteristics` (name, address,
//! datatype); the vECU binds typed handles at those addresses via
//! [`ruxcp_core::Handle::at`].

use ruxcp_core::{EventChannel, LayoutError, PageAccess, PageSpec, SegmentedMemory, Slave};

/// Builds the virtual memory laid out exactly as the parsed A2L
/// describes it: one segment per MEMORY_SEGMENT (its number, base
/// address, length) with one zero-filled page per described page
/// (read-only where the A2L forbids XCP writes). The same validation
/// as any declared layout applies — overlapping segments, duplicate
/// numbers, zero lengths and the like are [`LayoutError`]s.
pub fn memory_from_a2l(a2l: &ruxcp_a2l::A2l) -> Result<SegmentedMemory, LayoutError> {
    let mut builder = SegmentedMemory::builder();
    for seg in &a2l.segments {
        let pages = seg
            .pages
            .iter()
            .map(|p| {
                PageSpec::blank(if p.writable {
                    PageAccess::ReadWrite
                } else {
                    PageAccess::ReadOnly
                })
            })
            .collect();
        builder = builder.segment(seg.number, seg.address, seg.length, pages);
    }
    builder.build()
}

/// Builds a slave whose memory layout and DAQ event channels come
/// entirely from the parsed A2L — a vECU constructed from a foreign
/// file serves calibration traffic at that file's addresses.
pub fn slave_from_a2l(a2l: &ruxcp_a2l::A2l) -> Result<Slave<SegmentedMemory>, LayoutError> {
    let events = a2l
        .events
        .iter()
        .map(|e| EventChannel::new(e.id, e.name.clone()))
        .collect();
    Ok(Slave::with_events(memory_from_a2l(a2l)?, events))
}
