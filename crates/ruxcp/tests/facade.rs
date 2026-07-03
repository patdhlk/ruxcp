//! The turnkey path through the `ruxcp` facade alone: build a slave
//! over a small segmented memory region and serve it on a UDP or TCP
//! address in a few lines, then upload known bytes as a master would.

use std::io::{Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::time::Duration;

use ruxcp::{
    Accessor, Memory as _, PageAccess, PageSpec, SegmentedMemory, Slave, TcpServer, UdpServer,
    frame,
};

/// One segment with one RAM page holding four known bytes at 0x2000.
fn known_bytes_memory() -> SegmentedMemory {
    SegmentedMemory::builder()
        .segment(
            0,
            0x2000,
            4,
            vec![PageSpec::initialized(
                PageAccess::ReadWrite,
                vec![0xCA, 0xFE, 0xBA, 0xBE],
            )],
        )
        .build()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn facade_serves_a_slave_end_to_end() {
    // The advertised few-liner:
    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let slave = Slave::new(known_bytes_memory());
    tokio::spawn(server.serve(slave));

    let master = UdpSocket::bind("127.0.0.1:0").unwrap();
    master.connect(addr).unwrap();
    master
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut buf = [0u8; 1500];

    let mut request = |packet: &[u8], ctr: u16| -> Vec<u8> {
        master.send(&frame::encode(ctr, packet)).unwrap();
        let n = master.recv(&mut buf).unwrap();
        let (_, resp) = frame::decode(&buf[..n]).unwrap();
        resp.to_vec()
    };

    assert_eq!(request(&[0xFF, 0x00], 0)[0], 0xFF);
    assert_eq!(
        request(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00], 1),
        [0xFF, 0xCA, 0xFE, 0xBA, 0xBE]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn facade_serves_a_slave_over_tcp_too() {
    let server = TcpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let slave = Slave::new(known_bytes_memory());
    tokio::spawn(server.serve(slave));

    let mut master = TcpStream::connect(addr).unwrap();
    master
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reframer = frame::Reframer::new();
    let mut buf = [0u8; 1500];

    let mut request = |master: &mut TcpStream, packet: &[u8], ctr: u16| -> Vec<u8> {
        master.write_all(&frame::encode(ctr, packet)).unwrap();
        loop {
            if let Some((_, resp)) = reframer.next_message() {
                return resp;
            }
            let n = master.read(&mut buf).unwrap();
            assert_ne!(n, 0, "slave closed the stream");
            reframer.push(&buf[..n]);
        }
    };

    assert_eq!(request(&mut master, &[0xFF, 0x00], 0)[0], 0xFF);
    assert_eq!(
        request(
            &mut master,
            &[0xF4, 0x04, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00],
            1
        ),
        [0xFF, 0xCA, 0xFE, 0xBA, 0xBE]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn facade_serves_segmented_memory_calibration_end_to_end() {
    // Segment 0: RAM working page at 0x1000; segment 1: ROM reference
    // page at 0x2000 — the ISSUE_0003 verify criteria over a real
    // transport.
    let memory = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            4,
            vec![PageSpec::initialized(
                PageAccess::ReadWrite,
                vec![0xCA, 0xFE, 0xBA, 0xBE],
            )],
        )
        .segment(
            1,
            0x2000,
            4,
            vec![PageSpec::initialized(
                PageAccess::ReadOnly,
                vec![0x10, 0x20, 0x30, 0x40],
            )],
        )
        .build()
        .unwrap();

    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    tokio::spawn(server.serve(Slave::new(memory)));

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

    assert_eq!(request(&[0xFF, 0x00])[0], 0xFF);

    // DOWNLOAD to the RAM working page reads back changed via UPLOAD.
    assert_eq!(
        request(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]),
        [0xFF]
    );
    assert_eq!(request(&[0xF0, 0x04, 0x01, 0x02, 0x03, 0x04]), [0xFF]);
    assert_eq!(
        request(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]),
        [0xFF, 0x01, 0x02, 0x03, 0x04]
    );

    // DOWNLOAD targeting the ROM reference page is write-protected
    // and the page keeps its contents.
    assert_eq!(
        request(&[0xF6, 0x00, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00]),
        [0xFF]
    );
    assert_eq!(request(&[0xF0, 0x02, 0xAA, 0xBB]), [0xFE, 0x23]);
    assert_eq!(
        request(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00]),
        [0xFF, 0x10, 0x20, 0x30, 0x40]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn facade_switches_and_copies_calibration_pages_over_udp() {
    // The ISSUE_0004 workflow over a real transport: one segment,
    // RAM working page 0 (blank) and ROM reference page 1.
    let mut memory = SegmentedMemory::builder()
        .segment(
            0,
            0x1000,
            4,
            vec![
                PageSpec::blank(PageAccess::ReadWrite),
                PageSpec::initialized(PageAccess::ReadOnly, vec![0x51, 0x52, 0x53, 0x54]),
            ],
        )
        .build()
        .unwrap();
    // The vECU side pins its accessor explicitly via the re-exported
    // Memory trait and Accessor before the server takes ownership.
    memory.set_page(Accessor::Ecu, 0, 0).unwrap();

    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    tokio::spawn(server.serve(Slave::new(memory)));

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

    // CONNECT advertises the CAL/PAG resource.
    let connect = request(&[0xFF, 0x00]);
    assert_eq!(connect[0], 0xFF);
    assert_eq!(connect[1] & 0x01, 0x01);
    // The layout is discoverable: 1 segment, 2 pages.
    assert_eq!(request(&[0xE9]), [0xFF, 0x01, 0x00]);
    assert_eq!(
        request(&[0xE8, 0x01, 0x00, 0x00, 0x00]),
        [0xFF, 0x02, 0x00, 0x00, 0x00, 0x00]
    );
    // Switch XCP access to the reference page and read it; the ECU
    // selector still reports the working page.
    assert_eq!(request(&[0xEB, 0x02, 0x00, 0x01]), [0xFF]);
    assert_eq!(
        request(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]),
        [0xFF, 0x51, 0x52, 0x53, 0x54]
    );
    assert_eq!(request(&[0xEA, 0x01, 0x00]), [0xFF, 0x00, 0x00, 0x00]);
    assert_eq!(request(&[0xEA, 0x02, 0x00]), [0xFF, 0x00, 0x00, 0x01]);
    // COPY_CAL_PAGE reference -> working, then read the working page:
    // byte-identical to the reference.
    assert_eq!(request(&[0xE4, 0x00, 0x01, 0x00, 0x00]), [0xFF]);
    assert_eq!(request(&[0xEB, 0x02, 0x00, 0x00]), [0xFF]);
    assert_eq!(
        request(&[0xF4, 0x04, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00]),
        [0xFF, 0x51, 0x52, 0x53, 0x54]
    );
}
