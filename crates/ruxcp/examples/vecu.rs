//! Example virtual ECU: a self-contained ruxcp slave that a real,
//! off-the-shelf XCP master (e.g. `pyxcp`) can connect to, measure, and
//! calibrate over UDP — using **only** the A2L this binary generates.
//!
//! It is the slave side of the ISSUE_0010 interop test
//! (`interop/test_pyxcp_interop.py`), but it is a normal, runnable
//! program: point any XCP tool at the generated A2L and go.
//!
//! # What it exposes
//!
//! - Segment 0 (`0x1000`, RAM): the measurement segment. `rpm`
//!   (`u16`) is sampled by DAQ on event `0`. It is a `u16` rather than
//!   an `f32` so a timestamped ODT (1 PID + 4 timestamp + 2 data = 7)
//!   still fits inside the XCP `MAX_DTO` of 8 bytes.
//! - Segment 1 (`0x2000`): a calibration segment with a **RAM working
//!   page** (read/write, the XCP-tunable copy) over a **ROM reference
//!   page** (read-only). `gain` (`f32`) is a characteristic on it.
//!
//! The sim loop runs on a fixed timer. Every tick it writes the fixed
//! `RPM` value through `rpm`'s typed handle, drains any queued
//! calibration writes at that sync point, then triggers event `0` with
//! a monotonic **simulation** time (`tick * PERIOD_US`) so DAQ produces
//! deterministic, reproducible data.
//!
//! # Configuration
//!
//! - Bind address: first CLI arg, else `$RUXCP_ADDR`, else
//!   `127.0.0.1:5555`.
//! - A2L output path: second CLI arg, else `$RUXCP_A2L`, else
//!   `vecu.a2l` in the current directory.
//!
//! On a successful bind it prints one line to stdout,
//! `VECU READY <addr> <a2l-path>`, so a supervising process can wait
//! for readiness deterministically instead of guessing a delay.
//!
//! ```text
//! cargo run --example vecu -- 127.0.0.1:5555 /tmp/vecu.a2l
//! ```

use std::time::Duration;

use ruxcp::{
    A2lConfig, EntryOptions, PageAccess, PageSpec, Registry, SharedSlave, UdpServer, generate_a2l,
};

/// Fixed sim value for the `rpm` measurement — constant so every DAQ
/// DTO carries a value the interop test can predict exactly.
const RPM: u16 = 2000;

/// Initial calibration value baked into the RAM working page at
/// `gain`'s address; the interop test UPLOADs and asserts this before
/// it calibrates.
const GAIN_INIT: f32 = 2.5;

/// A different value in the ROM reference page, so the two pages are
/// visibly distinct (the working page is what the master reads/writes).
const GAIN_ROM: f32 = 1.0;

/// DAQ event period, in microseconds of simulation time.
const PERIOD_US: u32 = 10_000;

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let addr = args
        .next()
        .or_else(|| std::env::var("RUXCP_ADDR").ok())
        .unwrap_or_else(|| "127.0.0.1:5555".to_string());
    let a2l_path = args
        .next()
        .or_else(|| std::env::var("RUXCP_A2L").ok())
        .unwrap_or_else(|| "vecu.a2l".to_string());

    // One source of truth: segments, event, and typed entries. ruxcp
    // assigns the addresses; the A2L is generated from the same
    // declarations, so the master never needs a hand-edited file.
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 16, vec![PageSpec::blank(PageAccess::ReadWrite)])?;
    reg.segment(
        1,
        0x2000,
        8,
        vec![
            // Working page (XCP-tunable RAM copy): gain = GAIN_INIT.
            PageSpec::initialized(PageAccess::ReadWrite, page_bytes(GAIN_INIT)),
            // Reference page (ROM): gain = GAIN_ROM, write-protected.
            PageSpec::initialized(PageAccess::ReadOnly, page_bytes(GAIN_ROM)),
        ],
    )?;
    reg.event(0, "10ms")?;
    let rpm = reg.measurement_with::<u16>(
        "rpm",
        0,
        &[0],
        EntryOptions {
            unit: Some("1/min".into()),
            limits: Some((0.0, 8000.0)),
            ..Default::default()
        },
    )?;
    let _gain = reg.characteristic::<f32>("gain", 1)?;

    // Bind first so the generated A2L advertises the real port even if
    // the caller asked for an ephemeral one (":0").
    let server = UdpServer::bind(&addr).await?;
    let local = server.local_addr()?;

    let a2l = generate_a2l(
        &reg,
        &A2lConfig {
            project: "vecu".into(),
            module: "ecu".into(),
            host: local.ip().to_string(),
            udp_port: Some(local.port()),
            tcp_port: None,
        },
    );
    std::fs::write(&a2l_path, a2l)?;

    let shared = SharedSlave::new(reg.build_slave());
    let sim = shared.clone();
    tokio::spawn(server.serve(shared));

    // Readiness marker: the socket is bound and the A2L is on disk.
    println!("VECU READY {local} {a2l_path}");

    // The sim loop. `rpm` is fixed; the sim clock advances by
    // PERIOD_US per tick so DAQ timestamps are exact and reproducible.
    let mut tick: u32 = 0;
    let mut timer = tokio::time::interval(Duration::from_millis(10));
    loop {
        tokio::select! {
            _ = timer.tick() => {
                tick = tick.wrapping_add(1);
                sim.with_slave(|s| rpm.set(s, RPM)).ok();
                // Sync point: land any queued calibration writes so the
                // ECU-side view and master read-backs stay consistent.
                sim.apply_pending_writes();
                sim.trigger_event(0, tick.wrapping_mul(PERIOD_US)).ok();
            }
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    Ok(())
}

/// An 8-byte page holding `value` (little-endian `f32`) at offset 0,
/// matching segment 1's length and `gain`'s assigned address.
fn page_bytes(value: f32) -> Vec<u8> {
    let mut buf = vec![0u8; 8];
    buf[..4].copy_from_slice(&value.to_le_bytes());
    buf
}
