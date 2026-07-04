#!/usr/bin/env python3
"""ISSUE_0010 interop validation: drive the ruxcp slave with a real,
off-the-shelf XCP master (``pyxcp``) over UDP, using ONLY connection
info and addresses extracted from the A2L the slave generates.

This supersedes the in-repo hand-rolled masters of ``a2l_e2e.rs`` /
``daq_e2e.rs``: here the master is pyxcp, a third-party XCP
implementation, talking real XCP frames over a real socket. It proves
REQ_0009's "sufficient for a standard master to connect and measure
without manual A2L editing" against an actual standard master.

Flow:

1. Launch the ``vecu`` example (``cargo run --example vecu``) as a
   subprocess bound to an ephemeral UDP port; it writes its A2L and
   prints ``VECU READY <addr> <a2l-path>`` once the socket is bound.
2. Extract host/port and the ``gain``/``rpm`` addresses + event id from
   the generated A2L by string scanning (a stand-in for a master's A2L
   database — the point is the *master* is real; extraction is
   secondary).
3. With pyxcp: CONNECT, UPLOAD the known ``gain`` value, DOWNLOAD a new
   ``gain`` and read it back (calibration round trip), then configure
   and run a short DAQ measurement on the A2L-declared event and assert
   the DTOs carry the expected value and sim-time timestamp shape.
4. Tear the subprocess down cleanly.

Run: ``uv run python interop/test_pyxcp_interop.py`` (or ``make
interop``). Exits 0 on success, non-zero on any failure.
"""

from __future__ import annotations

import os
import pathlib
import re
import struct
import subprocess
import sys
import tempfile
import time

# The sim contract shared with crates/ruxcp/examples/vecu.rs. These are
# the fixed sim values the example bakes in; the test predicts them.
GAIN_INIT = 2.5  # working-page value at `gain` when the vECU starts
GAIN_NEW = 4.0  # value the master calibrates in via DOWNLOAD
RPM = 2000  # fixed `rpm` measurement value sampled by DAQ
PERIOD_US = 10_000  # DAQ event period in sim microseconds

READY_TIMEOUT_S = 20.0


def repo_root() -> pathlib.Path:
    here = pathlib.Path(__file__).resolve()
    for parent in here.parents:
        if (parent / "Cargo.toml").exists():
            return parent
    raise RuntimeError("could not locate repo root (no Cargo.toml above test)")


def vecu_binary() -> str:
    """The example binary path: $RUXCP_VECU_BIN, else the built example."""
    env = os.environ.get("RUXCP_VECU_BIN")
    if env:
        return env
    built = repo_root() / "target" / "debug" / "examples" / "vecu"
    if not built.exists():
        raise SystemExit(
            f"vecu example not built at {built}\n"
            "build it first:  cargo build --example vecu  (or run `make interop`)"
        )
    return str(built)


def wait_for_ready(proc: subprocess.Popen[str]) -> str:
    """Block until the vECU prints its readiness line; return the bound
    address it reports. Raises on timeout or early exit."""
    deadline = time.monotonic() + READY_TIMEOUT_S
    assert proc.stdout is not None
    while time.monotonic() < deadline:
        line = proc.stdout.readline()
        if line == "":  # EOF: the child exited
            raise SystemExit(f"vecu exited before readiness (code {proc.poll()})")
        line = line.strip()
        print(f"[vecu] {line}")
        if line.startswith("VECU READY "):
            return line.split()[2]  # VECU READY <addr> <a2l-path>
    raise SystemExit("timed out waiting for vecu readiness")


# ---- A2L extraction: string scanning stands in for a master's A2L DB ----


def extract_a2l(text: str) -> dict[str, object]:
    host, port_s = re.search(
        r'/begin XCP_ON_UDP_IP\s+\S+\s+(?P<port>\d+)\s+ADDRESS\s+"(?P<host>[^"]+)"',
        text,
    ).group("host", "port")
    gain_addr = int(
        re.search(
            r'/begin CHARACTERISTIC\s+gain\s+"[^"]*"\s+VALUE\s+(0x[0-9A-Fa-f]+)', text
        ).group(1),
        16,
    )
    meas = re.search(r"/begin MEASUREMENT\s+rpm\b.*?/end MEASUREMENT", text, re.S).group(0)
    rpm_addr = int(re.search(r"ECU_ADDRESS\s+(0x[0-9A-Fa-f]+)", meas).group(1), 16)
    event = int(re.search(r"EVENT\s+(0x[0-9A-Fa-f]+)", meas).group(1), 16)
    datatype = re.search(
        r'/begin MEASUREMENT\s+rpm\s+"[^"]*"\s+(\S+)', meas
    ).group(1)
    return {
        "host": host,
        "port": int(port_s),
        "gain_addr": gain_addr,
        "rpm_addr": rpm_addr,
        "event": event,
        "rpm_datatype": datatype,
    }


# ---- the pyxcp session ----


