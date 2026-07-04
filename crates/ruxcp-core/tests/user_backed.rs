//! Region-granular user-backed page storage (ISSUE_0009, ADR_0003,
//! REQ_0003): one page of one segment is backed by the user's own
//! buffer through the [`MemoryRegion`] trait, while every other page
//! stays ruxcp-owned and every existing behavior holds uniformly over
//! both.

use std::sync::{Arc, Mutex};

use ruxcp_core::{
    Accessor, EventChannel, LayoutError, Memory, MemoryRegion, PageAccess, PageDecl, PageSpec,
    SegmentedMemory, Slave, WriteError,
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
            vec![PageDecl::backed(
                PageAccess::ReadWrite,
                Box::new(region.clone()),
            )],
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
            vec![PageDecl::backed(
                PageAccess::ReadOnly,
                Box::new(region.clone()),
            )],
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
    assert_eq!(
        err,
        LayoutError::RegionLengthMismatch {
            segment: 0,
            page: 0
        }
    );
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

/// One segment: page 0 the user-backed RAM working page, page 1 the
/// ruxcp-owned ROM reference page. Returns the shared handle so the
/// test can watch the user buffer.
fn user_working_owned_reference(working: SharedRegion) -> SegmentedMemory {
    SegmentedMemory::builder()
        .segment_backed(
            0,
            0x1000,
            4,
            vec![
                PageDecl::backed(PageAccess::ReadWrite, Box::new(working)),
                PageDecl::owned(PageSpec::initialized(
                    PageAccess::ReadOnly,
                    vec![0x90, 0x91, 0x92, 0x93],
                )),
            ],
        )
        .build()
        .unwrap()
}

#[test]
fn copy_cal_page_writes_through_the_trait_into_a_user_backed_page() {
    // COPY_CAL_PAGE reference(page 1) -> working(page 0): the
    // destination is user-backed, so the bytes land in the user buffer
    // through MemoryRegion::write.
    let working = SharedRegion::new(vec![0x10, 0x11, 0x12, 0x13]);
    let mut s = Slave::new(user_working_owned_reference(working.clone()));
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xE4, 0x00, 0x01, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    assert_eq!(working.snapshot(), vec![0x90, 0x91, 0x92, 0x93]);
}

#[test]
fn copy_cal_page_reads_through_the_trait_from_a_user_backed_page() {
    // Reference is user-backed and read-only, working is ruxcp-owned.
    // COPY reference(1) -> working(0) reads the source through
    // MemoryRegion::read.
    let reference = SharedRegion::new(vec![0xDE, 0xAD, 0xBE, 0xEF]);
    let mem = SegmentedMemory::builder()
        .segment_backed(
            0,
            0x1000,
            4,
            vec![
                PageDecl::owned(PageSpec::blank(PageAccess::ReadWrite)),
                PageDecl::backed(PageAccess::ReadOnly, Box::new(reference)),
            ],
        )
        .build()
        .unwrap();
    let mut s = Slave::new(mem);
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xE4, 0x00, 0x01, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    // UPLOAD the working page (both selectors still on page 0).
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0xAD, 0xBE, 0xEF][..]));
}

#[test]
fn page_switching_over_a_user_backed_page_serves_the_full_command_path() {
    // SET_CAL_PAGE / GET_CAL_PAGE / UPLOAD across a segment whose
    // working page is user-backed behave exactly as for owned pages.
    let working = SharedRegion::new(vec![0x10, 0x11, 0x12, 0x13]);
    let mut s = Slave::new(user_working_owned_reference(working));
    s.handle_command(&[0xFF, 0x00]);

    // Default page 0 (user working): UPLOAD reads user bytes.
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x10, 0x11, 0x12, 0x13][..]));

    // Switch XCP to page 1 (owned reference); GET_CAL_PAGE reports it.
    let resp = s.handle_command(&[0xEB, 0x02, 0x00, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    let resp = s.handle_command(&[0xEA, 0x02, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x01][..]));
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x90, 0x91, 0x92, 0x93][..]));

    // Switch back to the user working page.
    s.handle_command(&[0xEB, 0x02, 0x00, 0x00]);
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x10, 0x11, 0x12, 0x13][..]));
}

