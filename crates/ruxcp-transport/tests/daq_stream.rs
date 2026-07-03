//! DTO draining through the transports: a trigger on the shared
//! slave handle lands as framed DTO messages on the master's socket,
//! interleaved with responses on the same free-running CTR.

use std::io::{Read, Write};
use std::net::{TcpStream, UdpSocket};
use std::time::Duration;

use ruxcp_core::{EventChannel, Slave, StubMemory};
use ruxcp_transport::{SharedSlave, TcpServer, UdpServer, frame};

/// A slave over known bytes 0x10.. with one event, ready to share.
fn shared_slave() -> SharedSlave<StubMemory> {
    SharedSlave::new(Slave::with_events(
        StubMemory::new(0x1000, (0x10..0x20).collect()),
        vec![EventChannel::new(0, "step")],
    ))
}

/// The command sequence configuring one timestamped 2-byte list on
/// event 0 and starting it.
fn daq_setup_commands() -> Vec<Vec<u8>> {
    vec![
        vec![0xFF, 0x00],                                     // CONNECT
        vec![0xD6],                                           // FREE_DAQ
        vec![0xD5, 0x00, 0x01, 0x00],                         // ALLOC_DAQ 1
        vec![0xD4, 0x00, 0x00, 0x00, 0x01],                   // ALLOC_ODT
        vec![0xD3, 0x00, 0x00, 0x00, 0x00, 0x01],             // ALLOC_ODT_ENTRY
        vec![0xE2, 0x00, 0x00, 0x00, 0x00, 0x00],             // SET_DAQ_PTR
        vec![0xE1, 0xFF, 0x02, 0x00, 0x00, 0x10, 0x00, 0x00], // WRITE_DAQ 2 @0x1000
        vec![0xE0, 0x10, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00], // SET_DAQ_LIST_MODE ts
        vec![0xDE, 0x01, 0x00, 0x00],                         // START_STOP_DAQ_LIST start
    ]
}

/// The DTO the configured list produces for sim time 0x11223344:
/// PID 0, timestamp LE, bytes 0x10 0x11.
const EXPECTED_DTO: [u8; 7] = [0x00, 0x44, 0x33, 0x22, 0x11, 0x10, 0x11];

#[tokio::test(flavor = "multi_thread")]
async fn udp_transport_ships_triggered_dtos_to_the_locked_master() {
    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let shared = shared_slave();
    let trigger = shared.clone();
    tokio::spawn(server.serve(shared));

    let master = UdpSocket::bind("127.0.0.1:0").unwrap();
    master.connect(addr).unwrap();
    master
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut buf = [0u8; 1500];
    let mut last_ctr = None;
    for (i, packet) in daq_setup_commands().iter().enumerate() {
        master.send(&frame::encode(i as u16, packet)).unwrap();
        let n = master.recv(&mut buf).unwrap();
        let (ctr, resp) = frame::decode(&buf[..n]).unwrap();
        assert_eq!(resp[0], 0xFF, "command {i} failed: {resp:02x?}");
        last_ctr = Some(ctr);
    }

    // The vECU thread triggers the event; the DTO arrives framed,
    // with the CTR continuing the response stream.
    trigger.trigger_event(0, 0x1122_3344).unwrap();
    let n = master.recv(&mut buf).unwrap();
    let (ctr, dto) = frame::decode(&buf[..n]).unwrap();
    assert_eq!(dto, EXPECTED_DTO);
    assert_eq!(ctr, last_ctr.unwrap().wrapping_add(1));

    // A second trigger keeps streaming.
    trigger.trigger_event(0, 0x1122_3355).unwrap();
    let n = master.recv(&mut buf).unwrap();
    let (_, dto) = frame::decode(&buf[..n]).unwrap();
    assert_eq!(dto[1..5], [0x55, 0x33, 0x22, 0x11]);
}

#[tokio::test(flavor = "multi_thread")]
async fn tcp_transport_ships_triggered_dtos_down_the_stream() {
    let server = TcpServer::bind("127.0.0.1:0").await.unwrap();
    let addr = server.local_addr().unwrap();
    let shared = shared_slave();
    let trigger = shared.clone();
    tokio::spawn(server.serve(shared));

    let mut master = TcpStream::connect(addr).unwrap();
    master
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut reframer = frame::Reframer::new();
    let mut buf = [0u8; 1500];
    let mut next_message = |master: &mut TcpStream, reframer: &mut frame::Reframer| loop {
        if let Some(message) = reframer.next_message() {
            return message;
        }
        let n = master.read(&mut buf).unwrap();
        assert_ne!(n, 0, "slave closed the stream");
        reframer.push(&buf[..n]);
    };

    let mut last_ctr = None;
    for (i, packet) in daq_setup_commands().iter().enumerate() {
        master.write_all(&frame::encode(i as u16, packet)).unwrap();
        let (ctr, resp) = next_message(&mut master, &mut reframer);
        assert_eq!(resp[0], 0xFF, "command {i} failed: {resp:02x?}");
        last_ctr = Some(ctr);
    }

    trigger.trigger_event(0, 0x1122_3344).unwrap();
    let (ctr, dto) = next_message(&mut master, &mut reframer);
    assert_eq!(dto, EXPECTED_DTO);
    assert_eq!(ctr, last_ctr.unwrap().wrapping_add(1));
}