def make_capture_policy():
    """A pyxcp frame-acquisition policy that captures DAQ DTOs into a
    plain Python list (the shipped C++ queue is not Python-iterable)."""
    from pyxcp.transport.base import FrameAcquisitionPolicy, FrameCategory

    class Capture(FrameAcquisitionPolicy):
        def __init__(self) -> None:
            super().__init__(None)
            self.daq: list[bytes] = []

        def feed(self, category, counter, timestamp, payload) -> None:  # noqa: D401
            if category == FrameCategory.DAQ:
                self.daq.append(bytes(payload))

        def finalize(self) -> None:
            pass

    return Capture()


def run_session(a2l: dict[str, object]) -> None:
    from pyxcp.config import create_application_from_config
    from pyxcp.master import Master

    cfg = create_application_from_config(
        {
            "Transport": {
                "Eth": {
                    "host": a2l["host"],
                    "port": a2l["port"],
                    "protocol": "UDP",
                    "ipv6": False,
                },
                "layer": "ETH",
            }
        }
    )
    # Surface slave errors immediately instead of pyxcp's retry loop.
    cfg.general.disable_error_handling = True

    policy = make_capture_policy()
    with Master("eth", cfg, policy=policy) as m:
        # (a) CONNECT using only the A2L transport block.
        resp = m.connect()
        print(f"CONNECT  maxCto={resp.maxCto} maxDto={resp.maxDto}")
        assert resp.maxCto == 8, resp.maxCto
        assert resp.maxDto == 8, resp.maxDto

        # (b) UPLOAD the known characteristic at its A2L ECU address.
        m.setMta(a2l["gain_addr"])
        got = struct.unpack("<f", m.upload(4))[0]
        print(f"UPLOAD   gain @ {a2l['gain_addr']:#06x} = {got} (expect {GAIN_INIT})")
        assert got == GAIN_INIT, f"UPLOAD gain {got} != {GAIN_INIT}"

        # (c) DOWNLOAD a new value and read it back (calibration). The
        # vECU applies queued writes at its sync point; a brief wait
        # lets a step boundary pass.
        m.setMta(a2l["gain_addr"])
        m.download(struct.pack("<f", GAIN_NEW))
        time.sleep(0.05)
        back = struct.unpack("<f", m.shortUpload(4, a2l["gain_addr"]))[0]
        print(f"DOWNLOAD gain := {GAIN_NEW}; read back = {back}")
        assert back == GAIN_NEW, f"read-back {back} != {GAIN_NEW}"

        # (d) DAQ on the A2L-declared event: one ODT entry measuring the
        # 2-byte `rpm` at its A2L address, timestamped.
        m.freeDaq()
        m.allocDaq(1)
        m.allocOdt(0, 1)
        m.allocOdtEntry(0, 0, 1)
        m.setDaqPtr(0, 0, 0)
        m.writeDaq(0xFF, 2, 0, a2l["rpm_addr"])
        m.setDaqListMode(0x10, 0, a2l["event"], 1, 0)  # 0x10 = timestamped
        m.startStopDaqList(0x02, 0)  # select list 0
        m.startStopSynch(0x01)  # start selected
        time.sleep(0.20)
        m.startStopSynch(0x00)  # stop all
        time.sleep(0.05)

        frames = list(policy.daq)
        print(f"DAQ      received {len(frames)} DTOs")
        assert len(frames) >= 3, f"too few DAQ frames: {len(frames)}"

        values = []
        timestamps = []
        for f in frames:
            # PID(1) + timestamp(4, LE) + rpm(2, LE)
            assert f[0] == 0x00, f"unexpected ODT PID {f[0]:#x}"
            assert len(f) == 7, f"unexpected DTO length {len(f)}: {f.hex()}"
            timestamps.append(struct.unpack("<I", f[1:5])[0])
            values.append(struct.unpack("<H", f[5:7])[0])
        print(f"         first DTOs: {[fr.hex() for fr in frames[:3]]}")
        print(f"         values={values[:3]}  timestamps={timestamps[:3]}")

        assert all(v == RPM for v in values), f"DAQ values not all {RPM}: {set(values)}"
        # Timestamps are the vECU sim clock: strictly increasing, spaced
        # by exactly PERIOD_US (the sim advances one period per tick).
        for a, b in zip(timestamps, timestamps[1:]):
            assert b - a == PERIOD_US, f"timestamp step {b - a} != {PERIOD_US}"
        assert timestamps[0] % PERIOD_US == 0, timestamps[0]

        m.disconnect()
        print("DISCONNECT ok")


def main() -> int:
    binary = vecu_binary()
    with tempfile.TemporaryDirectory() as tmp:
        a2l_path = os.path.join(tmp, "vecu.a2l")
        print(f"launching: {binary} 127.0.0.1:0 {a2l_path}")
        proc = subprocess.Popen(
            [binary, "127.0.0.1:0", a2l_path],
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
        )
        try:
            ready_addr = wait_for_ready(proc)
            a2l_text = pathlib.Path(a2l_path).read_text()
            a2l = extract_a2l(a2l_text)
            print(f"A2L endpoint: {a2l['host']}:{a2l['port']} (ready addr {ready_addr})")
            assert f"{a2l['host']}:{a2l['port']}" == ready_addr, (
                "A2L endpoint disagrees with the bound address"
            )
            run_session(a2l)
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
    print("\nINTEROP OK: pyxcp connected, uploaded, calibrated, and measured")
    print("           the ruxcp slave over UDP using only its generated A2L.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
