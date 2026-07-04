//! End-to-end over a transport with a user-backed page (ISSUE_0009
//! verify #4, ADR_0003): serve a slave whose working page is backed by
//! the test's own `Arc<Mutex<Vec<u8>>>` and drive DOWNLOAD/UPLOAD from
//! a real UDP master, observing the user buffer mutate after the sync
//! point.

use std::net::UdpSocket;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ruxcp::{
    EventChannel, MemoryRegion, PageAccess, PageDecl, PageSpec, SegmentedMemory, SharedSlave,
    Slave, UdpServer, frame,
};

/// A page buffer shared between the test (the "sim") and the served
/// slave, backing storage owned outside ruxcp.
#[derive(Clone)]
struct SharedRegion {
    buf: Arc<Mutex<Vec<u8>>>,
}

impl MemoryRegion for SharedRegion {
    fn len(&self) -> usize {
        self.buf.lock().unwrap().len()
    }

    fn read(&self, offset: usize, buf: &mut [u8]) {
        buf.copy_from_slice(&self.buf.lock().unwrap()[offset..offset + buf.len()]);
    }

    fn write(&mut self, offset: usize, data: &[u8]) {
        self.buf.lock().unwrap()[offset..offset + data.len()].copy_from_slice(data);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn user_backed_page_served_end_to_end_over_udp() {
    let region = SharedRegion {
        buf: Arc::new(Mutex::new(vec![0x10, 0x11, 0x12, 0x13])),
    };
    let mem = SegmentedMemory::builder()
        .segment_backed(
            0,
            0x2000,
            4,
            vec![
                PageDecl::backed(PageAccess::ReadWrite, Box::new(region.clone())),
                PageDecl::owned(PageSpec::initialized(
                    PageAccess::ReadOnly,
                    vec![0x90, 0x91, 0x92, 0x93],
                )),
            ],
        )
        .build()
        .unwrap();
    let shared = SharedSlave::new(Slave::with_events(mem, vec![EventChannel::new(0, "step")]));
    let sim = shared.clone();

    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    tokio::spawn(server.serve(shared));

    let master = UdpSocket::bind("127.0.0.1:0").unwrap();
    master.connect(addr).unwrap();
    master
        .set_read_timeout(Some(Duration::from_secs(2)))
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

    // CONNECT, then DOWNLOAD four bytes into the user-backed page.
    assert_eq!(request(&[0xFF, 0x00])[0], 0xFF);
    assert_eq!(
        request(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00]),
        [0xFF, 0x10, 0x11, 0x12, 0x13]
    );
    assert_eq!(
        request(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00]),
        [0xFF]
    );
    assert_eq!(request(&[0xF0, 0x04, 0xDE, 0xAD, 0xBE, 0xEF]), [0xFF]);

    // Read-your-writes over the overlay via UPLOAD.
    assert_eq!(
        request(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00]),
        [0xFF, 0xDE, 0xAD, 0xBE, 0xEF]
    );
    // The user buffer is still untouched before the sync point.
    assert_eq!(*region.buf.lock().unwrap(), vec![0x10, 0x11, 0x12, 0x13]);

    // The sim thread passes a sync point: the queued write lands in the
    // user's own buffer through MemoryRegion::write.
    sim.trigger_event(0, 0).unwrap();
    assert_eq!(*region.buf.lock().unwrap(), vec![0xDE, 0xAD, 0xBE, 0xEF]);
}
