//! DAQ engine tests: event channels, vECU-supplied sim time, dynamic
//! list allocation, sampling. Raw CMD frames in, exact bytes out —
//! no sockets, no clocks (ADR_0002).

use ruxcp_core::{EventChannel, Memory, PageAccess, PageSpec, SegmentedMemory, Slave, StubMemory};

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

// --- Slice 2: dynamic allocation state machine (ADR_0008) -----------

const RES: &[u8] = &[0xFF];
const ERR_SEQUENCE: &[u8] = &[0xFE, 0x29];
const ERR_OUT_OF_RANGE: &[u8] = &[0xFE, 0x22];
const ERR_MEMORY_OVERFLOW: &[u8] = &[0xFE, 0x30];

fn free_daq() -> Vec<u8> {
    vec![0xD6]
}
fn alloc_daq(count: u16) -> Vec<u8> {
    let [c0, c1] = count.to_le_bytes();
    vec![0xD5, 0x00, c0, c1]
}
fn alloc_odt(daq: u16, count: u8) -> Vec<u8> {
    let [d0, d1] = daq.to_le_bytes();
    vec![0xD4, 0x00, d0, d1, count]
}
fn alloc_odt_entry(daq: u16, odt: u8, count: u8) -> Vec<u8> {
    let [d0, d1] = daq.to_le_bytes();
    vec![0xD3, 0x00, d0, d1, odt, count]
}

#[test]
fn the_full_allocation_sequence_succeeds() {
    let mut s = slave_with_events();
    assert_eq!(s.handle_command(&free_daq()).as_deref(), Some(RES));
    assert_eq!(s.handle_command(&alloc_daq(2)).as_deref(), Some(RES));
    assert_eq!(s.handle_command(&alloc_odt(0, 2)).as_deref(), Some(RES));
    assert_eq!(s.handle_command(&alloc_odt(1, 1)).as_deref(), Some(RES));
    assert_eq!(
        s.handle_command(&alloc_odt_entry(0, 0, 2)).as_deref(),
        Some(RES)
    );
    assert_eq!(
        s.handle_command(&alloc_odt_entry(0, 1, 1)).as_deref(),
        Some(RES)
    );
    assert_eq!(
        s.handle_command(&alloc_odt_entry(1, 0, 1)).as_deref(),
        Some(RES)
    );
}

#[test]
fn allocation_out_of_sequence_is_err_sequence() {
    // ALLOC_DAQ before any FREE_DAQ.
    let mut s = slave_with_events();
    assert_eq!(
        s.handle_command(&alloc_daq(1)).as_deref(),
        Some(ERR_SEQUENCE)
    );

    // ALLOC_ODT directly after FREE_DAQ.
    s.handle_command(&free_daq());
    assert_eq!(
        s.handle_command(&alloc_odt(0, 1)).as_deref(),
        Some(ERR_SEQUENCE)
    );

    // ALLOC_ODT_ENTRY directly after ALLOC_DAQ.
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(1));
    assert_eq!(
        s.handle_command(&alloc_odt_entry(0, 0, 1)).as_deref(),
        Some(ERR_SEQUENCE)
    );

    // ALLOC_DAQ twice in a row.
    assert_eq!(
        s.handle_command(&alloc_daq(1)).as_deref(),
        Some(ERR_SEQUENCE)
    );
}

#[test]
fn alloc_odt_after_entry_allocation_began_is_err_sequence() {
    // Once ALLOC_ODT_ENTRY started, the ODT allocation phase is over.
    let mut s = slave_with_events();
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(2));
    s.handle_command(&alloc_odt(0, 1));
    s.handle_command(&alloc_odt_entry(0, 0, 1));
    assert_eq!(
        s.handle_command(&alloc_odt(1, 1)).as_deref(),
        Some(ERR_SEQUENCE)
    );
}

