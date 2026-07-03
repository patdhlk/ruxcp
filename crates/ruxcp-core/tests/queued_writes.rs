//! Queued calibration writes (ISSUE_0006, REQ_0006): DOWNLOAD and
//! MODIFY_BITS validate and acknowledge at command time but only
//! mutate memory at a vECU-controlled sync point
//! ([`Slave::apply_pending_writes`] or the top of
//! [`Slave::trigger_event`]). The XCP side keeps read-your-writes:
//! UPLOAD/SHORT_UPLOAD overlay the pending queue over the page
//! buffer, while `ecu_read` sees only applied state.

use ruxcp_core::{EventChannel, PageAccess, PageSpec, SegmentedMemory, Slave};

const RES: &[u8] = &[0xFF];
const ERR_OUT_OF_RANGE: &[u8] = &[0xFE, 0x22];
const ERR_WRITE_PROTECTED: &[u8] = &[0xFE, 0x23];

fn set_mta(addr: u32) -> Vec<u8> {
    let a = addr.to_le_bytes();
    vec![0xF6, 0x00, 0x00, 0x00, a[0], a[1], a[2], a[3]]
}

fn short_upload(n: u8, addr: u32) -> Vec<u8> {
    let a = addr.to_le_bytes();
    vec![0xF4, n, 0x00, 0x00, a[0], a[1], a[2], a[3]]
}

fn ecu4(s: &Slave<SegmentedMemory>, addr: u32) -> [u8; 4] {
    let mut buf = [0u8; 4];
    s.memory().ecu_read(addr, &mut buf).unwrap();
    buf
}

/// A connected slave over one 8-byte RAM segment at 0x1000
/// (initialized 0x10..0x17) with a declared step event.
fn ram_slave() -> Slave<SegmentedMemory> {
    let memory = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            8,
            vec![PageSpec::initialized(
                PageAccess::ReadWrite,
                (0x10..0x18).collect(),
            )],
        )
        .build()
        .unwrap();
    let mut s = Slave::with_events(memory, vec![EventChannel::new(0, "step")]);
    s.handle_command(&[0xFF, 0x00]);
    s
}

// --- Verify criterion 1: mid-step invisibility, sync-point apply ----

#[test]
fn download_is_invisible_to_ecu_read_until_apply_pending_writes() {
    let mut s = ram_slave();
    s.handle_command(&set_mta(0x1000));
    // A multi-byte DOWNLOAD, acknowledged per protocol...
    let resp = s.handle_command(&[0xF0, 0x04, 0xA0, 0xA1, 0xA2, 0xA3]);
    assert_eq!(resp.as_deref(), Some(RES));
    // ...is invisible to the sim side within the step...
    assert_eq!(ecu4(&s, 0x1000), [0x10, 0x11, 0x12, 0x13]);
    // ...and fully visible after the sync point.
    assert_eq!(s.apply_pending_writes(), 1);
    assert_eq!(ecu4(&s, 0x1000), [0xA0, 0xA1, 0xA2, 0xA3]);
    // The queue drained: a second apply has nothing to do.
    assert_eq!(s.apply_pending_writes(), 0);
}

#[test]
fn pending_writes_apply_in_fifo_order() {
    let mut s = ram_slave();
    s.handle_command(&set_mta(0x1000));
    s.handle_command(&[0xF0, 0x02, 0xA0, 0xA1]);
    // Overwrite the second byte again before the sync point: the
    // later write must win after the drain.
    s.handle_command(&set_mta(0x1001));
    s.handle_command(&[0xF0, 0x01, 0xBB]);
    assert_eq!(ecu4(&s, 0x1000), [0x10, 0x11, 0x12, 0x13]);
    assert_eq!(s.apply_pending_writes(), 2);
    assert_eq!(ecu4(&s, 0x1000), [0xA0, 0xBB, 0x12, 0x13]);
}

#[test]
fn trigger_event_applies_pending_writes_before_sampling() {
    let mut s = ram_slave();
    s.handle_command(&set_mta(0x1002));
    s.handle_command(&[0xF0, 0x02, 0xCC, 0xDD]);
    assert_eq!(ecu4(&s, 0x1000), [0x10, 0x11, 0x12, 0x13]);
    // The next step boundary is a sync point for free.
    s.trigger_event(0, 1_000).unwrap();
    assert_eq!(ecu4(&s, 0x1000), [0x10, 0x11, 0xCC, 0xDD]);
}

