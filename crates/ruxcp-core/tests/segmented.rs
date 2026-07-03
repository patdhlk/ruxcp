//! ASAM segment/page memory model tests (ISSUE_0003, REQ_0003):
//! segment declaration, address resolution, and reads through the
//! active page — exercised directly and through the [`Slave`].
//! ISSUE_0004 (REQ_0004) adds independent ECU-access and XCP-access
//! page selectors.

use ruxcp_core::{
    Accessor, EventChannel, LayoutError, Memory, OutOfRange, PageAccess, PageSpec, SegmentedMemory,
    Slave, WriteError,
};

/// Two segments with a gap between them:
///   segment 0: 8 bytes at 0x0001_0000, RAM page initialized DE..44
///   segment 1: 4 bytes at 0x0002_0000, ROM page initialized CA..BE
fn two_segments() -> SegmentedMemory {
    SegmentedMemory::builder()
        .segment(
            0,
            0x0001_0000,
            8,
            vec![PageSpec::initialized(
                PageAccess::ReadWrite,
                vec![0xDE, 0xAD, 0xBE, 0xEF, 0x11, 0x22, 0x33, 0x44],
            )],
        )
        .segment(
            1,
            0x0002_0000,
            4,
            vec![PageSpec::initialized(
                PageAccess::ReadOnly,
                vec![0xCA, 0xFE, 0xBA, 0xBE],
            )],
        )
        .build()
        .expect("valid layout")
}

#[test]
fn reads_resolve_to_the_declaring_segments_active_page() {
    let mem = two_segments();
    let mut buf = [0u8; 4];
    mem.read(0x0001_0000, &mut buf).unwrap();
    assert_eq!(buf, [0xDE, 0xAD, 0xBE, 0xEF]);
    mem.read(0x0001_0004, &mut buf).unwrap();
    assert_eq!(buf, [0x11, 0x22, 0x33, 0x44]);
    mem.read(0x0002_0000, &mut buf).unwrap();
    assert_eq!(buf, [0xCA, 0xFE, 0xBA, 0xBE]);
}

