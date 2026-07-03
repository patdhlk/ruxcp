//! ISSUE_0008 slice 6 (REQ_0010, end-to-end closure): a vECU built
//! **purely** from a foreign A2L file — no registry, the slave's
//! memory layout, event channels, and entry addresses all come from
//! `A2l::parse` — serves XCP calibration traffic at the file's
//! addresses: DOWNLOAD at a parsed characteristic address lands where
//! the vECU (bound via `Handle::at` to the same parsed address) reads
//! it, and UPLOAD returns it.

use std::net::UdpSocket;
use std::time::Duration;

use ruxcp::{
    A2lConfig, EntryOptions, Handle, PageAccess, PageSpec, Registry, SharedSlave, UdpServer, frame,
    generate_a2l, slave_from_a2l,
};

/// The golden A2L text of a2l_generate.rs, produced by a registry
/// that is thrown away afterwards — the file is all that remains.
fn foreign_a2l() -> String {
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
            ..Default::default()
        },
    )
    .unwrap();
    reg.measurement::<u16>("rpm", 0, &[0]).unwrap();
    reg.characteristic::<f32>("gain", 1).unwrap();
    generate_a2l(
        &reg,
        &A2lConfig {
            project: "vecu".into(),
            module: "ecu".into(),
            host: "127.0.0.1".into(),
            udp_port: Some(5555),
            tcp_port: None,
        },
    )
}

struct Master {
    socket: UdpSocket,
    ctr: u16,
}

impl Master {
    fn ok(&mut self, packet: &[u8]) -> Vec<u8> {
        self.socket.send(&frame::encode(self.ctr, packet)).unwrap();
        self.ctr += 1;
        let mut buf = [0u8; 1500];
        let n = self.socket.recv(&mut buf).unwrap();
        let (_, packet) = frame::decode(&buf[..n]).unwrap();
        assert_eq!(packet[0], 0xFF, "command failed: {packet:02x?}");
        packet.to_vec()
    }
}

const GAIN_VALUE: f32 = 4.25;

#[tokio::test(flavor = "multi_thread")]
async fn slave_built_from_a_foreign_a2l_serves_calibration_at_its_addresses() {
    let text = foreign_a2l();

    // Everything below uses only the parsed description.
    let a2l = ruxcp::a2l::A2l::parse(&text).unwrap();
    let gain = a2l
        .characteristics
        .iter()
        .find(|c| c.name == "gain")
        .expect("the file describes the characteristic");
    assert_eq!(gain.datatype.size(), 4);
    let vecu_gain: Handle<f32> = Handle::at(gain.address);

    let shared = SharedSlave::new(slave_from_a2l(&a2l).unwrap());
    let sim = shared.clone();
    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    tokio::spawn(server.serve(shared));

    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.connect(("127.0.0.1", port)).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut master = Master { socket, ctr: 0 };

    // CONNECT, then DOWNLOAD the parsed characteristic address.
    master.ok(&[0xFF, 0x00]);
    let [a0, a1, a2, a3] = gain.address.to_le_bytes();
    master.ok(&[0xF6, 0x00, 0x00, 0x00, a0, a1, a2, a3]);
    let mut download = vec![0xF0, 4];
    download.extend_from_slice(&GAIN_VALUE.to_le_bytes());
    master.ok(&download);

    // The write is queued until the vECU's sync point; afterwards
    // the vECU sees it at the very same parsed address.
    sim.apply_pending_writes();
    assert_eq!(sim.with_slave(|s| vecu_gain.get(s).unwrap()), GAIN_VALUE);

    // And SHORT_UPLOAD at the parsed address returns the value.
    let resp = master.ok(&[0xF4, 4, 0x00, 0x00, a0, a1, a2, a3]);
    assert_eq!(
        f32::from_le_bytes(resp[1..5].try_into().unwrap()),
        GAIN_VALUE
    );
}
