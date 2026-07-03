//! ISSUE_0007 slice 2: the typed vECU accessors — a sim loop updates
//! measurements and reads characteristics through handles, without
//! hand-computing addresses or encodings.

use ruxcp_core::{PageAccess, PageSpec, Registry, cmd};

/// Builds `SHORT_UPLOAD n bytes @ addr` (ext 0).
fn short_upload(addr: u32, n: u8) -> Vec<u8> {
    let [a0, a1, a2, a3] = addr.to_le_bytes();
    vec![cmd::SHORT_UPLOAD, n, 0x00, 0x00, a0, a1, a2, a3]
}

#[test]
fn measurement_set_is_visible_to_the_master_as_little_endian_bytes() {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 16, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .unwrap();
    let speed = reg.measurement::<f32>("speed", 0, &[]).unwrap();
    let rpm = reg.measurement::<u16>("rpm", 0, &[]).unwrap();
    let mut slave = reg.build_slave();

    speed.set(&mut slave, 88.5_f32).unwrap();
    rpm.set(&mut slave, 3000_u16).unwrap();

    slave.handle_command(&[cmd::CONNECT, 0x00]).unwrap();
    let resp = slave
        .handle_command(&short_upload(speed.address(), 4))
        .unwrap();
    assert_eq!(&resp[1..], 88.5_f32.to_le_bytes());
    let resp = slave
        .handle_command(&short_upload(rpm.address(), 2))
        .unwrap();
    assert_eq!(&resp[1..], 3000_u16.to_le_bytes());

    // The handle reads back what it wrote (ECU view).
    assert_eq!(speed.get(&slave).unwrap(), 88.5);
    assert_eq!(rpm.get(&slave).unwrap(), 3000);
}

#[test]
fn characteristic_get_sees_a_download_only_after_the_sync_point() {
    let mut reg = Registry::new();
    reg.segment(
        1,
        0x2000,
        8,
        vec![
            // RAM working page, active; ROM reference page behind it.
            PageSpec::blank(PageAccess::ReadWrite),
            PageSpec::initialized(PageAccess::ReadOnly, 1.5_f32.to_le_bytes().repeat(2)),
        ],
    )
    .unwrap();
    let gain = reg.characteristic::<f32>("gain", 1).unwrap();
    let mut slave = reg.build_slave();

    slave.handle_command(&[cmd::CONNECT, 0x00]).unwrap();
    // SET_MTA to the A2L-assigned address, DOWNLOAD 4 bytes.
    let [a0, a1, a2, a3] = gain.address().to_le_bytes();
    let resp = slave
        .handle_command(&[cmd::SET_MTA, 0x00, 0x00, 0x00, a0, a1, a2, a3])
        .unwrap();
    assert_eq!(resp[0], 0xFF);
    let mut dl = vec![cmd::DOWNLOAD, 4];
    dl.extend_from_slice(&2.25_f32.to_le_bytes());
    let resp = slave.handle_command(&dl).unwrap();
    assert_eq!(resp[0], 0xFF);

    // Acknowledged but queued: the sim still sees the old value.
    assert_eq!(gain.get(&slave).unwrap(), 0.0);
    slave.apply_pending_writes();
    assert_eq!(gain.get(&slave).unwrap(), 2.25);
}

#[test]
fn handle_accessors_report_out_of_range_addresses() {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .unwrap();
    let m = reg.measurement::<u32>("m", 0, &[]).unwrap();
    // A slave over *different* memory than the registry laid out.
    let mut other = Registry::new();
    other
        .segment(0, 0x9000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .unwrap();
    let mut slave = other.build_slave();
    assert!(m.set(&mut slave, 1_u32).is_err());
    assert!(m.get(&slave).is_err());
}
