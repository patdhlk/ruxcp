//! Integration test acting as the XCP master over a real UDP socket:
//! CONNECT, GET_STATUS, SET_MTA, SHORT_UPLOAD with XCPonEth headers,
//! asserting the returned bytes match known stub-memory contents.
//! This is the ISSUE_0001 verify criterion.

use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use ruxcp_core::{Slave, StubMemory};
use ruxcp_transport::{UdpServer, frame};

const BASE: u32 = 0x0001_0000;
const DATA: [u8; 8] = [0xDE, 0xAD, 0xBE, 0xEF, 0x11, 0x22, 0x33, 0x44];

/// Spawns a served slave on an ephemeral local port; returns its address.
async fn spawn_slave() -> SocketAddr {
    let server = UdpServer::bind("127.0.0.1:0").await.expect("bind");
    let addr = server.local_addr().expect("local addr");
    let slave = Slave::new(StubMemory::new(BASE, DATA.to_vec()));
    tokio::spawn(server.serve(slave));
    addr
}

/// A minimal XCP master side for the tests.
struct Master {
    socket: UdpSocket,
    ctr: u16,
}

impl Master {
    fn new(slave: SocketAddr) -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("bind master");
        socket.connect(slave).expect("connect master socket");
        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set timeout");
        Self { socket, ctr: 0 }
    }

    fn send(&mut self, packet: &[u8]) {
        let datagram = frame::encode(self.ctr, packet);
        self.ctr = self.ctr.wrapping_add(1);
        self.socket.send(&datagram).expect("send");
    }

    /// Receives one response datagram, returning (ctr, xcp packet).
    fn recv(&self) -> (u16, Vec<u8>) {
        let mut buf = [0u8; 1500];
        let n = self.socket.recv(&mut buf).expect("recv");
        let (ctr, packet) = frame::decode(&buf[..n]).expect("well-formed frame");
        (ctr, packet.to_vec())
    }

    fn request(&mut self, packet: &[u8]) -> (u16, Vec<u8>) {
        self.send(packet);
        self.recv()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn master_uploads_known_bytes_over_udp() {
    let addr = spawn_slave().await;
    let mut master = Master::new(addr);

    let (ctr, resp) = master.request(&[0xFF, 0x00]);
    assert_eq!(ctr, 0, "first slave frame counter");
    assert_eq!(resp, [0xFF, 0x05, 0x00, 0x08, 0x08, 0x00, 0x01, 0x01]);

    let (ctr, resp) = master.request(&[0xFD]);
    assert_eq!(ctr, 1, "slave counter free-runs");
    assert_eq!(resp, [0xFF, 0x00, 0x00, 0x00, 0x00, 0x00]);

    let a = BASE.to_le_bytes();
    let (_, resp) = master.request(&[0xF6, 0x00, 0x00, 0x00, a[0], a[1], a[2], a[3]]);
    assert_eq!(resp, [0xFF]);

    let (_, resp) = master.request(&[0xF5, 0x04]);
    assert_eq!(resp, [0xFF, 0xDE, 0xAD, 0xBE, 0xEF]);

    let a = (BASE + 4).to_le_bytes();
    let (ctr, resp) = master.request(&[0xF4, 0x03, 0x00, 0x00, a[0], a[1], a[2], a[3]]);
    assert_eq!(ctr, 4);
    assert_eq!(resp, [0xFF, 0x11, 0x22, 0x33]);
}

#[tokio::test(flavor = "multi_thread")]
async fn slave_locks_onto_the_connect_peer_until_disconnect() {
    let addr = spawn_slave().await;
    let mut master = Master::new(addr);
    let (_, resp) = master.request(&[0xFF, 0x00]);
    assert_eq!(resp[0], 0xFF);

    // A second "master" is ignored while the first session is live —
    // even if it sends CONNECT.
    let mut intruder = Master::new(addr);
    intruder
        .socket
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    intruder.send(&[0xFF, 0x00]);
    let mut buf = [0u8; 64];
    assert!(
        intruder.socket.recv(&mut buf).is_err(),
        "intruder got a response"
    );

    // The locked-on master still gets served.
    let (_, resp) = master.request(&[0xFD]);
    assert_eq!(resp[0], 0xFF);

    // After DISCONNECT the lock is released and a new peer may connect.
    let (_, resp) = master.request(&[0xFE]);
    assert_eq!(resp, [0xFF]);
    let (_, resp) = intruder.request(&[0xFF, 0x00]);
    assert_eq!(resp[0], 0xFF);
}

#[tokio::test(flavor = "multi_thread")]
async fn non_connect_datagrams_are_ignored_while_unlocked() {
    let addr = spawn_slave().await;
    let mut master = Master::new(addr);
    master
        .socket
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    master.send(&[0xFD]);
    let mut buf = [0u8; 64];
    assert!(master.socket.recv(&mut buf).is_err());
    // The slave is still healthy afterwards.
    let (_, resp) = master.request(&[0xFF, 0x00]);
    assert_eq!(resp[0], 0xFF);
}
