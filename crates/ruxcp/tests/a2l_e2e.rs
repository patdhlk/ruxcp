//! The ISSUE_0007 verify criterion (REQ_0009): register a small vECU,
//! build the slave, generate the A2L — then drive a measurement and
//! calibration session against the served slave using **only**
//! information extracted from the generated A2L text (addresses,
//! datatypes, event id, transport port), never from the registry
//! objects. Crude string scanning stands in for the external master's
//! A2L parser.

use std::net::UdpSocket;
use std::time::Duration;

use ruxcp::{
    A2lConfig, EntryOptions, PageAccess, PageSpec, Registry, SharedSlave, UdpServer, frame,
    generate_a2l,
};

// ---- test-side "master" A2L extraction: string scanning only ----

fn parse_u32(token: &str) -> u32 {
    let hex = token.strip_prefix("0x").expect("hex token");
    u32::from_str_radix(hex, 16).unwrap()
}

/// The whitespace-split tokens of the first line containing `needle`.
fn line_tokens<'a>(a2l: &'a str, needle: &str) -> Vec<&'a str> {
    a2l.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no line contains {needle:?}"))
        .split_whitespace()
        .collect()
}

/// The lines of the `/begin KEYWORD name ...` block up to its `/end`.
fn block<'a>(a2l: &'a str, begin: &str) -> Vec<&'a str> {
    let mut lines = a2l.lines().skip_while(|l| !l.contains(begin));
    assert!(lines.next().is_some(), "no block starts with {begin:?}");
    let keyword = begin.split_whitespace().next().unwrap();
    lines
        .take_while(move |l| !l.trim_start().starts_with(&format!("/end {keyword}")))
        .collect()
}

/// Datatype keyword -> size in bytes, as a master would map it.
fn datatype_size(keyword: &str) -> u8 {
    match keyword {
        "UBYTE" | "SBYTE" => 1,
        "UWORD" | "SWORD" => 2,
        "ULONG" | "SLONG" | "FLOAT32_IEEE" => 4,
        "FLOAT64_IEEE" => 8,
        other => panic!("unknown datatype {other}"),
    }
}

/// What the master needs to measure one measurement and calibrate one
/// characteristic — everything scraped from the A2L text.
struct MasterView {
    host: String,
    port: u16,
    meas_addr: u32,
    meas_size: u8,
    meas_datatype: String,
    event: u16,
    char_addr: u32,
    char_size: u8,
}

fn extract(a2l: &str) -> MasterView {
    // /begin XCP_ON_UDP_IP 0x0100 <port> ADDRESS "<ip>"
    let udp = line_tokens(a2l, "/begin XCP_ON_UDP_IP");
    let port: u16 = udp[3].parse().unwrap();
    let host = udp[5].trim_matches('"').to_string();

    // /begin MEASUREMENT speed "speed" <datatype> <conversion> 0 0 <lo> <hi>
    let meas = line_tokens(a2l, "/begin MEASUREMENT speed");
    let meas_datatype = meas[4].to_string();
    let meas_block = block(a2l, "/begin MEASUREMENT speed");
    let ecu_address = meas_block
        .iter()
        .find(|l| l.trim_start().starts_with("ECU_ADDRESS"))
        .expect("measurement has an ECU_ADDRESS");
    let meas_addr = parse_u32(ecu_address.split_whitespace().nth(1).unwrap());
    let event_line = meas_block
        .iter()
        .find(|l| l.trim_start().starts_with("EVENT"))
        .expect("measurement is linked to an event");
    let event = parse_u32(event_line.split_whitespace().nth(1).unwrap()) as u16;

    // /begin CHARACTERISTIC gain "gain" VALUE <addr> <record layout> ...
    let ch = line_tokens(a2l, "/begin CHARACTERISTIC gain");
    assert_eq!(ch[4], "VALUE");
    let char_addr = parse_u32(ch[5]);
    // The record layout's FNC_VALUES names the stored datatype.
    let layout = block(a2l, &format!("/begin RECORD_LAYOUT {}", ch[6]));
    let fnc: Vec<&str> = layout[0].split_whitespace().collect();
    assert_eq!(fnc[0], "FNC_VALUES");
    let char_size = datatype_size(fnc[2]);

    MasterView {
        host,
        port,
        meas_addr,
        meas_size: datatype_size(&meas_datatype),
        meas_datatype,
        event,
        char_addr,
        char_size,
    }
}

// ---- the session ----

const SPEED_VALUE: f32 = 123.25;
const GAIN_VALUE: f32 = 2.5;

struct Master {
    socket: UdpSocket,
    ctr: u16,
}

impl Master {
    /// Sends one framed command and returns the response packet,
    /// skipping any interleaved DTOs (their PID is an ODT number,
    /// never RES/ERR).
    fn command(&mut self, packet: &[u8]) -> Vec<u8> {
        self.socket.send(&frame::encode(self.ctr, packet)).unwrap();
        self.ctr += 1;
        loop {
            let resp = self.recv();
            if resp[0] == 0xFF || resp[0] == 0xFE {
                return resp;
            }
        }
    }

