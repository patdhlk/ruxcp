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

.. arch-decision:: Protocol core is sans-io; async transport layers on top
   :id: ADR_0002
   :status: accepted
   :refines: FEAT_0001
   :links: REQ_0001, REQ_0002

   **Context.** ruxcp is a slave-only implementation with no master of
   its own, so protocol correctness must be testable without a peer.
   Both UDP and TCP ship from the start (with a transport trait for
   future CAN), and the core may later be embedded in sim frameworks
   with their own runtimes.

   **Decision.** The protocol core is a pure state machine — frames in,
   frames and effects out, no I/O, no clocks — driven by a separate
   tokio-based transport layer that only moves packets (the quinn/h2
   pattern). Considered and rejected: async-native tokio throughout
   (protocol tests need sockets or heavy mocking; core welded to tokio
   forever); sync threads with blocking sockets (awkward timers, poor
   embedding into async sim hosts).

   **Consequences.** ✅ Protocol tests inject raw CMD frames and assert
   on RES/ERR/DTO bytes — no master, no sockets; UDP/TCP/future-CAN
   stay symmetric; non-tokio hosts can drive the core directly.
   ❌ Every feature is built twice-layered (state machine + driver
   glue); effects/timer handling needs explicit plumbing that
   async-native code would get for free.

.. arch-decision:: ruxcp owns the virtual memory; MemoryRegion trait is the escape hatch
   :id: ADR_0003
   :status: accepted
   :refines: FEAT_0001
   :links: REQ_0003

   **Context.** A virtual ECU has no physical address space; someone
   must own the bytes that XCP addresses point at, and page switching,
   checksums, and init-from-reference need coherent semantics over
   them.

   **Decision.** ruxcp hosts the address space: registered
   segments/pages are backed by ruxcp-owned buffers with per-page
   permissions, and the vECU binds typed variables through ruxcp's API.
   A ``MemoryRegion`` trait lets advanced users back a region with
   their own storage. Considered and rejected: pure trait with the
   vECU owning everything (page switching and atomic DAQ sampling
   become every user's problem); mmap/shared-memory backing (locks in
   an IPC story and platform code before the core exists).

   **Consequences.** ✅ Page switching, BUILD_CHECKSUM, and atomic
   writes are implementable centrally with no unsafe pointer-chasing
   into user code; ROM semantics enforced in one place. ❌ The vECU
   reads state through binding handles instead of plain fields — one
   indirection per access; zero-copy mapping onto an existing sim's
   structs needs the trait escape hatch.

.. arch-decision:: Full ASAM segment/page addressing from day one
   :id: ADR_0004
   :status: accepted
   :refines: FEAT_0001
   :links: REQ_0003, REQ_0004

   **Context.** XCP addresses are a 32-bit address plus 8-bit
   extension, while the ASAM PAG feature thinks in segments and pages;
   the two schemes must be reconciled, and ruxcp aims for spec
   fidelity so standard masters behave against it exactly as against a
   real paged ECU.

   **Decision.** Segments and pages are first-class from the start:
   segments are address containers with N pages each, and each
   calibration segment tracks independent ECU-access and XCP-access
   active-page selectors per the SET_CAL_PAGE mode bits, with
   COPY_CAL_PAGE. Considered and rejected: flat 32-bit space with
   segments as metadata (recommended for smaller scope, overruled for
   fidelity — deviates once multi-page workflows appear); address
   extension as region selector (fights how A2L generators emit ext=0
   flat addresses); locked-together page pointers (silently deviates
   from what the master requested).

   **Consequences.** ✅ The PAG command group is fully faithful —
   CANape-style working/reference-page workflows just work; flash-like
   segment shapes are ready for a future PGM milestone. ❌ Heavier
   model up front (segment/page state machine, more PROCESSOR_INFO
   surface) whose generality exceeds what simple vECUs need; address
   resolution always goes through active-page indirection.