#[test]
fn blank_pages_read_back_zero_filled() {
    let mem = SegmentedMemory::builder()
        .segment(0, 0x1000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .build()
        .unwrap();
    let mut buf = [0xFFu8; 4];
    mem.read(0x1000, &mut buf).unwrap();
    assert_eq!(buf, [0, 0, 0, 0]);
}

#[test]
fn reads_outside_any_segment_are_out_of_range() {
    let mem = two_segments();
    let mut buf = [0u8; 2];
    // Below the first segment.
    assert_eq!(mem.read(0x0000_FFFF, &mut buf), Err(OutOfRange));
    // In the gap between the segments.
    assert_eq!(mem.read(0x0001_8000, &mut buf), Err(OutOfRange));
    // Above the last segment.
    assert_eq!(mem.read(0x0002_0004, &mut buf), Err(OutOfRange));
}

#[test]
fn reads_crossing_a_segment_boundary_are_out_of_range() {
    let mem = two_segments();
    let mut buf = [0u8; 4];
    // Starts inside segment 0 but runs past its end.
    assert_eq!(mem.read(0x0001_0006, &mut buf), Err(OutOfRange));
    // Even between directly adjacent segments a single access must
    // stay within one segment.
    let adjacent = SegmentedMemory::builder()
        .segment(0, 0x1000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .segment(1, 0x1004, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .build()
        .unwrap();
    assert_eq!(adjacent.read(0x1002, &mut buf), Err(OutOfRange));
}

#[test]
fn read_at_the_top_of_the_address_space_does_not_overflow() {
    let mem = SegmentedMemory::builder()
        .segment(
            0,
            0xFFFF_FFFC,
            4,
            vec![PageSpec::initialized(
                PageAccess::ReadWrite,
                vec![1, 2, 3, 4],
            )],
        )
        .build()
        .unwrap();
    let mut buf = [0u8; 4];
    mem.read(0xFFFF_FFFC, &mut buf).unwrap();
    assert_eq!(buf, [1, 2, 3, 4]);
    assert_eq!(mem.read(0xFFFF_FFFE, &mut buf), Err(OutOfRange));
}

#[test]
fn layout_errors_reject_bad_segment_declarations() {
    // Duplicate segment number.
    let err = SegmentedMemory::builder()
        .segment(3, 0x1000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .segment(3, 0x2000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .build()
        .unwrap_err();
    assert_eq!(err, LayoutError::DuplicateSegmentNumber { segment: 3 });

    // Overlapping address ranges.
    let err = SegmentedMemory::builder()
        .segment(0, 0x1000, 8, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .segment(1, 0x1007, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .build()
        .unwrap_err();
    assert_eq!(
        err,
        LayoutError::OverlappingSegments {
            first: 0,
            second: 1
        }
    );

    // Segment running past the end of the 32-bit address space.
    let err = SegmentedMemory::builder()
        .segment(
            0,
            0xFFFF_FFFE,
            4,
            vec![PageSpec::blank(PageAccess::ReadWrite)],
        )
        .build()
        .unwrap_err();
    assert_eq!(err, LayoutError::AddressOverflow { segment: 0 });

    // Zero-length segment.
    let err = SegmentedMemory::builder()
        .segment(0, 0x1000, 0, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .build()
        .unwrap_err();
    assert_eq!(err, LayoutError::ZeroLength { segment: 0 });

    // Segment without pages.
    let err = SegmentedMemory::builder()
        .segment(0, 0x1000, 4, vec![])
        .build()
        .unwrap_err();
    assert_eq!(err, LayoutError::NoPages { segment: 0 });

    // Initial page contents not matching the segment length.
    let err = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            4,
            vec![PageSpec::initialized(PageAccess::ReadWrite, vec![1, 2])],
        )
        .build()
        .unwrap_err();
    assert_eq!(
        err,
        LayoutError::PageContentsLengthMismatch {
            segment: 0,
            page: 0
        }
    );
}

#[test]
fn the_first_declared_page_is_the_active_page() {
    let mem = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            2,
            vec![
                PageSpec::initialized(PageAccess::ReadWrite, vec![0xAA, 0xBB]),
                PageSpec::initialized(PageAccess::ReadOnly, vec![0xCC, 0xDD]),
            ],
        )
        .build()
        .unwrap();
    let mut buf = [0u8; 2];
    mem.read(0x1000, &mut buf).unwrap();
    assert_eq!(buf, [0xAA, 0xBB]);
}

#[test]
fn writes_land_in_the_active_ram_page() {
    let mut mem = two_segments();
    mem.write(0x0001_0002, &[0xA0, 0xA1]).unwrap();
    let mut buf = [0u8; 4];
    mem.read(0x0001_0000, &mut buf).unwrap();
    assert_eq!(buf, [0xDE, 0xAD, 0xA0, 0xA1]);
}

#[test]
fn writes_outside_or_crossing_segments_are_out_of_range() {
    let mut mem = two_segments();
    // In the gap between segments.
    assert_eq!(mem.write(0x0001_8000, &[0x00]), Err(WriteError::OutOfRange));
    // Starting inside segment 0 but running past its end.
    assert_eq!(
        mem.write(0x0001_0006, &[0, 0, 0, 0]),
        Err(WriteError::OutOfRange)
    );
    // The failed writes touched nothing.
    let mut buf = [0u8; 2];
    mem.read(0x0001_0006, &mut buf).unwrap();
    assert_eq!(buf, [0x33, 0x44]);
}

#[test]
fn writes_to_a_read_only_page_are_write_protected_and_touch_nothing() {
    let mut mem = two_segments();
    // Segment 1's active page is ROM.
    assert_eq!(
        mem.write(0x0002_0000, &[0x00, 0x00]),
        Err(WriteError::WriteProtected)
    );
    let mut buf = [0u8; 4];
    mem.read(0x0002_0000, &mut buf).unwrap();
    assert_eq!(buf, [0xCA, 0xFE, 0xBA, 0xBE]);
}

/// One segment, two pages: page 0 is the RAM working page (0x10..),
/// page 1 the ROM reference page (0x90..). Both selectors start on
/// page 0.
fn working_and_reference() -> SegmentedMemory {
    SegmentedMemory::builder()
        .segment(
            2,
            0x1000,
            4,
            vec![
                PageSpec::initialized(PageAccess::ReadWrite, vec![0x10, 0x11, 0x12, 0x13]),
                PageSpec::initialized(PageAccess::ReadOnly, vec![0x90, 0x91, 0x92, 0x93]),
            ],
        )
        .build()
        .unwrap()
}

#[test]
fn ecu_and_xcp_page_selectors_resolve_independently() {
    let mut mem = working_and_reference();
    // Both selectors default to page 0 (working).
    let (mut ecu, mut xcp) = ([0u8; 4], [0u8; 4]);
    mem.ecu_read(0x1000, &mut ecu).unwrap();
    mem.read(0x1000, &mut xcp).unwrap();
    assert_eq!(ecu, [0x10, 0x11, 0x12, 0x13]);
    assert_eq!(xcp, ecu);

    // Switch only the XCP selector to the reference page: XCP reads
    // move, ECU reads stay on the working page.
    mem.set_page(Accessor::Xcp, 2, 1).unwrap();
    mem.ecu_read(0x1000, &mut ecu).unwrap();
    mem.read(0x1000, &mut xcp).unwrap();
    assert_eq!(ecu, [0x10, 0x11, 0x12, 0x13]);
    assert_eq!(xcp, [0x90, 0x91, 0x92, 0x93]);

    // And the other way around: ECU to the reference page, XCP back
    // to the working page.
    mem.set_page(Accessor::Ecu, 2, 1).unwrap();
    mem.set_page(Accessor::Xcp, 2, 0).unwrap();
    mem.ecu_read(0x1000, &mut ecu).unwrap();
    mem.read(0x1000, &mut xcp).unwrap();
    assert_eq!(ecu, [0x90, 0x91, 0x92, 0x93]);
    assert_eq!(xcp, [0x10, 0x11, 0x12, 0x13]);
}

#[test]
fn xcp_writes_land_in_the_xcp_page_only() {
    let mut mem = working_and_reference();
    // ECU on the (read-only) reference page, XCP on the working page:
    // Memory::write goes through the XCP selector, so it succeeds and
    // is invisible to the ECU side.
    mem.set_page(Accessor::Ecu, 2, 1).unwrap();
    mem.write(0x1000, &[0xAA, 0xBB]).unwrap();
    let (mut ecu, mut xcp) = ([0u8; 4], [0u8; 4]);
    mem.ecu_read(0x1000, &mut ecu).unwrap();
    mem.read(0x1000, &mut xcp).unwrap();
    assert_eq!(ecu, [0x90, 0x91, 0x92, 0x93]);
    assert_eq!(xcp, [0xAA, 0xBB, 0x12, 0x13]);
}

#[test]
fn set_cal_page_switches_the_selected_accessors_page() {
    let mut s = Slave::new(working_and_reference());
    s.handle_command(&[0xFF, 0x00]);
    // SET_CAL_PAGE mode=XCP(0x02), segment 2, page 1 (reference).
    let resp = s.handle_command(&[0xEB, 0x02, 0x02, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    // UPLOAD now reads the reference page...
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x90, 0x91, 0x92, 0x93][..]));
    // ...and GET_CAL_PAGE reports page 1 for XCP, page 0 for ECU
    // (response: RES, two reserved bytes, page number).
    let resp = s.handle_command(&[0xEA, 0x02, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x01][..]));
    let resp = s.handle_command(&[0xEA, 0x01, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x00][..]));
}

#[test]
fn set_cal_page_with_both_access_bits_switches_both_selectors() {
    let mut s = Slave::new(working_and_reference());
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xEB, 0x03, 0x02, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    let resp = s.handle_command(&[0xEA, 0x01, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x01][..]));
    let resp = s.handle_command(&[0xEA, 0x02, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x01][..]));
}

#[test]
fn set_cal_page_all_segments_bit_switches_every_segment() {
    // Two segments, two pages each; the ALL bit (0x80) ignores the
    // segment number parameter.
    let mem = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            2,
            vec![
                PageSpec::blank(PageAccess::ReadWrite),
                PageSpec::blank(PageAccess::ReadWrite),
            ],
        )
        .segment(
            5,
            0x2000,
            2,
            vec![
                PageSpec::blank(PageAccess::ReadWrite),
                PageSpec::blank(PageAccess::ReadWrite),
            ],
        )
        .build()
        .unwrap();
    let mut s = Slave::new(mem);
    s.handle_command(&[0xFF, 0x00]);
    // Mode ALL|XCP, segment number ignored (0xAA), page 1.
    let resp = s.handle_command(&[0xEB, 0x82, 0xAA, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    for seg in [0x00, 0x05] {
        let resp = s.handle_command(&[0xEA, 0x02, seg]);
        assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x01][..]));
        // The ECU selectors were not touched.
        let resp = s.handle_command(&[0xEA, 0x01, seg]);
        assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x00][..]));
    }
    // ALL with a page one segment doesn't have: ERR_PAGE_NOT_VALID,
    // and no segment was switched halfway.
    let resp = s.handle_command(&[0xEB, 0x81, 0x00, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x26][..]));
    let resp = s.handle_command(&[0xEA, 0x01, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x00][..]));
}

