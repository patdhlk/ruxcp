//! Core protocol tests: inject raw CMD byte frames, assert exact
//! response bytes. No sockets anywhere (ADR_0002).

use ruxcp_core::{Slave, StubMemory};

fn slave() -> Slave<StubMemory> {
    Slave::new(StubMemory::new(0x1000, vec![0u8; 16]))
}

/// CONNECT response: PID 0xFF, resource byte, comm_mode_basic
/// (Intel/little-endian byte order => bit 0 clear), MAX_CTO,
/// MAX_DTO (u16 LE), protocol layer version, transport layer version.
// RESOURCE 0x01: the CAL/PAG resource (bit 0) is available —
// DOWNLOAD/MODIFY_BITS and the page switching commands are served.
// DAQ (0x04), STIM (0x08) and PGM (0x10) are not implemented yet.
const CONNECT_RESPONSE: [u8; 8] = [0xFF, 0x01, 0x00, 0x08, 0x08, 0x00, 0x01, 0x01];

#[test]
fn connect_returns_positive_response_with_comm_parameters() {
    let mut s = slave();
    let resp = s.handle_command(&[0xFF, 0x00]);
    assert_eq!(resp.as_deref(), Some(&CONNECT_RESPONSE[..]));
    assert!(s.is_connected());
}

#[test]
fn connect_is_answered_even_when_already_connected() {
    let mut s = slave();
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xFF, 0x00]);
    assert_eq!(resp.as_deref(), Some(&CONNECT_RESPONSE[..]));
    assert!(s.is_connected());
}

#[test]
fn connect_without_mode_byte_is_a_syntax_error() {
    let mut s = slave();
    let resp = s.handle_command(&[0xFF]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
    assert!(!s.is_connected());
}

#[test]
fn disconnect_returns_positive_response_and_disconnects() {
    let mut s = slave();
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xFE]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    assert!(!s.is_connected());
}

#[test]
fn commands_other_than_connect_are_ignored_while_disconnected() {
    let mut s = slave();
    // DISCONNECT, GET_STATUS, SET_MTA, UPLOAD, SHORT_UPLOAD, unknown.
    for cmd in [
        &[0xFEu8][..],
        &[0xFD][..],
        &[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00][..],
        &[0xF5, 0x04][..],
        &[0xF4, 0x04, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00][..],
        &[0xC0][..],
    ] {
        assert_eq!(s.handle_command(cmd), None, "cmd {:#04x?}", cmd[0]);
    }
    assert!(!s.is_connected());
}

#[test]
fn empty_packet_gets_no_response() {
    let mut s = slave();
    assert_eq!(s.handle_command(&[]), None);
    s.handle_command(&[0xFF, 0x00]);
    assert_eq!(s.handle_command(&[]), None);
}

#[test]
fn get_status_reports_clean_session() {
    let mut s = slave();
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xFD]);
    // PID, session status, resource protection (nothing protected),
    // reserved, session configuration id (u16 LE).
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x00, 0x00, 0x00, 0x00, 0x00][..])
    );
}

/// A connected slave over 8 known bytes at base address 0x0001_0000.
fn connected_slave() -> Slave<StubMemory> {
    let data = vec![0xDE, 0xAD, 0xBE, 0xEF, 0x11, 0x22, 0x33, 0x44];
    let mut s = Slave::new(StubMemory::new(0x0001_0000, data));
    s.handle_command(&[0xFF, 0x00]);
    s
}

#[test]
fn pag_page_switching_over_unsegmented_memory_is_segment_not_valid() {
    // StubMemory declares no segments, so every page operation
    // honestly reports ERR_SEGMENT_NOT_VALID (0x28) — including
    // SET_CAL_PAGE with the ALL-segments bit.
    let mut s = connected_slave();
    let resp = s.handle_command(&[0xEB, 0x03, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
    let resp = s.handle_command(&[0xEB, 0x82, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
    let resp = s.handle_command(&[0xEA, 0x01, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
}

#[test]
fn pag_info_over_unsegmented_memory_reports_zero_segments() {
    let mut s = connected_slave();
    // GET_PAG_PROCESSOR_INFO: zero segments, no freeze.
    let resp = s.handle_command(&[0xE9]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x00, 0x00][..]));
    // GET_SEGMENT_INFO on any segment: ERR_SEGMENT_NOT_VALID.
    let resp = s.handle_command(&[0xE8, 0x01, 0x00, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x28][..]));
}

/// SET_MTA: PID, 2 reserved bytes, address extension, address u32 LE.
fn set_mta(ext: u8, addr: u32) -> Vec<u8> {
    let a = addr.to_le_bytes();
    vec![0xF6, 0x00, 0x00, ext, a[0], a[1], a[2], a[3]]
}

/// SHORT_UPLOAD: PID, n, reserved, address extension, address u32 LE.
fn short_upload(n: u8, ext: u8, addr: u32) -> Vec<u8> {
    let a = addr.to_le_bytes();
    vec![0xF4, n, 0x00, ext, a[0], a[1], a[2], a[3]]
}

#[test]
fn set_mta_then_upload_returns_bytes_from_stub_memory() {
    let mut s = connected_slave();
    let resp = s.handle_command(&set_mta(0x00, 0x0001_0000));
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0xAD, 0xBE, 0xEF][..]));
}

#[test]
fn upload_advances_the_mta() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    s.handle_command(&[0xF5, 0x04]);
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x11, 0x22, 0x33, 0x44][..]));
}

#[test]
fn upload_past_the_region_end_is_out_of_range_and_leaves_mta_intact() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0006));
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
    // MTA was not advanced by the failed upload.
    let resp = s.handle_command(&[0xF5, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x33, 0x44][..]));
}

