# ruxcp

A Rust implementation of the ASAM XCP protocol (ASAM MCD-1 XCP) with
virtualized memory — the XCP slave's address space is virtual rather than
tied to physical ECU memory, for measurement/calibration of virtual ECUs.

## Agent skills (patdhlk-skills)

- Issue backend: **sphinx-needs**. Config + role map: `ubproject.toml` →
  `[tool.patdhlk-skills]`. Resolve directives ONLY through the role map.
- Query the needs corpus via needs.json, never by grepping RST: `pds build`
  (no pds: `ubc build needs --outpath spec/_build/needs/needs.json`, or
  `uv run sphinx-build -b needs spec spec/_build/needs`), then `jq` on
  `spec/_build/needs/needs.json`. Rebuild before every query.
- New need IDs: dense max+1 per prefix, from a fresh needs.json.
- Every spec mutation must end with the strict gate: `pds check` (no pds:
  `uv run sphinx-build -W -b html spec spec/_build/html`). Exit 0 =
  clean, 1 = violations (read the JSON findings on stdout, fix the corpus),
  2 = tool/config error (stop and escalate). Branch on the exit code.
- Issues live in `spec/issues/index.rst`; `:status:` carries
  the triage state machine: needs-triage → needs-info | ready-for-agent |
  ready-for-human → in-progress → done | wontfix. Edit status in place —
  git history is the audit trail.
