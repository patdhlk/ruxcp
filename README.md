# ruxcp

A Rust implementation of the ASAM XCP protocol (ASAM MCD-1 XCP, the
measurement and calibration protocol popularized by Vector tooling) with
**virtualized memory** — the XCP slave's address space is virtual rather
than tied to physical ECU memory, so it can serve measurement and
calibration traffic for simulated / virtual ECUs.

## Specification

The living spec (requirements, architecture decisions, glossary, issues)
is a sphinx-needs project under `spec/`:

- `make html` — build the HTML spec
- `make serve` — live preview on port 8000
- `make strict` — the strict gate (`pds check`); every spec change must pass
- `make needs` — fresh `spec/_build/needs/needs.json` for querying