#[test]
fn xcp_on_reference_page_while_the_ecu_keeps_reading_working_values() {
    // The ISSUE_0004 verify scenario: ECU stays on the working page,
    // the master switches only XCP access to the reference page —
    // UPLOAD returns reference contents while the vECU-facing read
    // path still sees working values. The slave declares a step event
    // so the vECU can pass a sync point (REQ_0006: XCP writes only
    // become ECU-visible at vECU-controlled sync points).
    let mut s = Slave::with_events(working_and_reference(), vec![EventChannel::new(0, "step")]);
    s.handle_command(&[0xFF, 0x00]);

    // The working page has been calibrated away from the reference.
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF0, 0x04, 0x01, 0x02, 0x03, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));

    // Master: SET_CAL_PAGE mode=XCP only, segment 2, page 1.
    let resp = s.handle_command(&[0xEB, 0x02, 0x02, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));

    // UPLOAD sees the (pristine) reference page...
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x90, 0x91, 0x92, 0x93][..]));

    // ...while the vECU binding — after passing its sync point (the
    // step-boundary trigger, where queued XCP writes land per
    // REQ_0006) — reads the calibrated working values through the
    // ECU selector.
    s.trigger_event(0, 0).unwrap();
    let mut ecu = [0u8; 4];
    s.memory().ecu_read(0x1000, &mut ecu).unwrap();
    assert_eq!(ecu, [0x01, 0x02, 0x03, 0x04]);
}

