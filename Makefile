SOURCEDIR = spec
BUILDDIR  = spec/_build

# `pds` from PATH (installed via `cargo install pds-cli`).
PDS = pds

.PHONY: html strict needs serve clean interop

interop:  ## Interop: drive the slave with a real pyxcp master (ISSUE_0010)
	@# Dedicated target — NOT part of `cargo test` / the default build:
	@# it spawns a subprocess, binds a UDP socket, and needs the pyxcp
	@# dev group, so it is kept out of the fast, hermetic unit path.
	cargo build --example vecu
	uv run --group dev python interop/test_pyxcp_interop.py

html:  ## Build the HTML spec (NOT the gate — ADR_0017)
	uv run sphinx-build -b html "$(SOURCEDIR)" "$(BUILDDIR)/html"

strict:  ## Strict gate — every spec mutation must pass this (ADR_0007, ADR_0017)
	$(PDS) check

needs:  ## Build a fresh needs.json for querying (ADR_0006)
	$(PDS) build

serve:  ## Live preview with auto-rebuild (port 8000)
	uv run sphinx-autobuild "$(SOURCEDIR)" "$(BUILDDIR)/html"

clean:  ## Remove build artifacts
	rm -rf "$(BUILDDIR)"
