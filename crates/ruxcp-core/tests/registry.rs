//! ISSUE_0007 slice 1: the typed registration API — one source of
//! truth declaring segments, events, measurements and characteristics,
//! with ruxcp assigning the addresses and building the slave.

use ruxcp_core::{LayoutError, Memory as _, PageAccess, PageSpec, Registry, RegistryError, Scalar};

fn rw_page() -> Vec<PageSpec> {
    vec![PageSpec::blank(PageAccess::ReadWrite)]
}

#[test]
fn assigns_packed_aligned_addresses_within_the_declared_segment() {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 64, rw_page()).unwrap();
    reg.event(0, "step").unwrap();
    let a = reg.measurement::<u8>("a", 0, &[0]).unwrap();
    // One byte used; an f32 must skip to the next 4-byte boundary.
    let b = reg.measurement::<f32>("b", 0, &[0]).unwrap();
    let c = reg.measurement::<u16>("c", 0, &[0]).unwrap();
    assert_eq!(a.address(), 0x1000);
    assert_eq!(b.address(), 0x1004);
    assert_eq!(c.address(), 0x1008);
}

#[test]
fn measurements_and_characteristics_share_a_segment_cursor() {
    let mut reg = Registry::new();
    reg.segment(3, 0x2000, 16, rw_page()).unwrap();
    let m = reg.measurement::<u32>("m", 3, &[]).unwrap();
    let c = reg.characteristic::<u32>("c", 3).unwrap();
    assert_eq!(m.address(), 0x2000);
    assert_eq!(c.address(), 0x2004);
}

#[test]
fn a_full_segment_overflows() {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 4, rw_page()).unwrap();
    reg.measurement::<f32>("fits", 0, &[]).unwrap();
    assert_eq!(
        reg.measurement::<u8>("does_not", 0, &[]).unwrap_err(),
        RegistryError::SegmentOverflow {
            segment: 0,
            name: "does_not".into()
        }
    );
    // Alignment padding counts against the segment too.
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 5, rw_page()).unwrap();
    reg.measurement::<u8>("a", 0, &[]).unwrap();
    assert_eq!(
        reg.measurement::<u32>("b", 0, &[]).unwrap_err(),
        RegistryError::SegmentOverflow {
            segment: 0,
            name: "b".into()
        }
    );
}

#[test]
fn registration_validates_segment_event_and_name() {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 64, rw_page()).unwrap();
    reg.event(1, "step").unwrap();
    assert_eq!(
        reg.measurement::<u8>("m", 9, &[1]).unwrap_err(),
        RegistryError::UnknownSegment { segment: 9 }
    );
    assert_eq!(
        reg.measurement::<u8>("m", 0, &[2]).unwrap_err(),
        RegistryError::UnknownEvent { event: 2 }
    );
    reg.measurement::<u8>("m", 0, &[1]).unwrap();
    // One namespace across measurements and characteristics.
    assert_eq!(
        reg.characteristic::<u8>("m", 0).unwrap_err(),
        RegistryError::DuplicateName { name: "m".into() }
    );
    for bad in ["", "1abc", "has space", "dash-ed"] {
        assert_eq!(
            reg.measurement::<u8>(bad, 0, &[]).unwrap_err(),
            RegistryError::InvalidName { name: bad.into() }
        );
    }
}

#[test]
fn characteristics_require_a_writable_initially_active_page() {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 8, vec![PageSpec::blank(PageAccess::ReadOnly)])
        .unwrap();
    assert_eq!(
        reg.characteristic::<u8>("k", 0).unwrap_err(),
        RegistryError::NotWritable { segment: 0 }
    );
    // Working page first, reference page second: fine.
    let mut reg = Registry::new();
    reg.segment(
        0,
        0x1000,
        8,
        vec![
            PageSpec::blank(PageAccess::ReadWrite),
            PageSpec::blank(PageAccess::ReadOnly),
        ],
    )
    .unwrap();
    reg.characteristic::<u8>("k", 0).unwrap();
}