#[test]
fn set_cal_page_rejects_bad_segment_page_and_mode() {
    let mut s = Slave::new(working_and_reference());
    s.handle_command(&[0xFF, 0x00]);
    // Unknown segment number: ERR_SEGMENT_NOT_VALID (0x28).
    let resp = s.handle_command(&[0xEB, 0x03, 0x07, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
    // Page the segment doesn't have: ERR_PAGE_NOT_VALID (0x26).
    let resp = s.handle_command(&[0xEB, 0x03, 0x02, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x26][..]));
    // Mode without any access bit: ERR_MODE_NOT_VALID (0x27).
    let resp = s.handle_command(&[0xEB, 0x00, 0x02, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x27][..]));
    let resp = s.handle_command(&[0xEB, 0x80, 0x02, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x27][..]));
    // Truncated packet: ERR_CMD_SYNTAX.
    let resp = s.handle_command(&[0xEB, 0x03, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
    // Nothing was switched by any of those.
    let resp = s.handle_command(&[0xEA, 0x02, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00, 0x00][..]));
}

#[test]
fn get_cal_page_requires_exactly_one_access_bit() {
    let mut s = Slave::new(working_and_reference());
    s.handle_command(&[0xFF, 0x00]);
    // Neither or both access bits: ERR_MODE_NOT_VALID.
    let resp = s.handle_command(&[0xEA, 0x00, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x27][..]));
    let resp = s.handle_command(&[0xEA, 0x03, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x27][..]));
    // Unknown segment: ERR_SEGMENT_NOT_VALID.
    let resp = s.handle_command(&[0xEA, 0x01, 0x07]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
    // Truncated packet: ERR_CMD_SYNTAX.
    let resp = s.handle_command(&[0xEA, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
}

#[test]
fn copy_cal_page_makes_reference_and_working_page_byte_identical() {
    // COPY_CAL_PAGE (0xE4): src segment, src page, dst segment, dst
    // page — the reference→working initialization inside segment 2.
    let mut s = Slave::new(working_and_reference());
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xE4, 0x02, 0x01, 0x02, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    // The working page (both selectors still on page 0) now carries
    // the reference contents — on the XCP path and the ECU path.
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x90, 0x91, 0x92, 0x93][..]));
    let mut ecu = [0u8; 4];
    s.memory().ecu_read(0x1000, &mut ecu).unwrap();
    assert_eq!(ecu, [0x90, 0x91, 0x92, 0x93]);
}

