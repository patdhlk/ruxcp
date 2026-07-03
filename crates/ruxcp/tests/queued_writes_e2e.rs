//! The ISSUE_0006 torn-write criterion over a real transport: a
//! master streams multi-byte DOWNLOADs over UDP while a sim thread
//! interleaves ecu_read observations and sync points through the
//! shared handle — no observation may ever see a partially applied
//! write.

use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use ruxcp::{
    EventChannel, PageAccess, PageSpec, SegmentedMemory, SharedSlave, Slave, UdpServer, frame,
};

const ROUNDS: u8 = 20;

#[tokio::test(flavor = "multi_thread")]
async fn sim_thread_never_observes_torn_downloads() {
    let memory = SegmentedMemory::builder()
        .segment(0, 0x1000, 4, vec![PageSpec::blank(PageAccess::ReadWrite)])
        .build()
        .unwrap();
    let shared = SharedSlave::new(Slave::with_events(
        memory,
        vec![EventChannel::new(0, "step")],
    ));
    let sim_handle = shared.clone();
    let verify = shared.clone();

    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    tokio::spawn(server.serve(shared));

    // The sim thread: observe + sync in a tight loop. Every
    // observation runs under the slave mutex, atomically with
    // respect to command handling, and must never see a mix of two
    // rounds (or two halves of one round's DOWNLOAD).
    let done = std::sync::Arc::new(AtomicBool::new(false));
    let stop = done.clone();
    let sim = std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            sim_handle.with_slave(|s| {
                let mut buf = [0u8; 4];
                s.memory().ecu_read(0x1000, &mut buf).unwrap();
                assert!(
                    buf.iter().all(|&b| b == buf[0]),
                    "torn value before sync: {buf:02x?}"
                );
                s.apply_pending_writes();
                s.memory().ecu_read(0x1000, &mut buf).unwrap();
                assert!(
                    buf.iter().all(|&b| b == buf[0]),
                    "torn value after sync: {buf:02x?}"
                );
            });
            std::thread::yield_now();
        }
    });

    let master = UdpSocket::bind("127.0.0.1:0").unwrap();
    master.connect(addr).unwrap();
    master
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut buf = [0u8; 1500];
    let mut ctr = 0u16;
    let mut request = |packet: &[u8]| -> Vec<u8> {
        master.send(&frame::encode(ctr, packet)).unwrap();
        ctr = ctr.wrapping_add(1);
        let n = master.recv(&mut buf).unwrap();
        let (_, resp) = frame::decode(&buf[..n]).unwrap();
        resp.to_vec()
    };

    assert_eq!(request(&[0xFF, 0x00])[0], 0xFF);
    for k in 1..=ROUNDS {
        assert_eq!(
            request(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]),
            [0xFF]
        );
        assert_eq!(request(&[0xF0, 0x04, k, k, k, k]), [0xFF]);
        // Read-your-writes holds over the wire regardless of whether
        // the sim thread already applied this round.
        assert_eq!(
            request(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]),
            [0xFF, k, k, k, k]
        );
    }

    done.store(true, Ordering::Relaxed);
    sim.join().expect("sim thread observed a torn write");

    // Deterministic tail: one explicit sync point through the shared
    // handle lands whatever the sim loop had not applied yet, then
    // the final round's value is fully visible ECU-side.
    verify.apply_pending_writes();
    let last = verify.with_slave(|s| {
        let mut buf = [0u8; 4];
        s.memory().ecu_read(0x1000, &mut buf).unwrap();
        buf
    });
    assert_eq!(last, [ROUNDS; 4]);
}