#[test]
fn segment_and_event_declarations_are_validated() {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 8, rw_page()).unwrap();
    assert_eq!(
        reg.segment(0, 0x9000, 8, rw_page()).unwrap_err(),
        RegistryError::Layout(LayoutError::DuplicateSegmentNumber { segment: 0 })
    );
    assert_eq!(
        reg.segment(1, 0x1004, 8, rw_page()).unwrap_err(),
        RegistryError::Layout(LayoutError::OverlappingSegments {
            first: 0,
            second: 1
        })
    );
    assert_eq!(
        reg.segment(1, 0x2000, 0, rw_page()).unwrap_err(),
        RegistryError::Layout(LayoutError::ZeroLength { segment: 1 })
    );
    assert_eq!(
        reg.segment(1, 0x2000, 8, vec![]).unwrap_err(),
        RegistryError::Layout(LayoutError::NoPages { segment: 1 })
    );
    assert_eq!(
        reg.segment(1, u32::MAX, 8, rw_page()).unwrap_err(),
        RegistryError::Layout(LayoutError::AddressOverflow { segment: 1 })
    );
    assert_eq!(
        reg.segment(
            1,
            0x2000,
            8,
            vec![PageSpec::initialized(PageAccess::ReadWrite, vec![0; 3])]
        )
        .unwrap_err(),
        RegistryError::Layout(LayoutError::PageContentsLengthMismatch {
            segment: 1,
            page: 0
        })
    );
    reg.event(0, "step").unwrap();
    assert_eq!(
        reg.event(0, "again").unwrap_err(),
        RegistryError::DuplicateEvent { event: 0 }
    );
}

#[test]
fn describes_registered_entries_with_metadata() {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 64, rw_page()).unwrap();
    reg.event(0, "10ms").unwrap();
    reg.measurement_with::<f32>(
        "speed",
        0,
        &[0],
        ruxcp_core::EntryOptions {
            unit: Some("km/h".into()),
            limits: Some((0.0, 250.0)),
            conversion: ruxcp_core::Conversion::Linear {
                factor: 0.5,
                offset: 10.0,
            },
        },
    )
    .unwrap();
    reg.characteristic::<i16>("bias", 0).unwrap();

    let m = &reg.measurements()[0];
    assert_eq!(m.name, "speed");
    assert_eq!(m.scalar, Scalar::F32);
    assert_eq!(m.segment, 0);
    assert_eq!(m.address, 0x1000);
    assert_eq!(m.events, vec![0]);
    assert_eq!(m.unit.as_deref(), Some("km/h"));
    assert_eq!((m.lower_limit, m.upper_limit), (0.0, 250.0));
    assert_eq!(
        m.conversion,
        ruxcp_core::Conversion::Linear {
            factor: 0.5,
            offset: 10.0
        }
    );

    let c = &reg.characteristics()[0];
    assert_eq!(c.name, "bias");
    assert_eq!(c.scalar, Scalar::I16);
    assert_eq!(c.address, 0x1004);
    assert!(c.events.is_empty());
    assert_eq!(c.unit, None);
    // Default limits are the scalar's representable range.
    assert_eq!(
        (c.lower_limit, c.upper_limit),
        (f64::from(i16::MIN), f64::from(i16::MAX))
    );
    assert_eq!(c.conversion, ruxcp_core::Conversion::Identity);

    assert_eq!(reg.segments().len(), 1);
    assert_eq!(reg.segments()[0].number, 0);
    assert_eq!(reg.events().len(), 1);
    assert_eq!(reg.events()[0].name, "10ms");
}

#[test]
fn builds_a_slave_with_the_declared_segments_and_events() {
    let mut reg = Registry::new();
    reg.segment(
        0,
        0x1000,
        8,
        vec![PageSpec::initialized(PageAccess::ReadWrite, vec![7; 8])],
    )
    .unwrap();
    reg.segment(1, 0x2000, 4, rw_page()).unwrap();
    reg.event(0, "step").unwrap();
    let slave = reg.build_slave();
    assert_eq!(slave.events().len(), 1);
    assert_eq!(slave.events()[0].id, 0);
    let info = slave.memory().segment_info(0).unwrap();
    assert_eq!((info.base, info.length, info.pages), (0x1000, 8, 1));
    let mut buf = [0u8; 2];
    slave.memory().ecu_read(0x1000, &mut buf).unwrap();
    assert_eq!(buf, [7, 7]);
    assert!(slave.memory().segment_info(1).is_some());
}