#[test]
fn copy_cal_page_onto_a_read_only_page_is_err_write_protected() {
    let mut s = Slave::new(working_and_reference());
    s.handle_command(&[0xFF, 0x00]);
    // Working (page 0) onto the ROM reference page (page 1).
    let resp = s.handle_command(&[0xE4, 0x02, 0x00, 0x02, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x23][..]));
    // The reference page is untouched: switch XCP over and read it.
    s.handle_command(&[0xEB, 0x02, 0x02, 0x01]);
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x90, 0x91, 0x92, 0x93][..]));
}

#[test]
fn copy_cal_page_between_equal_length_segments_copies_the_bytes() {
    let mem = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            4,
            vec![PageSpec::initialized(
                PageAccess::ReadOnly,
                vec![0xAA, 0xBB, 0xCC, 0xDD],
            )],
        )
        .segment(1, 0x2000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .build()
        .unwrap();
    let mut s = Slave::new(mem);
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xE4, 0x00, 0x00, 0x01, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    let resp = s.handle_command(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xAA, 0xBB, 0xCC, 0xDD][..]));
}

#[test]
fn copy_cal_page_rejects_bad_segments_pages_and_length_mismatch() {
    // two_segments: segment 0 is 8 bytes RAM, segment 1 is 4 bytes ROM.
    let mut s = Slave::new(two_segments());
    s.handle_command(&[0xFF, 0x00]);
    // Unknown source or destination segment: ERR_SEGMENT_NOT_VALID.
    let resp = s.handle_command(&[0xE4, 0x07, 0x00, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
    let resp = s.handle_command(&[0xE4, 0x00, 0x00, 0x07, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
    // Nonexistent source or destination page: ERR_PAGE_NOT_VALID.
    let resp = s.handle_command(&[0xE4, 0x00, 0x01, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x26][..]));
    let resp = s.handle_command(&[0xE4, 0x00, 0x00, 0x00, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x26][..]));
    // Cross-segment copy between segments of different lengths is
    // not a valid page pair: ERR_SEGMENT_NOT_VALID.
    let resp = s.handle_command(&[0xE4, 0x01, 0x00, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
    // Truncated packet: ERR_CMD_SYNTAX.
    let resp = s.handle_command(&[0xE4, 0x00, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
    // Segment 0's contents survived all of it.
    let resp = s.handle_command(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0xAD, 0xBE, 0xEF][..]));
}

#[test]
fn get_pag_processor_info_reports_segment_count_without_freeze() {
    let mut s = Slave::new(two_segments());
    s.handle_command(&[0xFF, 0x00]);
    // Response: RES, MAX_SEGMENT, PAG_PROPERTIES (bit 0 =
    // FREEZE_SUPPORTED, not advertised).
    let resp = s.handle_command(&[0xE9]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x02, 0x00][..]));
}

#[test]
fn get_segment_info_serves_address_length_and_standard_info() {
    // two_segments: segment 0 is 8 bytes at 0x0001_0000 (1 page),
    // segment 1 is 4 bytes at 0x0002_0000 (1 page).
    let mut s = Slave::new(two_segments());
    s.handle_command(&[0xFF, 0x00]);
    // Mode 0 (basic address info), SEGMENT_INFO 0 = address:
    // RES, 3 reserved bytes, u32 LE.
    let resp = s.handle_command(&[0xE8, 0x00, 0x01, 0x00, 0x00]);
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00][..])
    );
    // Mode 0, SEGMENT_INFO 1 = length.
    let resp = s.handle_command(&[0xE8, 0x00, 0x00, 0x01, 0x00]);
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00][..])
    );
    // Mode 0 with any other SEGMENT_INFO selector is out of range.
    let resp = s.handle_command(&[0xE8, 0x00, 0x00, 0x02, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
    // Mode 1 (standard info): RES, MAX_PAGES, ADDRESS_EXTENSION,
    // MAX_MAPPING, COMPRESSION_METHOD, ENCRYPTION_METHOD.
    let resp = s.handle_command(&[0xE8, 0x01, 0x00, 0x00, 0x00]);
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x01, 0x00, 0x00, 0x00, 0x00][..])
    );
    // Unknown segment number: ERR_SEGMENT_NOT_VALID.
    let resp = s.handle_command(&[0xE8, 0x01, 0x07, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
    // Mode 2 (address mapping): MAX_MAPPING is 0, no mapping exists
    // — out of range. Higher modes likewise.
    let resp = s.handle_command(&[0xE8, 0x02, 0x00, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
    let resp = s.handle_command(&[0xE8, 0x03, 0x00, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
    // Truncated packet: ERR_CMD_SYNTAX.
    let resp = s.handle_command(&[0xE8, 0x01, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
}

#[test]
fn get_segment_info_reports_page_count_per_segment() {
    let mut s = Slave::new(working_and_reference());
    s.handle_command(&[0xFF, 0x00]);
    // Segment 2 has two pages.
    let resp = s.handle_command(&[0xE8, 0x01, 0x02, 0x00, 0x00]);
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x02, 0x00, 0x00, 0x00, 0x00][..])
    );
}

#[test]
fn slave_download_to_a_rom_page_is_err_write_protected() {
    let mut s = Slave::new(two_segments());
    s.handle_command(&[0xFF, 0x00]);
    // SET_MTA into the ROM segment, then DOWNLOAD.
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00]);
    let resp = s.handle_command(&[0xF0, 0x02, 0x00, 0x00]);
    // ERR_WRITE_PROTECTED is 0x23 per the ASAM MCD-1 XCP error code
    // table (0x30 is ERR_MEMORY_OVERFLOW).
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x23][..]));
    // The page is untouched and the MTA did not advance: an UPLOAD
    // still reads the reference contents from the segment base.
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xCA, 0xFE, 0xBA, 0xBE][..]));
}