#[test]
fn the_pending_write_overlay_composes_with_user_backing() {
    // Verify #1: DOWNLOAD to a user-backed working page is queued, not
    // applied. The XCP overlay lives in the Slave, above the memory
    // seam, so read-your-writes works immediately while the user buffer
    // stays pristine until the vECU's sync point drains the queue.
    let working = SharedRegion::new(vec![0x10, 0x11, 0x12, 0x13]);
    let mut s = Slave::with_events(
        user_working_owned_reference(working.clone()),
        vec![EventChannel::new(0, "step")],
    );
    s.handle_command(&[0xFF, 0x00]);

    // DOWNLOAD four bytes at the user-backed page.
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF0, 0x04, 0x01, 0x02, 0x03, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));

    // UPLOAD sees the acknowledged bytes through the overlay...
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x01, 0x02, 0x03, 0x04][..]));

    // ...but the user's own buffer is untouched before the sync point,
    // and the ECU-side view (below the overlay) still reads the old
    // values.
    assert_eq!(working.snapshot(), vec![0x10, 0x11, 0x12, 0x13]);
    let mut ecu = [0u8; 4];
    s.memory().ecu_read(0x1000, &mut ecu).unwrap();
    assert_eq!(ecu, [0x10, 0x11, 0x12, 0x13]);

    // The sync point drains the queue: now the user buffer is mutated
    // through MemoryRegion::write, and the ECU view sees it.
    s.trigger_event(0, 0).unwrap();
    assert_eq!(working.snapshot(), vec![0x01, 0x02, 0x03, 0x04]);
    s.memory().ecu_read(0x1000, &mut ecu).unwrap();
    assert_eq!(ecu, [0x01, 0x02, 0x03, 0x04]);
}

#[test]
fn daq_samples_a_user_backed_page_through_ecu_read() {
    // A DAQ list over an address in the user-backed working page: the
    // sim thread samples it through MemoryRegion::read (via ecu_read)
    // at trigger time.
    let working = SharedRegion::new(vec![0x10, 0x11, 0x12, 0x13]);
    let mut s = Slave::with_events(
        user_working_owned_reference(working.clone()),
        vec![EventChannel::new(0, "step")],
    );
    s.handle_command(&[0xFF, 0x00]);
    // Dynamic DAQ: 1 list, ODT0 with one 4-byte entry @0x1000.
    s.handle_command(&[0xD6]); // FREE_DAQ
    s.handle_command(&[0xD5, 0x00, 0x01, 0x00]); // ALLOC_DAQ 1
    s.handle_command(&[0xD4, 0x00, 0x00, 0x00, 0x01]); // ALLOC_ODT list 0, 1 odt
    s.handle_command(&[0xD3, 0x00, 0x00, 0x00, 0x00, 0x01]); // ALLOC_ODT_ENTRY
    s.handle_command(&[0xE2, 0x00, 0x00, 0x00, 0x00, 0x00]); // SET_DAQ_PTR
    s.handle_command(&[0xE1, 0xFF, 0x04, 0x00, 0x00, 0x10, 0x00, 0x00]); // WRITE_DAQ 4B @0x1000
    s.handle_command(&[0xE0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00]); // SET_DAQ_LIST_MODE
    s.handle_command(&[0xDE, 0x01, 0x00, 0x00]); // START_STOP_DAQ_LIST start list 0

    // Mutate the user buffer directly (as a sim would), then trigger.
    working
        .buf
        .lock()
        .unwrap()
        .copy_from_slice(&[0xAA, 0xBB, 0xCC, 0xDD]);
    s.trigger_event(0, 0).unwrap();

    // The DTO carries the freshly sampled user bytes (PID 0, no
    // timestamp on this list).
    let dto = s.pop_dto().expect("a DTO was queued");
    assert_eq!(dto, vec![0x00, 0xAA, 0xBB, 0xCC, 0xDD]);
}
