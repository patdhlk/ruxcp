//! The turnkey path through the `ruxcp` facade alone: build a slave
//! over a stub memory region and serve it on a UDP or TCP address in
//! a few lines, then upload known bytes as a master would.

use std::io::{Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::time::Duration;

use ruxcp::{Slave, StubMemory, TcpServer, UdpServer, frame};

#[tokio::test(flavor = "multi_thread")]
async fn facade_serves_a_stub_slave_end_to_end() {
    // The advertised few-liner:
    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let slave = Slave::new(StubMemory::new(0x2000, vec![0xCA, 0xFE, 0xBA, 0xBE]));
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
async fn facade_serves_a_stub_slave_over_tcp_too() {
    let server = TcpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let slave = Slave::new(StubMemory::new(0x2000, vec![0xCA, 0xFE, 0xBA, 0xBE]));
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