#[test]
fn free_daq_is_always_allowed_and_restarts_the_sequence() {
    let mut s = slave_with_events();
    assert_eq!(s.handle_command(&free_daq()).as_deref(), Some(RES));
    s.handle_command(&alloc_daq(1));
    s.handle_command(&alloc_odt(0, 1));
    s.handle_command(&alloc_odt_entry(0, 0, 1));
    assert_eq!(s.handle_command(&free_daq()).as_deref(), Some(RES));
    // The old allocation is gone: list 0 no longer exists.
    s.handle_command(&alloc_daq(1));
    assert_eq!(
        s.handle_command(&alloc_odt(1, 1)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    assert_eq!(s.handle_command(&alloc_odt(0, 1)).as_deref(), Some(RES));
}

#[test]
fn allocating_for_undeclared_lists_or_odts_is_out_of_range() {
    let mut s = slave_with_events();
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(1));
    assert_eq!(
        s.handle_command(&alloc_odt(1, 1)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    s.handle_command(&alloc_odt(0, 1));
    assert_eq!(
        s.handle_command(&alloc_odt_entry(0, 1, 1)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    assert_eq!(
        s.handle_command(&alloc_odt_entry(1, 0, 1)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
}

#[test]
fn allocation_beyond_the_limits_is_memory_overflow() {
    // More DAQ lists than the slave will ever hand out PIDs for.
    let mut s = slave_with_events();
    s.handle_command(&free_daq());
    assert_eq!(
        s.handle_command(&alloc_daq(0xFFFF)).as_deref(),
        Some(ERR_MEMORY_OVERFLOW)
    );

    // More total ODTs than the absolute PID space (252) allows.
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(2));
    s.handle_command(&alloc_odt(0, 200));
    assert_eq!(
        s.handle_command(&alloc_odt(1, 53)).as_deref(),
        Some(ERR_MEMORY_OVERFLOW)
    );

    // More entries than could ever fit one ODT of a MAX_DTO packet.
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(1));
    s.handle_command(&alloc_odt(0, 1));
    assert_eq!(
        s.handle_command(&alloc_odt_entry(0, 0, 8)).as_deref(),
        Some(ERR_MEMORY_OVERFLOW)
    );
}

#[test]
fn after_memory_overflow_the_configuration_needs_a_fresh_free_daq() {
    let mut s = slave_with_events();
    s.handle_command(&free_daq());
    assert_eq!(
        s.handle_command(&alloc_daq(0xFFFF)).as_deref(),
        Some(ERR_MEMORY_OVERFLOW)
    );
    // The whole configuration is invalid until FREE_DAQ.
    assert_eq!(
        s.handle_command(&alloc_daq(1)).as_deref(),
        Some(ERR_SEQUENCE)
    );
    s.handle_command(&free_daq());
    assert_eq!(s.handle_command(&alloc_daq(1)).as_deref(), Some(RES));
}

// --- Slice 3: SET_DAQ_PTR / WRITE_DAQ --------------------------------

fn set_daq_ptr(daq: u16, odt: u8, entry: u8) -> Vec<u8> {
    let [d0, d1] = daq.to_le_bytes();
    vec![0xE2, 0x00, d0, d1, odt, entry]
}
fn write_daq(bit_offset: u8, size: u8, ext: u8, addr: u32) -> Vec<u8> {
    let [a0, a1, a2, a3] = addr.to_le_bytes();
    vec![0xE1, bit_offset, size, ext, a0, a1, a2, a3]
}

/// A slave with one allocated list: 1 ODT with 2 entries.
fn allocated_slave() -> Slave<StubMemory> {
    let mut s = slave_with_events();
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(1));
    s.handle_command(&alloc_odt(0, 1));
    s.handle_command(&alloc_odt_entry(0, 0, 2));
    s
}

#[test]
fn write_daq_fills_entries_and_auto_increments_the_pointer() {
    let mut s = allocated_slave();
    assert_eq!(
        s.handle_command(&set_daq_ptr(0, 0, 0)).as_deref(),
        Some(RES)
    );
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 2, 0, 0x1000)).as_deref(),
        Some(RES)
    );
    // The pointer moved to entry 1 by itself.
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 1, 0, 0x1004)).as_deref(),
        Some(RES)
    );
    // Both entries are written; a third write runs past the ODT.
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 1, 0, 0x1005)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
}

