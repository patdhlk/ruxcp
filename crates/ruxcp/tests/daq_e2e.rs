//! The ISSUE_0005 verify criterion over a real transport: a master
//! allocates a DAQ list on a declared event channel, a sim-loop
//! thread triggers the event with known sim times while mutating
//! known memory, and the received DTOs carry exactly the sim state
//! at each trigger with timestamps equal to the passed sim times —
//! reproducibly across two runs.

use std::net::UdpSocket;
use std::time::Duration;

use ruxcp::{
    EventChannel, Memory as _, PageAccess, PageSpec, SegmentedMemory, SharedSlave, Slave,
    UdpServer, frame,
};

const STEPS: u32 = 5;

/// One full measurement session; returns the framed DTO stream
/// (CTR + packet bytes) the master received.
async fn measurement_session() -> Vec<(u16, Vec<u8>)> {
    let memory = SegmentedMemory::builder()
        .segment(0, 0x1000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .build()
        .unwrap();
    let shared = SharedSlave::new(Slave::with_events(
        memory,
        vec![EventChannel::new(0, "step")],
    ));
    let trigger = shared.clone();

    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    tokio::spawn(server.serve(shared));

    let master = UdpSocket::bind("127.0.0.1:0").unwrap();
    master.connect(addr).unwrap();
    master
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut buf = [0u8; 1500];

    // FREE → ALLOC_DAQ → ALLOC_ODT → ALLOC_ODT_ENTRY → SET_DAQ_PTR →
    // WRITE_DAQ (2 bytes @0x1000) → SET_DAQ_LIST_MODE (timestamps,
    // event 0) → START_STOP_DAQ_LIST (start).
    let setup: Vec<Vec<u8>> = vec![
        vec![0xFF, 0x00],
        vec![0xD6],
        vec![0xD5, 0x00, 0x01, 0x00],
        vec![0xD4, 0x00, 0x00, 0x00, 0x01],
        vec![0xD3, 0x00, 0x00, 0x00, 0x00, 0x01],
        vec![0xE2, 0x00, 0x00, 0x00, 0x00, 0x00],
        vec![0xE1, 0xFF, 0x02, 0x00, 0x00, 0x10, 0x00, 0x00],
        vec![0xE0, 0x10, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00],
        vec![0xDE, 0x01, 0x00, 0x00],
    ];
    for (i, packet) in setup.iter().enumerate() {
        master.send(&frame::encode(i as u16, packet)).unwrap();
        let n = master.recv(&mut buf).unwrap();
        let (_, resp) = frame::decode(&buf[..n]).unwrap();
        assert_eq!(resp[0], 0xFF, "setup command {i} failed: {resp:02x?}");
    }

    // The vECU's sim loop: each step writes known state through the
    // shared handle, then triggers the event at a known sim time.
    let sim = std::thread::spawn(move || {
        for step in 1..=STEPS {
            trigger.with_slave(|s| {
                s.memory_mut()
                    .write(0x1000, &[step as u8, 0x10 + step as u8])
                    .unwrap();
            });
            trigger.trigger_event(0, step * 1000).unwrap();
        }
        trigger.with_slave(|s| s.daq_overflow_events())
    });
    assert_eq!(sim.join().unwrap(), 0, "DTO queue overflowed");

    let mut dtos = Vec::new();
    for _ in 0..STEPS {
        let n = master.recv(&mut buf).unwrap();
        let (ctr, packet) = frame::decode(&buf[..n]).unwrap();
        dtos.push((ctr, packet.to_vec()));
    }
    dtos
}

#[tokio::test(flavor = "multi_thread")]
async fn master_receives_sim_state_with_exact_sim_timestamps_reproducibly() {
    let first = measurement_session().await;

    for (i, (_ctr, dto)) in first.iter().enumerate() {
        let step = i as u32 + 1;
        // PID 0, u32 LE timestamp == the passed sim time exactly,
        // then the two bytes the sim wrote in that very step.
        let mut expected = vec![0x00];
        expected.extend_from_slice(&(step * 1000).to_le_bytes());
        expected.extend_from_slice(&[step as u8, 0x10 + step as u8]);
        assert_eq!(*dto, expected, "DTO for step {step}");
    }

    // Bit-reproducible: a second identical run yields the identical
    // framed stream, CTRs included.
    let second = measurement_session().await;
    assert_eq!(first, second);
}