.. arch-decision:: Event-pumped concurrency — sim thread samples, writes land at sync points
   :id: ADR_0005
   :status: accepted
   :refines: FEAT_0001
   :links: REQ_0005, REQ_0006, REQ_0008

   **Context.** The sim thread reads and writes bound variables while
   the transport task serves DOWNLOAD and DAQ; XCP DAQ is
   event-channel-driven by design, and determinism is half the value
   proposition of measuring virtual ECUs.

   **Decision.** The vECU pumps ruxcp: DAQ sampling executes
   synchronously inside ``trigger_event(id, sim_time)`` on the sim
   thread, DAQ timestamps and GET_DAQ_CLOCK report the supplied sim
   time, and XCP writes queue and apply atomically at
   vECU-controlled sync points. Considered and rejected: locks with
   XCP-side access anytime (real-ECU-like but samples can tear across
   a step and runs are not reproducible); hybrid with immediate
   writes (a step can observe a half-updated curve/map); wall-clock
   stamping (distorts faster/slower-than-real-time runs).

   **Consequences.** ✅ Samples are consistent snapshots per event;
   measurement runs are bit-reproducible and correct at any sim speed.
   ❌ Sampling and write-application cost lands on the sim thread's
   step budget; behavior deviates from a real ECU, where calibration
   writes land mid-computation; a stalled sim means no DAQ data and
   stale acknowledged writes.

.. arch-decision:: A2L module is hand-rolled with zero dependencies, generating and consuming
   :id: ADR_0006
   :status: accepted
   :refines: FEAT_0001
   :links: REQ_0009, REQ_0010

   **Context.** Virtual ECUs have no linker map, so ruxcp assigns
   addresses and is the only source of truth a master's A2L can come
   from; conversely, mimicking a real ECU requires laying out memory
   from an existing A2L. The A2L surface should be auditable without
   trusting third-party parser crates.

   **Decision.** ``ruxcp-a2l`` both generates A2L (measurements,
   characteristics, MEMORY_SEGMENTs, DAQ events, XCP IF_DATA) and
   parses existing A2L for address layout, with an empty
   ``[dependencies]`` — parser and emitter are hand-rolled. The
   zero-dependency constraint applies to this module only; the rest of
   the project uses the ecosystem pragmatically (tokio et al.).
   Considered and rejected: the ``a2lfile`` crate (surrenders the
   zero-dep guarantee for the most standards-critical surface);
   generate-only (no path to mimicking real ECUs); no A2L involvement
   (library complete yet unusable out of the box); zero-dep everywhere
   (reinventing an async runtime for no comparable win).

   **Consequences.** ✅ Turnkey workflow — register, generate, open in
   CANape; supply-chain-clean A2L handling; round-trip (generate →
   parse) is testable in-repo. ❌ A2L is a large grammar — hand-rolled
   parsing is a substantial, ongoing maintenance surface; consumption
   must stay scoped to address layout, not full semantic validation,
   or the scope explodes.

.. arch-decision:: Cargo workspace with core, a2l, transport, and facade crates
   :id: ADR_0007
   :status: accepted
   :refines: FEAT_0001

   **Context.** The design has hard seams — sans-io core (ADR_0002),
   zero-dep A2L (ADR_0006), tokio transport — and convention alone
   does not keep dependencies from leaking across them.

   **Decision.** A cargo workspace: ``ruxcp-core`` (sans-io protocol +
   memory model), ``ruxcp-a2l`` (empty ``[dependencies]``, enforced by
   the manifest), ``ruxcp-transport`` (tokio UDP/TCP), and ``ruxcp``
   (facade re-exporting the turnkey path). Considered and rejected:
   single crate with feature flags (zero-dep promise becomes
   convention; feature matrices under-tested); two crates
   core+everything-else (A2L shares a Cargo.toml with tokio again).

   **Consequences.** ✅ The dependency policy is structurally
   enforceable — cargo refuses a tokio type in core; embedders can
   take ``ruxcp-core`` alone. ❌ Four crates to version and publish in
   lockstep; cross-crate API changes touch multiple manifests and
   changelogs.