#[test]
fn set_daq_ptr_to_a_nonexistent_target_is_out_of_range() {
    let mut s = allocated_slave();
    assert_eq!(
        s.handle_command(&set_daq_ptr(1, 0, 0)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    assert_eq!(
        s.handle_command(&set_daq_ptr(0, 1, 0)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    assert_eq!(
        s.handle_command(&set_daq_ptr(0, 0, 2)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
}

#[test]
fn write_daq_without_a_daq_pointer_is_a_sequence_error() {
    let mut s = allocated_slave();
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 1, 0, 0x1000)).as_deref(),
        Some(ERR_SEQUENCE)
    );
}

#[test]
fn write_daq_rejects_bit_offsets_extensions_and_bad_sizes() {
    let mut s = allocated_slave();
    s.handle_command(&set_daq_ptr(0, 0, 0));
    // Bit-wise DAQ elements are not supported: only 0xFF (none).
    assert_eq!(
        s.handle_command(&write_daq(0x03, 1, 0, 0x1000)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // Only address extension 0 exists in the virtual address space.
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 1, 1, 0x1000)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // Size 0 and sizes beyond MAX_ODT_ENTRY_SIZE (7) are invalid.
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 0, 0, 0x1000)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 8, 0, 0x1000)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // None of the rejected writes consumed the pointer.
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 1, 0, 0x1000)).as_deref(),
        Some(RES)
    );
}

#[test]
fn write_daq_validates_the_address_against_memory_bounds() {
    // Validated at WRITE_DAQ time: entries always point into backed
    // memory, so sampling later cannot fail.
    let mut s = allocated_slave();
    s.handle_command(&set_daq_ptr(0, 0, 0));
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 1, 0, 0x2000)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // The last two bytes exist, three run past the region end.
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 3, 0, 0x100E)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    assert_eq!(
        s.handle_command(&write_daq(0xFF, 2, 0, 0x100E)).as_deref(),
        Some(RES)
    );
}

// --- Slice 4: list mode, start/stop, FIRST_PID -----------------------

const MODE_TIMESTAMP: u8 = 0x10;

fn set_daq_list_mode(mode: u8, daq: u16, event: u16, prescaler: u8, priority: u8) -> Vec<u8> {
    let [d0, d1] = daq.to_le_bytes();
    let [e0, e1] = event.to_le_bytes();
    vec![0xE0, mode, d0, d1, e0, e1, prescaler, priority]
}
fn start_stop_daq_list(mode: u8, daq: u16) -> Vec<u8> {
    let [d0, d1] = daq.to_le_bytes();
    vec![0xDE, mode, d0, d1]
}
fn start_stop_synch(mode: u8) -> Vec<u8> {
    vec![0xDD, mode]
}

/// Two allocated lists: list 0 with 2 ODTs (1 entry each), list 1
/// with 1 ODT (2 entries), all entries written.
fn configured_slave() -> Slave<StubMemory> {
    let mut s = slave_with_events();
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(2));
    s.handle_command(&alloc_odt(0, 2));
    s.handle_command(&alloc_odt(1, 1));
    s.handle_command(&alloc_odt_entry(0, 0, 1));
    s.handle_command(&alloc_odt_entry(0, 1, 1));
    s.handle_command(&alloc_odt_entry(1, 0, 2));
    s.handle_command(&set_daq_ptr(0, 0, 0));
    s.handle_command(&write_daq(0xFF, 2, 0, 0x1000));
    s.handle_command(&set_daq_ptr(0, 1, 0));
    s.handle_command(&write_daq(0xFF, 1, 0, 0x1002));
    s.handle_command(&set_daq_ptr(1, 0, 0));
    s.handle_command(&write_daq(0xFF, 1, 0, 0x1003));
    s.handle_command(&write_daq(0xFF, 2, 0, 0x1004));
    s
}

#[test]
fn set_daq_list_mode_assigns_a_declared_event_and_reads_back() {
    let mut s = configured_slave();
    assert_eq!(
        s.handle_command(&set_daq_list_mode(MODE_TIMESTAMP, 0, 1, 2, 5))
            .as_deref(),
        Some(RES)
    );
    // GET_DAQ_LIST_MODE: mode, 2 reserved, event (u16 LE), prescaler,
    // priority.
    assert_eq!(
        s.handle_command(&[0xDF, 0x00, 0x00, 0x00]).as_deref(),
        Some(&[0xFF, MODE_TIMESTAMP, 0x00, 0x00, 0x01, 0x00, 2, 5][..])
    );
}

