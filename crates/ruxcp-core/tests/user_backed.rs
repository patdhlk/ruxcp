//! Region-granular user-backed page storage (ISSUE_0009, ADR_0003,
//! REQ_0003): one page of one segment is backed by the user's own
//! buffer through the [`MemoryRegion`] trait, while every other page
//! stays ruxcp-owned and every existing behavior holds uniformly over
//! both.

use std::sync::{Arc, Mutex};

use ruxcp_core::{
    Accessor, LayoutError, Memory, MemoryRegion, PageAccess, PageDecl, PageSpec, SegmentedMemory,
    WriteError,
};

/// A page buffer the test owns and shares, backed by the user's own
/// storage — a `Vec<u8>` behind an `Arc<Mutex<..>>`, the "shared with a
/// sim thread" shape ISSUE_0009 calls out.
#[derive(Clone)]
struct SharedRegion {
    buf: Arc<Mutex<Vec<u8>>>,
}

impl SharedRegion {
    fn new(bytes: Vec<u8>) -> Self {
        Self {
            buf: Arc::new(Mutex::new(bytes)),
        }
    }

    fn snapshot(&self) -> Vec<u8> {
        self.buf.lock().unwrap().clone()
    }
}

impl MemoryRegion for SharedRegion {
    fn len(&self) -> usize {
        self.buf.lock().unwrap().len()
    }

    fn read(&self, offset: usize, buf: &mut [u8]) {
        buf.copy_from_slice(&self.buf.lock().unwrap()[offset..offset + buf.len()]);
    }

    fn write(&mut self, offset: usize, data: &[u8]) {
        self.buf.lock().unwrap()[offset..offset + data.len()].copy_from_slice(data);
    }
}

#[test]
fn reads_and_writes_route_through_a_user_backed_page() {
    let region = SharedRegion::new(vec![0x10, 0x11, 0x12, 0x13]);
    let mut mem = SegmentedMemory::builder()
        .segment_backed(
            0,
            0x1000,
            4,
            vec![PageDecl::backed(PageAccess::ReadWrite, Box::new(region.clone()))],
        )
        .build()
        .expect("valid layout");

    // Reads come through the trait.
    let mut buf = [0u8; 4];
    mem.read(0x1000, &mut buf).unwrap();
    assert_eq!(buf, [0x10, 0x11, 0x12, 0x13]);

    // Writes go through the trait and mutate the user's own buffer.
    mem.write(0x1002, &[0xA0, 0xA1]).unwrap();
    assert_eq!(region.snapshot(), vec![0x10, 0x11, 0xA0, 0xA1]);
    mem.read(0x1000, &mut buf).unwrap();
    assert_eq!(buf, [0x10, 0x11, 0xA0, 0xA1]);
}

#[test]
fn a_read_only_user_backed_page_rejects_writes_and_touches_nothing() {
    let region = SharedRegion::new(vec![0xCA, 0xFE, 0xBA, 0xBE]);
    let mut mem = SegmentedMemory::builder()
        .segment_backed(
            0,
            0x1000,
            4,
            vec![PageDecl::backed(PageAccess::ReadOnly, Box::new(region.clone()))],
        )
        .build()
        .unwrap();

    assert_eq!(
        mem.write(0x1000, &[0x00, 0x00]),
        Err(WriteError::WriteProtected)
    );
    assert_eq!(region.snapshot(), vec![0xCA, 0xFE, 0xBA, 0xBE]);
}

#[test]
fn a_user_region_of_the_wrong_length_is_a_layout_error() {
    let region = SharedRegion::new(vec![1, 2]);
    let err = SegmentedMemory::builder()
        .segment_backed(
            0,
            0x1000,
            4,
            vec![PageDecl::backed(PageAccess::ReadWrite, Box::new(region))],
        )
        .build()
        .unwrap_err();
    assert_eq!(err, LayoutError::RegionLengthMismatch { segment: 0, page: 0 });
}

#[test]
fn a_ruxcp_owned_and_a_user_backed_page_coexist_in_one_segment() {
    // Page 0: user-backed RAM working page. Page 1: ruxcp-owned ROM
    // reference page. Both selectors start on page 0.
    let working = SharedRegion::new(vec![0x10, 0x11, 0x12, 0x13]);
    let mut mem = SegmentedMemory::builder()
        .segment_backed(
            0,
            0x1000,
            4,
            vec![
                PageDecl::backed(PageAccess::ReadWrite, Box::new(working.clone())),
                PageDecl::owned(PageSpec::initialized(
                    PageAccess::ReadOnly,
                    vec![0x90, 0x91, 0x92, 0x93],
                )),
            ],
        )
        .build()
        .unwrap();

    // XCP write lands in the user-backed working page.
    mem.write(0x1000, &[0xAA, 0xBB]).unwrap();
    assert_eq!(working.snapshot(), vec![0xAA, 0xBB, 0x12, 0x13]);

    // Switch XCP to the ruxcp-owned reference page: reads move there,
    // the user buffer is untouched.
    mem.set_page(Accessor::Xcp, 0, 1).unwrap();
    let mut buf = [0u8; 4];
    mem.read(0x1000, &mut buf).unwrap();
    assert_eq!(buf, [0x90, 0x91, 0x92, 0x93]);
    assert_eq!(working.snapshot(), vec![0xAA, 0xBB, 0x12, 0x13]);
}