.. arch-decision:: DAQ lists are dynamically allocated only
   :id: ADR_0008
   :status: accepted
   :refines: FEAT_0001
   :links: REQ_0007

   **Context.** XCP offers static (predeclared) and dynamic
   (master-allocated) DAQ list configuration; the DAQ state machine is
   the hairiest part of the protocol, and static lists exist for
   ROM/RAM-constrained hardware that a virtual ECU is not.

   **Decision.** Only dynamic configuration (FREE_DAQ, ALLOC_DAQ,
   ALLOC_ODT, ALLOC_ODT_ENTRY) is implemented — what CANape does by
   default against modern slaves. Considered and rejected: static only
   (legacy model, breaks the register-and-measure-anything workflow);
   both (static+dynamic interact in list numbering and FREE_DAQ
   semantics, roughly doubling the test surface for a mode virtual
   ECUs won't use).

   **Consequences.** ✅ One allocation model keeps the DAQ state
   machine and its test matrix as small as it can be. ❌ A master
   configured for static-DAQ-only slaves cannot measure; a fidelity
   gap against the full spec ruxcp otherwise leans toward.

.. arch-decision:: Explicit registration API first; derive-macro sugar later
   :id: ADR_0009
   :status: accepted
   :refines: FEAT_0001

   **Context.** vECUs must bind measurements, characteristics, and
   events; xcp-lite-style attribute macros are the ergonomic
   benchmark, but proc-macro design errors are expensive to unwind
   while the underlying semantics are still being designed.

   **Decision.** A typed, explicit registration/builder API is the
   foundation and ships first; a ``#[derive]`` proc-macro crate comes
   later as pure sugar over that API. Considered and rejected:
   macros from the start (can only be as good as the unstabilized API
   underneath; hides the contract while it is still moving); explicit
   only, permanently (per-field boilerplate on large parameter structs
   pushes every serious user to write their own macro).

   **Consequences.** ✅ The binding contract stays visible and testable
   while it stabilizes; the macro layer can be added without breaking
   anyone. ❌ Early adopters pay registration boilerplate; demo appeal
   lags xcp-lite until the derive crate lands.

.. arch-decision:: Session end applies pending calibration writes
   :id: ADR_0010
   :status: accepted
   :refines: FEAT_0001
   :links: ADR_0005, REQ_0006

   **Context.** ADR_0005 queues XCP writes until a vECU-controlled sync
   point, but a session can end — orderly DISCONNECT or socket close
   (which the transport turns into a synthesized DISCONNECT) — while
   acknowledged writes are still pending. Some policy must dispose of
   them, and the shipped one (apply on DISCONNECT) existed only in code
   comments until the ISSUE_0001..0008 review flagged it.

   **Decision.** Session end is an additional, slave-controlled sync
   point: DISCONNECT applies all pending writes atomically under the
   ``SharedSlave`` lock, and because socket close synthesizes
   DISCONNECT, orderly and abrupt session ends share the policy.
   Considered and rejected: dropping pending writes (the master treats
   an acknowledged DOWNLOAD as landed — silently losing it breaks every
   calibration tool's contract); holding them until the next vECU sync
   point (queue state would outlive the session that created it, and a
   paused sim would leak one master's writes into the next session).

   **Consequences.** ✅ Acknowledged writes always land; one policy
   covers both end paths; the queue never crosses sessions. ❌ This is
   the one exception to ADR_0005's "vECU-controlled" invariant: a vECU
   that reads shared state in several separate lock acquisitions per
   step can observe calibration change mid-step when a session ends.
   vECUs that take one ``with_slave`` closure per step (the documented
   pattern) are unaffected.