    fn ok(&mut self, packet: &[u8]) -> Vec<u8> {
        let resp = self.command(packet);
        assert_eq!(resp[0], 0xFF, "command failed: {resp:02x?}");
        resp
    }

    fn recv(&mut self) -> Vec<u8> {
        let mut buf = [0u8; 1500];
        let n = self.socket.recv(&mut buf).unwrap();
        let (_, packet) = frame::decode(&buf[..n]).unwrap();
        packet.to_vec()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a2l_driven_master_measures_and_calibrates_the_served_slave() {
    // The vECU: measurements on a RAM segment, characteristics on a
    // RAM working page backed by a ROM reference page.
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
    let speed = reg
        .measurement_with::<f32>(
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
    let rpm = reg.measurement::<u16>("rpm", 0, &[0]).unwrap();
    let gain = reg.characteristic::<f32>("gain", 1).unwrap();
    let bias = reg.characteristic::<i16>("bias", 1).unwrap();
    let _ = (rpm, bias); // registered but not driven below

    let shared = SharedSlave::new(reg.build_slave());
    let sim = shared.clone();

    let server = UdpServer::bind("127.0.0.1:0").await.unwrap();
    let port = server.local_addr().unwrap().port();
    tokio::spawn(server.serve(shared.clone()));

    // Generate the A2L for the *actual* served endpoint; from here on
    // the master side uses only what it scrapes out of `a2l`.
    let a2l = generate_a2l(
        &reg,
        &A2lConfig {
            project: "vecu".into(),
            module: "ecu".into(),
            host: "127.0.0.1".into(),
            udp_port: Some(port),
            tcp_port: None,
        },
    );
    let view = extract(&a2l);
    assert_eq!(view.meas_datatype, "FLOAT32_IEEE");

    let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
    socket
        .connect((view.host.as_str(), view.port))
        .expect("A2L transport block points at the served slave");
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut master = Master { socket, ctr: 0 };

    // CONNECT against the A2L-declared endpoint.
    let resp = master.ok(&[0xFF, 0x00]);
    assert_eq!(resp[3], 8, "MAX_CTO");

    // Dynamic DAQ on the A2L-declared event, measuring the
    // A2L-declared address with the A2L-declared element size.
    let [a0, a1, a2, a3] = view.meas_addr.to_le_bytes();
    let [e0, e1] = view.event.to_le_bytes();
    master.ok(&[0xD6]);
    master.ok(&[0xD5, 0x00, 0x01, 0x00]);
    master.ok(&[0xD4, 0x00, 0x00, 0x00, 0x01]);
    master.ok(&[0xD3, 0x00, 0x00, 0x00, 0x00, 0x01]);
    master.ok(&[0xE2, 0x00, 0x00, 0x00, 0x00, 0x00]);
    master.ok(&[0xE1, 0xFF, view.meas_size, 0x00, a0, a1, a2, a3]);
    master.ok(&[0xE0, 0x00, 0x00, 0x00, e0, e1, 0x01, 0x00]);
    master.ok(&[0xDE, 0x01, 0x00, 0x00]);

    // The sim loop writes the measurement through its typed handle
    // and triggers the event.
    sim.with_slave(|s| speed.set(s, SPEED_VALUE).unwrap());
    sim.trigger_event(0, 10_000).unwrap();

    // The DTO carries the sim-written value at the A2L-declared
    // address, decoded per the A2L-declared datatype.
    let dto = master.recv();
    assert_eq!(dto[0], 0x00, "absolute ODT number");
    assert_eq!(dto.len(), 1 + usize::from(view.meas_size));
    assert_eq!(
        f32::from_le_bytes(dto[1..5].try_into().unwrap()),
        SPEED_VALUE
    );

    // Stop measurement, then calibrate the characteristic at its
    // A2L-declared address.
    master.ok(&[0xDE, 0x00, 0x00, 0x00]);
    let [c0, c1, c2, c3] = view.char_addr.to_le_bytes();
    master.ok(&[0xF6, 0x00, 0x00, 0x00, c0, c1, c2, c3]);
    assert_eq!(view.char_size, 4);
    let mut download = vec![0xF0, view.char_size];
    download.extend_from_slice(&GAIN_VALUE.to_le_bytes());
    master.ok(&download);

    // Acknowledged but queued: the vECU still sees the old value
    // until its sync point.
    assert_eq!(sim.with_slave(|s| gain.get(s).unwrap()), 0.0);
    sim.apply_pending_writes();
    assert_eq!(sim.with_slave(|s| gain.get(s).unwrap()), GAIN_VALUE);

    // And the master can read its calibration back at the same
    // A2L address (SHORT_UPLOAD).
    let resp = master.ok(&[0xF4, view.char_size, 0x00, 0x00, c0, c1, c2, c3]);
    assert_eq!(
        f32::from_le_bytes(resp[1..5].try_into().unwrap()),
        GAIN_VALUE
    );
}