#[test]
fn daq_samples_at_the_trigger_see_the_freshly_applied_writes() {
    // A measuring vECU gets sync-point semantics for free: the queue
    // drains at the top of trigger_event, so the DTOs of that very
    // event already carry the calibrated values.
    let mut s = ram_slave();
    // One DAQ list on event 0: ODT0 = 2 bytes @0x1000, untimestamped.
    for cmd in [
        &[0xD6u8][..],                                         // FREE_DAQ
        &[0xD5, 0x00, 0x01, 0x00][..],                         // ALLOC_DAQ 1
        &[0xD4, 0x00, 0x00, 0x00, 0x01][..],                   // ALLOC_ODT
        &[0xD3, 0x00, 0x00, 0x00, 0x00, 0x01][..],             // ALLOC_ODT_ENTRY
        &[0xE2, 0x00, 0x00, 0x00, 0x00, 0x00][..],             // SET_DAQ_PTR
        &[0xE1, 0xFF, 0x02, 0x00, 0x00, 0x10, 0x00, 0x00][..], // WRITE_DAQ
        &[0xE0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00][..], // SET_DAQ_LIST_MODE
        &[0xDE, 0x01, 0x00, 0x00][..],                         // START (list 0)
    ] {
        assert_eq!(s.handle_command(cmd).unwrap()[0], 0xFF);
    }
    // A DOWNLOAD lands mid-step...
    s.handle_command(&set_mta(0x1000));
    s.handle_command(&[0xF0, 0x02, 0xEE, 0xFF]);
    // ...and the next trigger samples the applied values.
    s.trigger_event(0, 1).unwrap();
    assert_eq!(s.pop_dto(), Some(vec![0x00, 0xEE, 0xFF]));
    assert_eq!(s.pop_dto(), None);
}

// --- Read-your-writes on the XCP side --------------------------------

#[test]
fn upload_reads_back_pending_writes_before_the_sync_point() {
    let mut s = ram_slave();
    s.handle_command(&set_mta(0x1000));
    s.handle_command(&[0xF0, 0x04, 0xA0, 0xA1, 0xA2, 0xA3]);
    // The master verifies its write immediately: UPLOAD serves the
    // pending bytes even though the page still holds the old ones.
    let resp = s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xA0, 0xA1, 0xA2, 0xA3][..]));
    // The sim side still sees the applied state only.
    assert_eq!(ecu4(&s, 0x1000), [0x10, 0x11, 0x12, 0x13]);
}

#[test]
fn upload_overlays_partially_overlapping_pending_writes() {
    let mut s = ram_slave();
    // Two pending writes overlapping the read range at its edges.
    s.handle_command(&set_mta(0x1001));
    s.handle_command(&[0xF0, 0x02, 0xA1, 0xA2]);
    s.handle_command(&set_mta(0x1002));
    s.handle_command(&[0xF0, 0x01, 0xB2]);
    // UPLOAD of 0x1000..0x1004: byte 0 applied state, byte 1 from the
    // first pending write, byte 2 from the second (later wins).
    let resp = s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x10, 0xA1, 0xB2, 0x13][..]));
}

#[test]
fn modify_bits_masks_the_pending_word_and_queues_the_resolved_bytes() {
    let mut s = ram_slave();
    // A pending DOWNLOAD puts the LE word 0xEFBEADDE at 0x1000 —
    // still unapplied.
    s.handle_command(&set_mta(0x1000));
    s.handle_command(&[0xF0, 0x04, 0xDE, 0xAD, 0xBE, 0xEF]);
    // MODIFY_BITS on the same word: read-your-writes — the masks
    // apply to the pending bytes, not the stale page. S=8,
    // AND=0x00FF, XOR=0x0012: M = (M & !0x0000FF00) ^ 0x00001200 =
    // 0xEFBE12DE.
    s.handle_command(&set_mta(0x1000));
    let resp = s.handle_command(&[0xEC, 0x08, 0xFF, 0x00, 0x12, 0x00]);
    assert_eq!(resp.as_deref(), Some(RES));
    // The master's verification UPLOAD sees the masked result...
    let resp = s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0x12, 0xBE, 0xEF][..]));
    // ...while the sim side still sees only applied state.
    assert_eq!(ecu4(&s, 0x1000), [0x10, 0x11, 0x12, 0x13]);
    // The sync point lands both queued mutations, FIFO.
    assert_eq!(s.apply_pending_writes(), 2);
    assert_eq!(ecu4(&s, 0x1000), [0xDE, 0x12, 0xBE, 0xEF]);
}

// --- Page-switch interaction: pinned targets, immediate PAG ops ------

/// One segment (number 2) with two RAM pages: page 0 = 0x10.., page
/// 1 = 0x50.. — both writable so the XCP selector may switch freely.
fn two_ram_pages() -> Slave<SegmentedMemory> {
    let memory = SegmentedMemory::builder()
        .segment(
            2,
            0x1000,
            4,
            vec![
                PageSpec::initialized(PageAccess::ReadWrite, vec![0x10, 0x11, 0x12, 0x13]),
                PageSpec::initialized(PageAccess::ReadWrite, vec![0x50, 0x51, 0x52, 0x53]),
            ],
        )
        .build()
        .unwrap();
    let mut s = Slave::with_events(memory, vec![EventChannel::new(0, "step")]);
    s.handle_command(&[0xFF, 0x00]);
    s
}

