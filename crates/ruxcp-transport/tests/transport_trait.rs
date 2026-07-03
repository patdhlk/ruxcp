//! The [`Transport`] trait absorbs the datagram-vs-stream asymmetry:
//! transport-agnostic code spawns either server through one generic
//! bound, and only the master-side I/O differs.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::time::Duration;

use ruxcp_core::{Slave, StubMemory};
use ruxcp_transport::{TcpServer, Transport, UdpServer, frame};

const CONNECT_RES: [u8; 8] = [0xFF, 0x00, 0x00, 0x08, 0x08, 0x00, 0x01, 0x01];

/// Generic over the transport: this is the code shape the trait
/// exists for — it cannot tell UDP from TCP.
fn spawn_slave<T: Transport + Send + 'static>(server: T) {
    let slave = Slave::new(StubMemory::new(0x1000, vec![0xAB; 4]));
    tokio::spawn(server.serve(slave));
}

#[tokio::test(flavor = "multi_thread")]
async fn udp_server_serves_through_the_trait() {
    let server = UdpServer::bind("127.0.0.1:0").await.expect("bind");
    let addr = server.local_addr().expect("local addr");
    spawn_slave(server);

    let master = std::net::UdpSocket::bind("127.0.0.1:0").expect("bind master");
    master.connect(addr).expect("connect");
    master
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    master.send(&frame::encode(0, &[0xFF, 0x00])).expect("send");
    let mut buf = [0u8; 64];
    let n = master.recv(&mut buf).expect("recv");
    let (_, packet) = frame::decode(&buf[..n]).expect("frame");
    assert_eq!(packet, CONNECT_RES);
}

#[tokio::test(flavor = "multi_thread")]
async fn tcp_server_serves_through_the_trait() {
    let server = TcpServer::bind("127.0.0.1:0").await.expect("bind");
    let addr: SocketAddr = server.local_addr().expect("local addr");
    spawn_slave(server);

    let mut master = std::net::TcpStream::connect(addr).expect("connect master");
    master
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("timeout");
    master
        .write_all(&frame::encode(0, &[0xFF, 0x00]))
        .expect("send");
    let mut reframer = frame::Reframer::new();
    let mut buf = [0u8; 64];
    let packet = loop {
        if let Some((_, packet)) = reframer.next_message() {
            break packet;
        }
        let n = master.read(&mut buf).expect("recv");
        assert_ne!(n, 0, "slave closed the stream");
        reframer.push(&buf[..n]);
    };
    assert_eq!(packet, CONNECT_RES);
}