#[test]
fn upload_below_the_region_base_is_out_of_range() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0000_FFFF));
    let resp = s.handle_command(&[0xF5, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
}

#[test]
fn upload_larger_than_max_cto_payload_is_out_of_range() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    // MAX_CTO is 8, so at most 7 data bytes fit after the RES PID.
    let resp = s.handle_command(&[0xF5, 0x08]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
}

#[test]
fn set_mta_with_nonzero_address_extension_is_out_of_range() {
    let mut s = connected_slave();
    let resp = s.handle_command(&set_mta(0x01, 0x0001_0000));
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
}

#[test]
fn truncated_set_mta_and_upload_are_syntax_errors() {
    let mut s = connected_slave();
    let resp = s.handle_command(&[0xF6, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
    let resp = s.handle_command(&[0xF5]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
    let resp = s.handle_command(&[0xF4, 0x02, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
}

#[test]
fn short_upload_reads_at_the_given_address() {
    let mut s = connected_slave();
    let resp = s.handle_command(&short_upload(0x03, 0x00, 0x0001_0002));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xBE, 0xEF, 0x11][..]));
}

#[test]
fn short_upload_sets_the_mta_past_the_read_bytes() {
    let mut s = connected_slave();
    s.handle_command(&short_upload(0x02, 0x00, 0x0001_0000));
    let resp = s.handle_command(&[0xF5, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xBE, 0xEF][..]));
}

#[test]
fn short_upload_errors_mirror_upload_errors() {
    let mut s = connected_slave();
    let resp = s.handle_command(&short_upload(0x02, 0x01, 0x0001_0000));
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]), "nonzero ext");
    let resp = s.handle_command(&short_upload(0x02, 0x00, 0x0001_0007));
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]), "past region end");
    let resp = s.handle_command(&short_upload(0x08, 0x00, 0x0001_0000));
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]), "exceeds MAX_CTO");
}

#[test]
fn download_writes_at_the_mta_and_post_increments_it() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    let resp = s.handle_command(&[0xF0, 0x02, 0xA0, 0xA1]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    // The MTA advanced: the next DOWNLOAD continues where it left off.
    let resp = s.handle_command(&[0xF0, 0x02, 0xA2, 0xA3]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    let resp = s.handle_command(&short_upload(0x04, 0x00, 0x0001_0000));
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xA0, 0xA1, 0xA2, 0xA3][..]));
}

#[test]
fn download_past_the_region_end_is_out_of_range_and_leaves_mta_intact() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0006));
    let resp = s.handle_command(&[0xF0, 0x04, 0x01, 0x02, 0x03, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
    // The failed DOWNLOAD wrote nothing and did not advance the MTA.
    let resp = s.handle_command(&[0xF5, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0x33, 0x44][..]));
}

#[test]
fn download_larger_than_max_cto_payload_is_out_of_range() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    // MAX_CTO is 8: PID + n + at most 6 data bytes.
    let resp = s.handle_command(&[0xF0, 0x07, 1, 2, 3, 4, 5, 6, 7]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
}

#[test]
fn truncated_download_is_a_syntax_error() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    // Missing the element count entirely.
    let resp = s.handle_command(&[0xF0]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
    // Fewer data bytes than the count announces.
    let resp = s.handle_command(&[0xF0, 0x03, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
    // Neither attempt wrote anything.
    let resp = s.handle_command(&[0xF5, 0x01]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE][..]));
}

#[test]
fn modify_bits_applies_shifted_masks_to_the_word_at_mta() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    // The 32-bit LE word at the MTA is 0xEFBEADDE. With S=8,
    // AND=0x00FF, XOR=0x0012: A=0x0000FF00, X=0x00001200 and
    // M = (M & !A) ^ X = 0xEFBE12DE.
    let resp = s.handle_command(&[0xEC, 0x08, 0xFF, 0x00, 0x12, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    // The MTA is unchanged: UPLOAD reads the modified word itself.
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0x12, 0xBE, 0xEF][..]));
}

#[test]
fn modify_bits_word_leaving_the_region_is_out_of_range() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0006));
    let resp = s.handle_command(&[0xEC, 0x00, 0xFF, 0xFF, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
}

#[test]
fn modify_bits_shift_wider_than_the_word_is_out_of_range() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    let resp = s.handle_command(&[0xEC, 0x20, 0xFF, 0xFF, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x22][..]));
    // Nothing was modified.
    let resp = s.handle_command(&[0xF5, 0x04]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0xAD, 0xBE, 0xEF][..]));
}

#[test]
fn truncated_modify_bits_is_a_syntax_error() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    let resp = s.handle_command(&[0xEC, 0x00, 0xFF, 0xFF]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x21][..]));
}

#[test]
fn download_next_without_a_block_transfer_is_a_sequence_error() {
    // Block mode is not supported yet: a standalone DOWNLOAD_NEXT is
    // out of sequence per the spec (ERR_SEQUENCE), and nothing is
    // written.
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    let resp = s.handle_command(&[0xEF, 0x02, 0x00, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x29][..]));
    let resp = s.handle_command(&[0xF5, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0xAD][..]));
}

#[test]
fn download_of_zero_elements_is_acknowledged_and_writes_nothing() {
    let mut s = connected_slave();
    s.handle_command(&set_mta(0x00, 0x0001_0000));
    let resp = s.handle_command(&[0xF0, 0x00]);
    assert_eq!(resp.as_deref(), Some(&[0xFF][..]));
    let resp = s.handle_command(&[0xF5, 0x02]);
    assert_eq!(resp.as_deref(), Some(&[0xFF, 0xDE, 0xAD][..]));
}

#[test]
fn unknown_command_while_connected_is_err_cmd_unknown() {
    let mut s = slave();
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xC0]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x20][..]));
    assert!(s.is_connected());
}