#[test]
fn set_daq_list_mode_with_an_undeclared_event_is_out_of_range() {
    let mut s = configured_slave();
    assert_eq!(
        s.handle_command(&set_daq_list_mode(0x00, 0, 9, 1, 0))
            .as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
}

#[test]
fn set_daq_list_mode_rejects_stim_pid_off_and_zero_prescaler() {
    let mut s = configured_slave();
    // DIRECTION = STIM (bit 1): carried in the data model, but STIM
    // is not advertised — rejected as out of range.
    assert_eq!(
        s.handle_command(&set_daq_list_mode(0x02, 0, 0, 1, 0))
            .as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // PID_OFF (bit 5) is not supported with absolute ODT numbering.
    assert_eq!(
        s.handle_command(&set_daq_list_mode(0x20, 0, 0, 1, 0))
            .as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // A prescaler of 0 can never fire.
    assert_eq!(
        s.handle_command(&set_daq_list_mode(0x00, 0, 0, 0, 0))
            .as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // An unknown DAQ list is out of range too.
    assert_eq!(
        s.handle_command(&set_daq_list_mode(0x00, 2, 0, 1, 0))
            .as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
}

#[test]
fn start_stop_daq_list_answers_the_absolute_first_pid() {
    let mut s = configured_slave();
    s.handle_command(&set_daq_list_mode(0x00, 0, 0, 1, 0));
    s.handle_command(&set_daq_list_mode(0x00, 1, 0, 1, 0));
    // Absolute ODT numbering: list 0 owns PIDs 0..=1, list 1 PID 2.
    assert_eq!(
        s.handle_command(&start_stop_daq_list(1, 1)).as_deref(),
        Some(&[0xFF, 0x02][..])
    );
    assert_eq!(
        s.handle_command(&start_stop_daq_list(1, 0)).as_deref(),
        Some(&[0xFF, 0x00][..])
    );
    // Stop answers with FIRST_PID as well.
    assert_eq!(
        s.handle_command(&start_stop_daq_list(0, 0)).as_deref(),
        Some(&[0xFF, 0x00][..])
    );
}

#[test]
fn starting_a_list_whose_mode_was_never_set_is_a_sequence_error() {
    let mut s = configured_slave();
    assert_eq!(
        s.handle_command(&start_stop_daq_list(1, 0)).as_deref(),
        Some(ERR_SEQUENCE)
    );
}

#[test]
fn start_stop_daq_list_on_an_unknown_list_is_out_of_range() {
    let mut s = configured_slave();
    assert_eq!(
        s.handle_command(&start_stop_daq_list(1, 2)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // An unknown mode is invalid, too.
    assert_eq!(
        s.handle_command(&start_stop_daq_list(3, 0)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
}

#[test]
fn starting_a_list_whose_dto_would_overflow_max_dto_is_out_of_range() {
    // List 1's ODT carries 1 + 2 = 3 entry bytes; with PID and a
    // 4-byte timestamp that is 8 — exactly MAX_DTO. One more byte
    // must be rejected at start time.
    let mut s = configured_slave();
    s.handle_command(&set_daq_ptr(1, 0, 0));
    s.handle_command(&write_daq(0xFF, 2, 0, 0x1003));
    s.handle_command(&set_daq_list_mode(MODE_TIMESTAMP, 1, 0, 1, 0));
    assert_eq!(
        s.handle_command(&start_stop_daq_list(1, 1)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
    // Without the timestamp the same list fits.
    s.handle_command(&set_daq_list_mode(0x00, 1, 0, 1, 0));
    assert_eq!(
        s.handle_command(&start_stop_daq_list(1, 1)).as_deref(),
        Some(&[0xFF, 0x02][..])
    );
}

#[test]
fn start_stop_synch_drives_selected_lists() {
    let mut s = configured_slave();
    s.handle_command(&set_daq_list_mode(0x00, 0, 0, 1, 0));
    s.handle_command(&set_daq_list_mode(0x00, 1, 1, 1, 0));
    // Select both, prepare, then start the selection.
    assert_eq!(
        s.handle_command(&start_stop_daq_list(2, 0)).as_deref(),
        Some(&[0xFF, 0x00][..])
    );
    assert_eq!(
        s.handle_command(&start_stop_daq_list(2, 1)).as_deref(),
        Some(&[0xFF, 0x02][..])
    );
    assert_eq!(s.handle_command(&start_stop_synch(3)).as_deref(), Some(RES));
    assert_eq!(s.handle_command(&start_stop_synch(1)).as_deref(), Some(RES));
    // Stop all.
    assert_eq!(s.handle_command(&start_stop_synch(0)).as_deref(), Some(RES));
    // An unknown synch mode is out of range.
    assert_eq!(
        s.handle_command(&start_stop_synch(4)).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
}

// --- Slice 5: sampling into the DTO queue ----------------------------

/// Drains every queued DTO packet.
fn drain(s: &mut Slave<impl Memory>) -> Vec<Vec<u8>> {
    let mut dtos = Vec::new();
    while let Some(dto) = s.pop_dto() {
        dtos.push(dto);
    }
    dtos
}

/// A connected slave over known bytes 0x10..0x1F at 0x1000 with one
/// timestamped list on event 0: ODT0 = 2 bytes @0x1000, ODT1 =
/// 1 byte @0x1002.
fn measuring_slave() -> Slave<StubMemory> {
    let mut s = Slave::with_events(
        StubMemory::new(0x1000, (0x10..0x20).collect()),
        vec![EventChannel::new(0, "step"), EventChannel::new(1, "10ms")],
    );
    s.handle_command(&[0xFF, 0x00]);
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(1));
    s.handle_command(&alloc_odt(0, 2));
    s.handle_command(&alloc_odt_entry(0, 0, 1));
    s.handle_command(&alloc_odt_entry(0, 1, 1));
    s.handle_command(&set_daq_ptr(0, 0, 0));
    s.handle_command(&write_daq(0xFF, 2, 0, 0x1000));
    s.handle_command(&set_daq_ptr(0, 1, 0));
    s.handle_command(&write_daq(0xFF, 1, 0, 0x1002));
    s.handle_command(&set_daq_list_mode(MODE_TIMESTAMP, 0, 0, 1, 0));
    s
}

#[test]
fn trigger_event_samples_running_lists_into_timestamped_dtos() {
    let mut s = measuring_slave();
    s.handle_command(&start_stop_daq_list(1, 0));
    s.trigger_event(0, 0xAABB_CCDD).unwrap();
    let dtos = drain(&mut s);
    // ODT0: absolute PID 0, u32 LE timestamp, then the entry bytes;
    // ODT1: PID 1, entry bytes only. Timestamps are exactly the
    // vECU-supplied sim time (REQ_0008).
    assert_eq!(
        dtos,
        vec![
            vec![0x00, 0xDD, 0xCC, 0xBB, 0xAA, 0x10, 0x11],
            vec![0x01, 0x12],
        ]
    );
}

#[test]
fn lists_only_sample_for_their_assigned_event_and_while_running() {
    let mut s = measuring_slave();
    // Not started yet: triggering produces nothing.
    s.trigger_event(0, 1).unwrap();
    assert!(drain(&mut s).is_empty());
    // Started, but a different event fires: nothing either.
    s.handle_command(&start_stop_daq_list(1, 0));
    s.trigger_event(1, 2).unwrap();
    assert!(drain(&mut s).is_empty());
    // The assigned event fires: two DTOs.
    s.trigger_event(0, 3).unwrap();
    assert_eq!(drain(&mut s).len(), 2);
    // Stopped again: silence.
    s.handle_command(&start_stop_daq_list(0, 0));
    s.trigger_event(0, 4).unwrap();
    assert!(drain(&mut s).is_empty());
}

#[test]
fn sampling_reads_through_the_ecu_page_selectors() {
    // Working page 0 (ECU + XCP start there) vs reference page 1.
    // The master points XCP access at page 1; sampling on the sim
    // thread must still see the ECU page (REQ_0005 seam).
    let memory = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            4,
            vec![
                PageSpec::initialized(PageAccess::ReadWrite, vec![0x01, 0x02, 0x03, 0x04]),
                PageSpec::initialized(PageAccess::ReadOnly, vec![0x99, 0x99, 0x99, 0x99]),
            ],
        )
        .build()
        .unwrap();
    let mut s = Slave::with_events(memory, vec![EventChannel::new(0, "step")]);
    s.handle_command(&[0xFF, 0x00]);
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(1));
    s.handle_command(&alloc_odt(0, 1));
    s.handle_command(&alloc_odt_entry(0, 0, 1));
    s.handle_command(&set_daq_ptr(0, 0, 0));
    s.handle_command(&write_daq(0xFF, 2, 0, 0x1000));
    s.handle_command(&set_daq_list_mode(0x00, 0, 0, 1, 0));
    s.handle_command(&start_stop_daq_list(1, 0));
    // Master switches XCP access to the reference page.
    assert_eq!(
        s.handle_command(&[0xEB, 0x02, 0x00, 0x01]).as_deref(),
        Some(RES)
    );
    s.trigger_event(0, 10).unwrap();
    assert_eq!(drain(&mut s), vec![vec![0x00, 0x01, 0x02]]);
}

#[test]
fn a_prescaler_samples_every_nth_trigger() {
    let mut s = measuring_slave();
    s.handle_command(&set_daq_list_mode(0x00, 0, 0, 2, 0));
    s.handle_command(&start_stop_daq_list(1, 0));
    s.trigger_event(0, 1).unwrap();
    assert!(drain(&mut s).is_empty());
    s.trigger_event(0, 2).unwrap();
    assert_eq!(drain(&mut s).len(), 2);
    s.trigger_event(0, 3).unwrap();
    assert!(drain(&mut s).is_empty());
    s.trigger_event(0, 4).unwrap();
    assert_eq!(drain(&mut s).len(), 2);
}

#[test]
fn unwritten_entries_are_skipped_when_sampling() {
    let mut s = slave_with_events();
    s.handle_command(&free_daq());
    s.handle_command(&alloc_daq(1));
    s.handle_command(&alloc_odt(0, 1));
    s.handle_command(&alloc_odt_entry(0, 0, 2));
    // Only entry 1 is written; entry 0 stays size 0 and contributes
    // no bytes.
    s.handle_command(&set_daq_ptr(0, 0, 1));
    s.handle_command(&write_daq(0xFF, 1, 0, 0x1000));
    s.handle_command(&set_daq_list_mode(0x00, 0, 0, 1, 0));
    s.handle_command(&start_stop_daq_list(1, 0));
    s.trigger_event(0, 1).unwrap();
    assert_eq!(drain(&mut s), vec![vec![0x00, 0x00]]);
}

#[test]
fn a_full_queue_drops_the_whole_event_and_counts_the_overflow() {
    let mut s = measuring_slave();
    s.handle_command(&start_stop_daq_list(1, 0));
    assert_eq!(s.daq_overflow_events(), 0);
    // Each trigger enqueues 2 DTOs; fill the queue exactly.
    for t in 0..ruxcp_core::DAQ_QUEUE_CAPACITY as u32 / 2 {
        s.trigger_event(0, t).unwrap();
    }
    assert_eq!(s.daq_overflow_events(), 0);
    // One more event: no partial DTOs land, the event is dropped.
    s.trigger_event(0, 0xFFFF).unwrap();
    assert_eq!(s.daq_overflow_events(), 1);
    let dtos = drain(&mut s);
    assert_eq!(dtos.len(), ruxcp_core::DAQ_QUEUE_CAPACITY);
    // The last queued DTO still belongs to the last fitting event.
    let last_ts_event = (ruxcp_core::DAQ_QUEUE_CAPACITY as u32 / 2) - 1;
    assert_eq!(dtos[dtos.len() - 2][1..5], last_ts_event.to_le_bytes()[..]);
    // Once drained, sampling resumes.
    s.trigger_event(0, 7).unwrap();
    assert_eq!(drain(&mut s).len(), 2);
    assert_eq!(s.daq_overflow_events(), 1);
}

#[test]
fn free_daq_discards_queued_dtos() {
    let mut s = measuring_slave();
    s.handle_command(&start_stop_daq_list(1, 0));
    s.trigger_event(0, 1).unwrap();
    s.handle_command(&free_daq());
    assert!(drain(&mut s).is_empty());
}

// --- Slice 6: DAQ info commands, resource and status bits ------------

#[test]
fn connect_advertises_the_daq_resource() {
    let mut s = slave_with_events();
    let resp = s.handle_command(&[0xFF, 0x00]).unwrap();
    // RESOURCE: CAL/PAG (0x01) and DAQ (0x04).
    assert_eq!(resp[1], 0x05);
}

#[test]
fn get_status_reports_daq_running_while_any_list_runs() {
    let mut s = measuring_slave();
    let resp = s.handle_command(&[0xFD]).unwrap();
    assert_eq!(resp[1], 0x00);
    s.handle_command(&start_stop_daq_list(1, 0));
    let resp = s.handle_command(&[0xFD]).unwrap();
    assert_eq!(resp[1], 0x40);
    s.handle_command(&start_stop_synch(0));
    let resp = s.handle_command(&[0xFD]).unwrap();
    assert_eq!(resp[1], 0x00);
}

#[test]
fn disconnect_stops_measurement_and_discards_queued_dtos() {
    let mut s = measuring_slave();
    s.handle_command(&start_stop_daq_list(1, 0));
    s.trigger_event(0, 1).unwrap();
    s.handle_command(&[0xFE]);
    assert!(drain(&mut s).is_empty());
    // After reconnecting, the lists are stopped.
    s.handle_command(&[0xFF, 0x00]);
    let resp = s.handle_command(&[0xFD]).unwrap();
    assert_eq!(resp[1], 0x00);
    s.trigger_event(0, 2).unwrap();
    assert!(drain(&mut s).is_empty());
}

#[test]
fn get_daq_processor_info_advertises_dynamic_timestamped_daq() {
    let mut s = slave_with_events();
    let resp = s.handle_command(&[0xDA]);
    // DAQ_PROPERTIES 0x13: dynamic configuration, prescaler
    // supported, timestamps supported. MAX_DAQ 0 (dynamic only),
    // MAX_EVENT_CHANNEL 2, MIN_DAQ 0, DAQ_KEY_BYTE 0x00 (absolute
    // ODT numbering, no optimisations).
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x13, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00][..])
    );
}

#[test]
fn get_daq_resolution_info_advertises_1us_u32_timestamps() {
    let mut s = slave_with_events();
    let resp = s.handle_command(&[0xD9]);
    // Granularity 1 byte, MAX_ODT_ENTRY_SIZE 7 for DAQ; STIM not
    // served (granularity 1, size 0). TIMESTAMP_MODE 0x34: 4-byte
    // timestamp, unit 1 microsecond; TIMESTAMP_TICKS 1 — matching
    // the u32 microsecond sim time of trigger_event/GET_DAQ_CLOCK.
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x01, 0x07, 0x01, 0x00, 0x34, 0x01, 0x00][..])
    );
}

#[test]
fn get_daq_event_info_describes_declared_events_only() {
    let mut s = slave_with_events();
    let resp = s.handle_command(&[0xD7, 0x00, 0x01, 0x00]);
    // DAQ_EVENT_PROPERTIES 0x84: DAQ direction only, consistency =
    // event channel (the whole event samples as one snapshot).
    // MAX_DAQ_LIST 0xFF (no per-event limit), name not served via
    // MTA (length 0), not cyclic (time cycle/unit 0), priority 0.
    assert_eq!(
        resp.as_deref(),
        Some(&[0xFF, 0x84, 0xFF, 0x00, 0x00, 0x00, 0x00][..])
    );
    assert_eq!(
        s.handle_command(&[0xD7, 0x00, 0x09, 0x00]).as_deref(),
        Some(ERR_OUT_OF_RANGE)
    );
}

#[test]
fn truncated_daq_pointer_commands_are_syntax_errors() {
    let mut s = allocated_slave();
    for cmd in [&[0xE2u8, 0x00, 0x00][..], &[0xE1, 0xFF, 1, 0][..]] {
        assert_eq!(
            s.handle_command(cmd).as_deref(),
            Some(&[0xFE, 0x21][..]),
            "cmd {:#04x?}",
            cmd[0]
        );
    }
}

#[test]
fn truncated_allocation_commands_are_syntax_errors() {
    let mut s = slave_with_events();
    s.handle_command(&free_daq());
    for cmd in [&[0xD5u8, 0x00][..], &[0xD4, 0x00, 0x00][..], &[0xD3][..]] {
        assert_eq!(
            s.handle_command(cmd).as_deref(),
            Some(&[0xFE, 0x21][..]),
            "cmd {:#04x?}",
            cmd[0]
        );
    }
}
