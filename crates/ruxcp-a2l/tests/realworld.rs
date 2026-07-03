//! ISSUE_0008 slice 5 (REQ_0010): a hand-written, vendor-shaped A2L
//! that did NOT come from ruxcp's emitter — tabs, single-line blocks,
//! decorative comments, an A2ML section, XCPplus-wrapped and
//! CANAPE_EXT IF_DATA, unknown keywords and blocks, a MEMORY_SEGMENT
//! without any IF_DATA — parses into segments whose numbers,
//! addresses, and page permissions match its memory description.

use ruxcp_a2l::{A2l, Conversion, DataType, Page};

const VENDOR: &str = include_str!("fixtures/vendor.a2l");

#[test]
fn vendor_file_segments_match_its_memory_segment_entries() {
    let a2l = A2l::parse(VENDOR).unwrap();
    assert_eq!(a2l.project, "ECU_Description");
    assert_eq!(a2l.module, "CPU");

    assert_eq!(a2l.segments.len(), 2);
    let flash = &a2l.segments[0];
    assert_eq!(flash.name, "Dst00810000");
    assert_eq!(flash.number, 0, "from the XCPplus-wrapped SEGMENT");
    assert_eq!(flash.address, 0x0081_0000);
    assert_eq!(flash.length, 0x0001_0000);
    // The file lists PAGE 0x01 (read-only FLASH) before PAGE 0x00
    // (working page): pages are placed by their declared page
    // number, not file order.
    assert_eq!(
        flash.pages,
        vec![Page { writable: true }, Page { writable: false }]
    );

    let ram = &a2l.segments[1];
    assert_eq!(ram.name, "Dst00A00000");
    assert_eq!(ram.number, 1, "declaration-order fallback, no IF_DATA");
    assert_eq!(ram.address, 0x00A0_0000);
    assert_eq!(ram.length, 0x8000);
    assert_eq!(ram.pages, vec![Page { writable: true }]);
}

#[test]
fn vendor_file_entries_and_transport_are_extracted() {
    let a2l = A2l::parse(VENDOR).unwrap();

    // The scalar VALUE characteristic is modeled; the MAP is skipped.
    assert_eq!(a2l.characteristics.len(), 1);
    let limit = &a2l.characteristics[0];
    assert_eq!(limit.name, "K_LimitRpm");
    assert_eq!(limit.address, 0x0081_0040);
    assert_eq!(limit.datatype, DataType::Uword);
    assert_eq!(limit.unit.as_deref(), Some("1/min"));
    assert_eq!(
        limit.conversion,
        Conversion::Linear {
            factor: 0.25,
            offset: 0.0
        }
    );

    // Measurements: N (with two fixed events), Gear (verbal table
    // degrades to identity); the address-less one is skipped.
    assert_eq!(a2l.measurements.len(), 2);
    let n = &a2l.measurements[0];
    assert_eq!(n.name, "N");
    assert_eq!(n.address, 0x00A0_0010);
    assert_eq!(n.datatype, DataType::Uword);
    assert_eq!(n.events, vec![0, 1]);
    let gear = &a2l.measurements[1];
    assert_eq!(gear.name, "Gear");
    assert_eq!(gear.address, 0x00A0_0014);
    assert_eq!(gear.conversion, Conversion::Identity);

    // Module IF_DATA XCP: protocol layer, events, UDP transport.
    assert_eq!(a2l.max_cto, 0xFA);
    assert_eq!(a2l.max_dto, 0x0578);
    assert_eq!(a2l.events.len(), 2);
    assert_eq!(a2l.events[0].name, "10ms task");
    assert_eq!(a2l.events[1].id, 1);
    let udp = a2l.udp.as_ref().unwrap();
    assert_eq!(udp.port, 0x15B3);
    assert_eq!(udp.address, "192.168.0.42");
    assert!(a2l.tcp.is_none());
}
