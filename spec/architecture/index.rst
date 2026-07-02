Architecture Decisions
======================

.. needtable::
   :types: arch-decision
   :columns: id;title;status
   :style: table

.. arch-decision:: uv is the Python project and environment manager
   :id: ADR_0001
   :status: accepted

   **Context.** ruxcp's implementation language is Rust, but the living
   spec is a Sphinx/sphinx-needs project, so a Python toolchain must be
   reproducible across dev machines, the devcontainer, and the CI gate.

   **Decision.** uv manages the Python project and environment: deps are
   declared in ``pyproject.toml`` (``package = false``), pinned in a
   committed ``uv.lock``, and every Python invocation goes through
   ``uv run`` (Makefile, CI, docs). Considered and rejected: pip +
   requirements.txt + manual venv (no deterministic lockfile, drift
   between machines); Poetry (slower resolver, heavier tooling,
   redundant next to uv).

   **Consequences.** ✅ One fast tool for venv + lockfile + running;
   identical envs locally, in the devcontainer, and in CI (setup-uv).
   ❌ Contributors must install uv; ``uv.lock`` adds merge churn on
   dependency bumps.
