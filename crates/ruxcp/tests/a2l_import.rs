//! ISSUE_0008 slice 4 (REQ_0010): the golden round trip. The
//! canonical A2L generated from a registry parses back into an
//! equivalent memory layout — segment numbers, bases, lengths, page
//! counts and permissions match the originating registry exactly —
//! and `memory_from_a2l` builds a `SegmentedMemory` that enforces
//! that layout.

use ruxcp::{
    A2lConfig, Accessor, Conversion, EntryOptions, Memory, PageAccess, PageSpec, Registry,
    WriteError, generate_a2l, memory_from_a2l,
};

/// The ISSUE_0007 golden-test registry (a2l_generate.rs).
fn demo_registry() -> Registry {
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 16, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .unwrap();
    reg.segment(
        1,
        0x2000,
        8,
        vec![
            PageSpec::blank(PageAccess::ReadWrite),
            PageSpec::blank(PageAccess::ReadOnly),
        ],
    )
    .unwrap();
    reg.event(0, "10ms").unwrap();
    reg.measurement_with::<f32>(
        "speed",
        0,
        &[0],
        EntryOptions {
            unit: Some("km/h".into()),
            limits: Some((0.0, 250.0)),
            conversion: Conversion::Identity,
        },
    )
    .unwrap();
    reg.measurement::<u16>("rpm", 0, &[0]).unwrap();
    reg.characteristic_with::<f32>(
        "gain",
        1,
        EntryOptions {
            unit: None,
            limits: Some((-10.0, 10.0)),
            conversion: Conversion::Linear {
                factor: 0.5,
                offset: 1.0,
            },
        },
    )
    .unwrap();
    reg
}

fn golden() -> String {
    generate_a2l(
        &demo_registry(),
        &A2lConfig {
            project: "vecu".into(),
            module: "ecu".into(),
            host: "127.0.0.1".into(),
            udp_port: Some(5555),
            tcp_port: Some(5556),
        },
    )
}

#[test]
fn golden_a2l_parses_back_into_the_registry_layout() {
    let reg = demo_registry();
    let parsed = ruxcp::a2l::A2l::parse(&golden()).unwrap();

    // Segments: number, base, length, page count + permissions.
    assert_eq!(parsed.segments.len(), reg.segments().len());
    for (seg, decl) in parsed.segments.iter().zip(reg.segments()) {
        assert_eq!(seg.number, decl.number);
        assert_eq!(seg.address, decl.base);
        assert_eq!(seg.length, decl.length);
        assert_eq!(seg.pages.len(), decl.pages.len());
        for (page, spec) in seg.pages.iter().zip(&decl.pages) {
            assert_eq!(page.writable, spec.access == PageAccess::ReadWrite);
        }
    }

    // Events.
    assert_eq!(parsed.events.len(), 1);
    assert_eq!(parsed.events[0].id, 0);
    assert_eq!(parsed.events[0].name, "10ms");

    // Entries: names, addresses, datatypes, event linkage.
    let meas: Vec<_> = parsed
        .measurements
        .iter()
        .map(|m| (m.name.as_str(), m.address, m.datatype, m.events.clone()))
        .collect();
    assert_eq!(
        meas,
        vec![
            (
                "speed",
                reg.measurements()[0].address,
                ruxcp::a2l::DataType::Float32Ieee,
                vec![0]
            ),
            (
                "rpm",
                reg.measurements()[1].address,
                ruxcp::a2l::DataType::Uword,
                vec![0]
            ),
        ]
    );
    assert_eq!(parsed.characteristics.len(), 1);
    let gain = &parsed.characteristics[0];
    assert_eq!(gain.name, "gain");
    assert_eq!(gain.address, reg.characteristics()[0].address);
    assert_eq!(gain.datatype, ruxcp::a2l::DataType::Float32Ieee);
    assert_eq!(
        gain.conversion,
        ruxcp::a2l::Conversion::Linear {
            factor: 0.5,
            offset: 1.0
        }
    );

    // Protocol and transport parameters survive too.
    assert_eq!(parsed.max_cto, ruxcp::MAX_CTO);
    assert_eq!(parsed.max_dto, ruxcp::MAX_DTO);
    assert_eq!(parsed.udp.as_ref().unwrap().port, 5555);
    assert_eq!(parsed.tcp.as_ref().unwrap().port, 5556);
}

#[test]
fn memory_from_a2l_rebuilds_the_segmented_memory() {
    let parsed = ruxcp::a2l::A2l::parse(&golden()).unwrap();
    let mut mem = memory_from_a2l(&parsed).unwrap();

    let s0 = mem.segment_info(0).unwrap();
    assert_eq!((s0.base, s0.length, s0.pages), (0x1000, 16, 1));
    let s1 = mem.segment_info(1).unwrap();
    assert_eq!((s1.base, s1.length, s1.pages), (0x2000, 8, 2));
    assert_eq!(mem.segment_count(), 2);

    // Page permissions are live: page 0 of segment 1 is writable,
    // page 1 is the read-only reference page.
    mem.write(0x2000, &[1, 2, 3, 4]).unwrap();
    mem.set_page(Accessor::Xcp, 1, 1).unwrap();
    assert_eq!(
        mem.write(0x2000, &[1, 2, 3, 4]),
        Err(WriteError::WriteProtected)
    );
}

#[test]
fn memory_from_a2l_rejects_layouts_the_memory_model_cannot_hold() {
    let text = "\
/begin PROJECT p \"\"
  /begin MODULE m \"\"
    /begin MOD_PAR \"\"
      /begin MEMORY_SEGMENT a \"\" DATA RAM INTERN 0x1000 0x100 -1 -1 -1 -1 -1
      /end MEMORY_SEGMENT
      /begin MEMORY_SEGMENT b \"\" DATA RAM INTERN 0x1080 0x100 -1 -1 -1 -1 -1
      /end MEMORY_SEGMENT
    /end MOD_PAR
  /end MODULE
/end PROJECT
";
    let parsed = ruxcp::a2l::A2l::parse(text).unwrap();
    assert!(memory_from_a2l(&parsed).is_err(), "overlapping segments");
}
