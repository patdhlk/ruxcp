# ruxcp

A Rust implementation of the ASAM XCP protocol (ASAM MCD-1 XCP, the
measurement and calibration protocol popularized by Vector tooling) with
**virtualized memory** — the XCP slave's address space is virtual rather
than tied to physical ECU memory, so it can serve measurement and
calibration traffic for simulated / virtual ECUs.

## Why

A virtual ECU (SIL target, simulated controller) has no physical address
space for an XCP slave to expose. ruxcp owns the address space instead:
memory is organized as first-class ASAM segments and pages, the vECU binds
typed variables to addresses ruxcp assigns, and the matching A2L is
generated from the same declarations — register, serve, open in your
calibration tool.

Because the simulation drives sampling and write application, measurement
is **deterministic by construction**: DAQ sampling runs synchronously on
the sim thread when the vECU triggers an event channel, timestamps are the
vECU-supplied simulation time (exact, reproducible, correct at any sim
speed), and calibration writes queue and land atomically at sim-controlled
sync points — no sim step ever observes a torn write.

## What works today

- **Transport**: XCPonEth over **UDP and TCP** (single master, XCPonEth
  LEN/CTR framing), behind a transport trait; the protocol core is
  sans-io — a pure state machine with no sockets and no clocks.
- **Memory**: ASAM segment/page model with per-page write permissions
  (ROM/reference pages reject `DOWNLOAD`), independent ECU-access and
  XCP-access page selectors (`SET_CAL_PAGE` / `GET_CAL_PAGE` /
  `COPY_CAL_PAGE`, PAG processor info).
- **Calibration**: `DOWNLOAD`, `MODIFY_BITS` with command-time validation,
  sync-point application, and read-your-writes for the master (immediate
  `UPLOAD` read-back verification works).
- **Measurement**: dynamic DAQ list allocation (`FREE_DAQ` /
  `ALLOC_DAQ` / `ALLOC_ODT` / `ALLOC_ODT_ENTRY`), event-pumped sampling,
  prescalers, 1 µs sim-time timestamps, `GET_DAQ_CLOCK`.
- **A2L, both directions, zero dependencies**: generate a complete A2L
  (measurements, characteristics, `MEMORY_SEGMENT`s, DAQ events, XCP
  `IF_DATA` for UDP/TCP) from the registry — and parse an existing A2L to
  lay out virtual memory that mimics a real ECU's calibration data layout.

Not yet implemented (designed for, tracked in the spec): STIM (bypassing),
PGM (flash programming), seed & key, `BUILD_CHECKSUM`, block-transfer
modes, derive-macro registration sugar.

## Quickstart: measure and calibrate a virtual ECU

```rust,no_run
use ruxcp::{A2lConfig, PageAccess, PageSpec, Registry, SharedSlave, UdpServer, generate_a2l};

async fn serve() -> Result<(), Box<dyn std::error::Error>> {
    // One source of truth: segments, events, and typed entries.
    // ruxcp assigns the addresses.
    let mut reg = Registry::new();
    reg.segment(0, 0x1000, 64, vec![PageSpec::blank(PageAccess::ReadWrite)])?;
    reg.event(0, "10ms")?;
    let speed = reg.measurement::<f32>("speed", 0, &[0])?;
    let gain = reg.characteristic::<f32>("gain", 0)?;

    // Build and serve (swap in TcpServer for XCP over TCP).
    let shared = SharedSlave::new(reg.build_slave());
    let sim = shared.clone();
    let server = UdpServer::bind("0.0.0.0:5555").await?;
    tokio::spawn(server.serve(shared));

    // The A2L comes from the same declarations — no manual editing.
    let a2l = generate_a2l(
        &reg,
        &A2lConfig {
            project: "vecu".into(),
            module: "ecu".into(),
            host: "192.0.2.1".into(),
            udp_port: Some(5555),
            tcp_port: None,
        },
    );
    std::fs::write("vecu.a2l", a2l)?;

    // Sim loop, once per 10 ms step at sim time `t_us`:
    sim.with_slave(|s| {
        let g: f32 = gain.get(s)?; // calibrated value, ECU view
        speed.set(s, 3.6 * g) // update the measurement
    })?;
    sim.trigger_event(0, 10_000)?; // sync point + DAQ sampling
    Ok(())
}
```

## Mimic a real ECU from its A2L

The other direction: parse an existing A2L (hand-rolled zero-dependency
parser that skips vendor `IF_DATA` and unknown blocks) and build a slave
whose segments, pages, and addresses match the file's memory description:

```rust,no_run
use ruxcp::{Handle, a2l::A2l, slave_from_a2l};

fn mimic(text: &str) -> Result<(), Box<dyn std::error::Error>> {
    let parsed = A2l::parse(text)?;
    let slave = slave_from_a2l(&parsed)?; // the file's segments, pages, events
    // Bind typed handles at the file's addresses:
    let gain = &parsed.characteristics[0];
    let handle = Handle::<f32>::at(gain.address);
    let _ = (slave, handle);
    Ok(())
}
```

## Workspace

| Crate | What | Dependencies |
|-------|------|--------------|
| `ruxcp-core` | Sans-io protocol state machine, segment/page memory, registry, DAQ engine, write queue | none |
| `ruxcp-a2l` | A2L description model, emitter, parser | none |
| `ruxcp-transport` | XCPonEth UDP/TCP servers, `SharedSlave` | tokio |
| `ruxcp` | Facade: the turnkey paths | all of the above |

The zero-dependency crates are enforced by their manifests — the
standards-critical surfaces (protocol core, A2L handling) are auditable
without trusting third-party parsers.

```
cargo test --workspace     # the whole suite
cargo clippy --workspace --all-targets -- -D warnings
```

## Interop with a real XCP master

The slave is validated against **pyxcp**, an off-the-shelf third-party
XCP master, not just the in-repo test masters. `cargo run --example
vecu` starts a self-contained virtual ECU (a measurement, a
characteristic on a RAM-over-ROM calibration segment, one DAQ event)
and writes its A2L; `make interop` builds it and runs
`interop/test_pyxcp_interop.py`, in which pyxcp connects over UDP using
only the generated A2L, uploads and calibrates the characteristic, and
runs a DAQ measurement — proving the A2L is sufficient for a standard
tool with no manual editing. It is a dedicated target, kept out of
`cargo test` (it spawns a subprocess, binds a socket, and needs the
`pyxcp` Python dev dependency).

## Specification

The living spec (requirements, architecture decisions, glossary, issues)
is a sphinx-needs project under `spec/` — every feature traces from
requirement to issue to code:

- `make html` — build the HTML spec
- `make serve` — live preview on port 8000
- `make strict` — the strict gate (`pds check`); every spec change must pass
- `make needs` — fresh `spec/_build/needs/needs.json` for querying

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT license ([LICENSE-MIT](LICENSE-MIT))

at your option. Unless you explicitly state otherwise, any contribution
intentionally submitted for inclusion in the work by you, as defined in
the Apache-2.0 license, shall be dual licensed as above, without any
additional terms or conditions.
