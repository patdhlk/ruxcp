//! Core protocol tests: inject raw CMD byte frames, assert exact
//! response bytes. No sockets anywhere (ADR_0002).

use ruxcp_core::{Slave, StubMemory};

fn slave() -> Slave<StubMemory> {
    Slave::new(StubMemory::new(0x1000, vec![0u8; 16]))
}

/// CONNECT response: PID 0xFF, resource byte, comm_mode_basic
/// (Intel/little-endian byte order => bit 0 clear), MAX_CTO,
/// MAX_DTO (u16 LE), protocol layer version, transport layer version.
const CONNECT_RESPONSE: [u8; 8] = [0xFF, 0x00, 0x00, 0x08, 0x08, 0x00, 0x01, 0x01];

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

#[test]
fn unknown_command_while_connected_is_err_cmd_unknown() {
    let mut s = slave();
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xC0]);
    assert_eq!(resp.as_deref(), Some(&[0xFE, 0x20][..]));
    assert!(s.is_connected());
}
