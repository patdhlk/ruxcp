//! Integration test acting as the XCP master over a real TCP stream:
//! CONNECT, GET_STATUS, SET_MTA, SHORT_UPLOAD with XCPonEth headers,
//! asserting the returned bytes match known stub-memory contents —
//! the ISSUE_0001 round trip passing unchanged over TCP (ISSUE_0002
//! verify criterion). Also pins the single-connection semantics and
//! the session reset when the master's socket closes.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

use ruxcp_core::{Slave, StubMemory};
use ruxcp_transport::{TcpServer, frame};

const BASE: u32 = 0x0001_0000;
const DATA: [u8; 8] = [0xDE, 0xAD, 0xBE, 0xEF, 0x11, 0x22, 0x33, 0x44];

/// Spawns a served slave on an ephemeral local port; returns its address.
async fn spawn_slave() -> SocketAddr {
    let server = TcpServer::bind("127.0.0.1:0").await.expect("bind");
    let addr = server.local_addr().expect("local addr");
    let slave = Slave::new(StubMemory::new(BASE, DATA.to_vec()));
    tokio::spawn(server.serve(slave));
    addr
}

/// A minimal XCP master side for the tests: framed writes to the
/// stream, responses reassembled through the reframer.
struct Master {
    stream: TcpStream,
    reframer: frame::Reframer,
    ctr: u16,
}

impl Master {
    fn new(slave: SocketAddr) -> Self {
        let stream = TcpStream::connect(slave).expect("connect master stream");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set timeout");
        Self {
            stream,
            reframer: frame::Reframer::new(),
            ctr: 0,
        }
    }

    fn send(&mut self, packet: &[u8]) {
        let message = frame::encode(self.ctr, packet);
        self.ctr = self.ctr.wrapping_add(1);
        self.stream.write_all(&message).expect("send");
    }

    /// Receives one response message, returning (ctr, xcp packet).
    fn recv(&mut self) -> (u16, Vec<u8>) {
        loop {
            if let Some(message) = self.reframer.next_message() {
                return message;
            }
            let mut buf = [0u8; 1500];
            let n = self.stream.read(&mut buf).expect("recv");
            assert_ne!(n, 0, "slave closed the stream mid-request");
            self.reframer.push(&buf[..n]);
        }
    }

    fn request(&mut self, packet: &[u8]) -> (u16, Vec<u8>) {
        self.send(packet);
        self.recv()
    }

    /// Expects silence: no bytes from the slave within a shortened
    /// read timeout.
    fn expect_no_response(&mut self) {
        assert_eq!(self.reframer.next_message(), None, "buffered response");
        self.stream
            .set_read_timeout(Some(Duration::from_millis(200)))
            .expect("set timeout");
        let mut buf = [0u8; 64];
        match self.stream.read(&mut buf) {
            Err(_) => {} // timed out: silence, as expected
            Ok(n) => panic!("expected silence, got {n} bytes"),
        }
        self.stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set timeout");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn master_uploads_known_bytes_over_tcp() {
    let addr = spawn_slave().await;
    let mut master = Master::new(addr);

    let (ctr, resp) = master.request(&[0xFF, 0x00]);
    assert_eq!(ctr, 0, "first slave frame counter");
    assert_eq!(resp, [0xFF, 0x01, 0x00, 0x08, 0x08, 0x00, 0x01, 0x01]);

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
async fn coalesced_commands_in_one_segment_each_get_a_response() {
    let addr = spawn_slave().await;
    let mut master = Master::new(addr);

    // CONNECT and GET_STATUS written as one TCP segment: the slave
    // must reframe and answer both.
    let mut burst = frame::encode(0, &[0xFF, 0x00]);
    burst.extend(frame::encode(1, &[0xFD]));
    master.stream.write_all(&burst).expect("send burst");

    let (ctr, resp) = master.recv();
    assert_eq!(ctr, 0);
    assert_eq!(resp[0], 0xFF);
    let (ctr, resp) = master.recv();
    assert_eq!(ctr, 1);
    assert_eq!(resp, [0xFF, 0x00, 0x00, 0x00, 0x00, 0x00]);
}

#[tokio::test(flavor = "multi_thread")]
async fn second_connection_waits_until_disconnect_frees_the_slot() {
    let addr = spawn_slave().await;
    let mut master = Master::new(addr);
    let (_, resp) = master.request(&[0xFF, 0x00]);
    assert_eq!(resp[0], 0xFF);

    // A second "master" can complete the TCP handshake (listener
    // backlog) but stays unaccepted while the first session is live —
    // even its CONNECT goes unanswered.
    let mut intruder = Master::new(addr);
    intruder.send(&[0xFF, 0x00]);
    intruder.expect_no_response();

    // The active master is still served.
    let (_, resp) = master.request(&[0xFD]);
    assert_eq!(resp[0], 0xFF);

    // DISCONNECT frees the slot: the slave answers it, closes the
    // stream, and serves the queued connection next.
    let (_, resp) = master.request(&[0xFE]);
    assert_eq!(resp, [0xFF]);
    let mut buf = [0u8; 64];
    assert_eq!(
        master.stream.read(&mut buf).expect("read after disconnect"),
        0,
        "slave should close the stream after DISCONNECT"
    );
    let (_, resp) = intruder.recv();
    assert_eq!(resp[0], 0xFF, "queued CONNECT answered after slot freed");
}

#[tokio::test(flavor = "multi_thread")]
async fn socket_close_while_connected_resets_the_session() {
    let addr = spawn_slave().await;
    let mut master = Master::new(addr);
    let (_, resp) = master.request(&[0xFF, 0x00]);
    assert_eq!(resp[0], 0xFF);
    drop(master); // abrupt close, no XCP DISCONNECT

    // The next master finds a fresh, disconnected session: GET_STATUS
    // before CONNECT is ignored (a connected slave would answer it),
    // and CONNECT succeeds.
    let mut successor = Master::new(addr);
    successor.send(&[0xFD]);
    successor.expect_no_response();
    let (_, resp) = successor.request(&[0xFF, 0x00]);
    assert_eq!(resp[0], 0xFF);
}
