//! DAQ engine tests: event channels, vECU-supplied sim time, dynamic
//! list allocation, sampling. Raw CMD frames in, exact bytes out —
//! no sockets, no clocks (ADR_0002).

use ruxcp_core::{EventChannel, Slave, StubMemory};

/// A connected slave with two declared event channels over 16 bytes
/// at 0x1000.
fn slave_with_events() -> Slave<StubMemory> {
    let mut s = Slave::with_events(
        StubMemory::new(0x1000, vec![0u8; 16]),
        vec![EventChannel::new(0, "step"), EventChannel::new(1, "10ms")],
    );
    s.handle_command(&[0xFF, 0x00]);
    s
}

// --- Slice 1: events, sim time, GET_DAQ_CLOCK -----------------------

#[test]
fn get_daq_clock_reports_zero_before_any_sim_time_arrived() {
    let mut s = slave_with_events();
    let resp = s.handle_command(&[0xDC]);
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00][..])
    );
}

#[test]
fn get_daq_clock_reports_the_sim_time_supplied_by_trigger_event() {
    let mut s = slave_with_events();
    s.trigger_event(1, 0x0102_0304).unwrap();
    let resp = s.handle_command(&[0xDC]);
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x00, 0x00, 0x00, 0x04, 0x03, 0x02, 0x01][..])
    );
}

#[test]
fn get_daq_clock_reports_explicitly_set_sim_time() {
    let mut s = slave_with_events();
    s.set_sim_time(77);
    let resp = s.handle_command(&[0xDC]);
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x00, 0x00, 0x00, 77, 0x00, 0x00, 0x00][..])
    );
}

#[test]
fn triggering_an_undeclared_event_fails_and_leaves_the_clock_alone() {
    let mut s = slave_with_events();
    s.trigger_event(0, 500).unwrap();
    assert!(s.trigger_event(9, 900).is_err());
    let resp = s.handle_command(&[0xDC]);
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x00, 0x00, 0x00, 0xF4, 0x01, 0x00, 0x00][..])
    );
}

#[test]
fn declared_events_are_exposed_for_later_a2l_generation() {
    let s = slave_with_events();
    let events = s.events();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].id, 0);
    assert_eq!(events[0].name, "step");
    assert_eq!(events[1].id, 1);
    assert_eq!(events[1].name, "10ms");
}

#[test]
fn a_slave_without_declared_events_rejects_every_trigger() {
    let mut s = Slave::new(StubMemory::new(0x1000, vec![0u8; 4]));
    assert!(s.trigger_event(0, 1).is_err());
}