#[test]
fn slave_download_to_a_ram_page_reads_back_changed() {
    let mut s = Slave::new(two_segments());
    s.handle_command(&[0xFF, 0x00]);
    // SET_MTA to segment 0's base, DOWNLOAD 4 bytes.
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00]);
    let resp = s.handle_command(&[0xF0, 0x04, 0x01, 0x02, 0x03, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    // Read back through SHORT_UPLOAD: the page changed.
    let resp = s.handle_command(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x01, 0x02, 0x03, 0x04][..]));
}

#[test]
fn slave_download_crossing_a_segment_boundary_is_out_of_range() {
    let mut s = Slave::new(two_segments());
    s.handle_command(&[0xFF, 0x00]);
    // MTA two bytes before segment 0's end, then a 4-byte DOWNLOAD.
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x06, 0x00, 0x01, 0x00]);
    let resp = s.handle_command(&[0xF0, 0x04, 0x01, 0x02, 0x03, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
    // Nothing was written.
    let resp = s.handle_command(&[0xF4, 0x02, 0x00, 0x00, 0x06, 0x00, 0x01, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x33, 0x44][..]));
}

#[test]
fn slave_modify_bits_on_a_rom_page_is_err_write_protected() {
    let mut s = Slave::new(two_segments());
    s.handle_command(&[0xFF, 0x00]);
    s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00]);
    let resp = s.handle_command(&[0xEC, 0x00, 0xFF, 0xFF, 0xFF, 0xFF]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x23][..]));
    // The reference page is untouched.
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xCA, 0xFE, 0xBA, 0xBE][..]));
}

#[test]
fn slave_uploads_read_through_segmented_memory() {
    let mut s = Slave::new(two_segments());
    s.handle_command(&[0xFF, 0x00]);
    // SET_MTA to segment 0's base, UPLOAD 4.
    let resp = s.handle_command(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0xAD, 0xBE, 0xEF][..]));
    // SHORT_UPLOAD from segment 1.
    let resp = s.handle_command(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xCA, 0xFE, 0xBA, 0xBE][..]));
    // An UPLOAD spanning the gap after segment 1 is out of range.
    let resp = s.handle_command(&[0xF4, 0x04, 0x00, 0x00, 0x02, 0x00, 0x02, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
}