#[test]
fn pending_writes_stay_bound_to_the_page_resolved_at_enqueue() {
    let mut s = two_ram_pages();
    // DOWNLOAD while XCP access points at page 0: the write is
    // pinned to (segment 2, page 0).
    s.handle_command(&set_mta(0x1000));
    assert_eq!(
        s.handle_command(&[0xF0, 0x02, 0xAA, 0xBB]).as_deref(),
        Some(RES)
    );
    // Page switching stays immediate (session state, not measured
    // data): SET_CAL_PAGE XCP -> page 1 answers RES and GET_CAL_PAGE
    // reflects it right away, pending write or not.
    assert_eq!(
        s.handle_command(&[0xEB, 0x02, 0x02, 0x01]).as_deref(),
        Some(RES)
    );
    assert_eq!(
        s.handle_command(&[0xEA, 0x02, 0x02]).as_deref(),
        Some(&[0xFF, 0x00, 0x00, 0x01][..])
    );
    // UPLOAD now reads page 1 — pristine, no overlay from the write
    // pinned to page 0.
    let resp = s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x50, 0x51, 0x52, 0x53][..]));
    // The sync point applies the write to the page it targeted...
    assert_eq!(s.apply_pending_writes(), 1);
    // ...visible to the ECU side (still on page 0)...
    assert_eq!(ecu4(&s, 0x1000), [0xAA, 0xBB, 0x12, 0x13]);
    // ...and to XCP after switching back; page 1 stayed untouched.
    let resp = s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x50, 0x51, 0x52, 0x53][..]));
    assert_eq!(
        s.handle_command(&[0xEB, 0x02, 0x02, 0x00]).as_deref(),
        Some(RES)
    );
    let resp = s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xAA, 0xBB, 0x12, 0x13][..]));
}

#[test]
fn switching_back_to_the_pinned_page_shows_the_overlay_again() {
    let mut s = two_ram_pages();
    s.handle_command(&set_mta(0x1000));
    s.handle_command(&[0xF0, 0x02, 0xAA, 0xBB]);
    // Away and back before any sync point: the pending write is
    // visible again — it still targets this page.
    s.handle_command(&[0xEB, 0x02, 0x02, 0x01]);
    s.handle_command(&[0xEB, 0x02, 0x02, 0x00]);
    let resp = s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xAA, 0xBB, 0x12, 0x13][..]));
}

#[test]
fn copy_cal_page_stays_immediate_and_pending_writes_apply_after_it() {
    let mut s = two_ram_pages();
    // Queue a DOWNLOAD against page 0.
    s.handle_command(&set_mta(0x1001));
    s.handle_command(&[0xF0, 0x01, 0xEE]);
    // COPY_CAL_PAGE page 1 -> page 0 applies immediately (it is
    // configuration, not a queued calibration write): the ECU side
    // sees the copy at once, without a sync point.
    assert_eq!(
        s.handle_command(&[0xE4, 0x02, 0x01, 0x02, 0x00]).as_deref(),
        Some(RES)
    );
    assert_eq!(ecu4(&s, 0x1000), [0x50, 0x51, 0x52, 0x53]);
    // The master's view: copied page with the pending byte on top.
    let resp = s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x50, 0xEE, 0x52, 0x53][..]));
    // The sync point lands the queued write over the copy (FIFO:
    // immediate ops first, queued writes at the sync point).
    assert_eq!(s.apply_pending_writes(), 1);
    assert_eq!(ecu4(&s, 0x1000), [0x50, 0xEE, 0x52, 0x53]);
}

// --- Capacity bound and session-end policy ----------------------------

#[test]
fn a_full_pending_queue_answers_writes_with_err_memory_overflow() {
    const ERR_MEMORY_OVERFLOW: &[u8] = &[0xFE, 0x30];
    let mut s = ram_slave();
    // Fill the queue to its bound with 1-byte DOWNLOADs to the same
    // address (SET_MTA resets the auto-increment each time).
    for _ in 0..ruxcp_core::PENDING_WRITE_CAPACITY {
        s.handle_command(&set_mta(0x1000));
        assert_eq!(s.handle_command(&[0xF0, 0x01, 0xAA]).as_deref(), Some(RES));
    }
    // The next queued write does not fit: ERR_MEMORY_OVERFLOW at
    // command time, for DOWNLOAD and MODIFY_BITS alike.
    s.handle_command(&set_mta(0x1000));
    assert_eq!(
        s.handle_command(&[0xF0, 0x01, 0xBB]).as_deref(),
        Some(ERR_MEMORY_OVERFLOW)
    );
    assert_eq!(
        s.handle_command(&[0xEC, 0x00, 0xFF, 0xFF, 0x00, 0x00])
            .as_deref(),
        Some(ERR_MEMORY_OVERFLOW)
    );
    // Address errors still outrank the full queue.
    s.handle_command(&set_mta(0x2000));
    assert_eq!(
        s.handle_command(&[0xF0, 0x01, 0xBB]).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // A sync point drains the queue and writes are accepted again.
    assert_eq!(s.apply_pending_writes(), ruxcp_core::PENDING_WRITE_CAPACITY);
    s.handle_command(&set_mta(0x1000));
    assert_eq!(s.handle_command(&[0xF0, 0x01, 0xBB]).as_deref(), Some(RES));
}

#[test]
fn disconnect_applies_pending_writes() {
    // The master's writes were acknowledged, so they land when the
    // session ends — DISCONNECT is a sync point. The transport feeds
    // a synthesized DISCONNECT on socket close too, so abandoned
    // sessions get the same policy.
    let mut s = ram_slave();
    s.handle_command(&set_mta(0x1000));
    s.handle_command(&[0xF0, 0x02, 0xAB, 0xCD]);
    assert_eq!(ecu4(&s, 0x1000), [0x10, 0x11, 0x12, 0x13]);
    assert_eq!(s.handle_command(&[0xFE]).as_deref(), Some(RES));
    assert_eq!(ecu4(&s, 0x1000), [0xAB, 0xCD, 0x12, 0x13]);
    assert_eq!(s.apply_pending_writes(), 0);
}

// --- Torn-write test: all-or-nothing at every observable point --------

#[test]
fn ecu_read_never_observes_a_partially_applied_download() {
    // Single-threaded interleaving: the sim-side observation points
    // are exactly the states ecu_read can ever see (transports hold
    // one mutex around every slave call, so no other interleavings
    // exist). At each point the 4-byte value must be all-old or
    // all-new — never a mix.
    let mut s = ram_slave();
    let old = [0x10, 0x11, 0x12, 0x13];
    let new = [0xE0, 0xE1, 0xE2, 0xE3];
    let observe = |s: &Slave<SegmentedMemory>, at: &str| {
        let got = ecu4(s, 0x1000);
        assert!(got == old || got == new, "torn value {got:02x?} {at}");
        got
    };

    observe(&s, "before anything");
    s.handle_command(&set_mta(0x1000));
    observe(&s, "after SET_MTA");
    // The new value arrives split across two DOWNLOADs — the torn
    // window an immediate-apply slave would expose between them.
    s.handle_command(&[0xF0, 0x02, 0xE0, 0xE1]);
    assert_eq!(observe(&s, "between the two DOWNLOAD halves"), old);
    s.handle_command(&[0xF0, 0x02, 0xE2, 0xE3]);
    assert_eq!(observe(&s, "after the second DOWNLOAD half"), old);
    // A verification UPLOAD by the master changes nothing sim-side.
    s.handle_command(&short_upload(4, 0x1000));
    assert_eq!(observe(&s, "after the master's read-back"), old);
    // The sync point flips the observable value old -> new in one
    // step: both halves land inside one uninterruptible drain.
    s.apply_pending_writes();
    assert_eq!(observe(&s, "after the sync point"), new);
}

// --- Failing writes still ERR at command time ------------------------

#[test]
fn download_to_a_rom_page_errs_at_command_time_and_queues_nothing() {
    let memory = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            4,
            vec![PageSpec::initialized(
                PageAccess::ReadOnly,
                vec![0xCA, 0xFE, 0xBA, 0xBE],
            )],
        )
        .build()
        .unwrap();
    let mut s = Slave::new(memory);
    s.handle_command(&[0xFF, 0x00]);
    s.handle_command(&set_mta(0x1000));
    let resp = s.handle_command(&[0xF0, 0x02, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(ERR_WRITE_PROTECTED));
    // Nothing was queued for the sync point to apply.
    assert_eq!(s.apply_pending_writes(), 0);
    let mut buf = [0u8; 4];
    s.memory().ecu_read(0x1000, &mut buf).unwrap();
    assert_eq!(buf, [0xCA, 0xFE, 0xBA, 0xBE]);
}

#[test]
fn download_out_of_range_errs_at_command_time_and_queues_nothing() {
    let mut s = ram_slave();
    s.handle_command(&set_mta(0x1006));
    let resp = s.handle_command(&[0xF0, 0x04, 1, 2, 3, 4]);
    assert_eq!(resp.as_deref(), Some(ERR_OUT_OF_RANGE));
    assert_eq!(s.apply_pending_writes(), 0);
}
