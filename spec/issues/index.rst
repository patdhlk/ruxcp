Issues
======

.. needtable::
   :types: issue
   :columns: id;title;status;kind
   :style: table

.. issue:: Tracer bullet: UDP transport + sans-io core, CONNECT to UPLOAD round trip
   :id: ISSUE_0001
   :status: done
   :kind: feature
   :implements: REQ_0001

   Scaffold the cargo workspace (``ruxcp-core``, ``ruxcp-transport``,
   ``ruxcp`` facade) and build the thinnest end-to-end path: a sans-io
   protocol state machine (frames in, frames out, no I/O, no clocks)
   handling CONNECT, DISCONNECT, GET_STATUS, SET_MTA, SHORT_UPLOAD and
   UPLOAD against a stub memory region, served over UDP with XCPonEth
   length/CTR framing by a tokio transport task. Marked ready-for-human
   because it fixes the workspace layout and the core API shape all
   later issues build on.
   Verify: an off-the-shelf XCP master (e.g. pyxcp) connects over UDP
   and uploads known bytes; core protocol tests run by injecting raw
   frames without any socket.

.. issue:: TCP transport behind the transport trait
   :id: ISSUE_0002
   :status: done
   :kind: feature
   :implements: REQ_0002

   Add XCPonEth over TCP to ``ruxcp-transport``: accept a single master
   connection, reframe the byte stream into XCP messages via the
   length-prefixed header, and drive the same sans-io core through the
   existing transport trait — the trait must absorb the datagram vs
   stream asymmetry without leaking into the core.
   Verify: the ISSUE_0001 round trip (CONNECT, GET_STATUS, UPLOAD)
   passes unchanged over TCP, and a reframing unit test covers messages
   split and coalesced across TCP segment boundaries.

.. issue:: ASAM segment/page virtual memory model with calibration commands
   :id: ISSUE_0003
   :status: done
   :kind: feature
   :implements: REQ_0003

   Replace the tracer's stub memory with the real model: the virtual
   address space is organized as ASAM segments containing pages, each
   page backed by a ruxcp-owned buffer with access permissions. Wire up
   the CAL command group (DOWNLOAD, DOWNLOAD_NEXT, MODIFY_BITS) plus
   address resolution through the active page; writes may apply
   immediately for now (ISSUE_0006 adds the sync-point queue).
   Verify: DOWNLOAD to a RAM page reads back changed via UPLOAD;
   DOWNLOAD targeting a ROM/FLASH page returns ERR_WRITE_PROTECTED.

.. issue:: Calibration page switching with independent ECU/XCP selectors
   :id: ISSUE_0004
   :status: done
   :kind: feature
   :implements: REQ_0004

   Implement the PAG command group on the segment model: SET_CAL_PAGE
   and GET_CAL_PAGE with independent ECU-access and XCP-access
   active-page selectors per the mode bits, COPY_CAL_PAGE for
   reference-to-working initialization, and GET_PAG_PROCESSOR_INFO /
   segment info queries advertising the segment layout.
   Verify: with ECU on the working page and XCP switched to the
   reference page, UPLOAD returns reference contents while the vECU
   binding still reads working values; COPY_CAL_PAGE makes both pages
   byte-identical.

.. issue:: Event-pumped DAQ engine with dynamic allocation and sim-time clocks
   :id: ISSUE_0005
   :status: done
   :kind: feature
   :implements: REQ_0005, REQ_0007, REQ_0008

   Build the DAQ engine: dynamic list configuration (FREE_DAQ,
   ALLOC_DAQ, ALLOC_ODT, ALLOC_ODT_ENTRY, SET_DAQ_LIST_MODE,
   START_STOP_DAQ_LIST, GET_DAQ_PROCESSOR_INFO et al.), with sampling
   executed synchronously on the vECU thread when it calls
   ``trigger_event(id, sim_time)`` — one consistent snapshot per event —
   and DAQ timestamps plus GET_DAQ_CLOCK reporting the vECU-supplied
   simulation time. The DAQ data model carries a direction field so
   STIM can land later without reshaping it.
   Verify: a master allocates a DAQ list on an event channel, starts
   measurement, and receives DTOs whose values match the sim state at
   each trigger and whose timestamps equal the passed sim time exactly,
   reproducibly across runs.

.. issue:: Queued calibration writes applied at vECU sync points
   :id: ISSUE_0006
   :status: done
   :kind: feature
   :implements: REQ_0006

   Route XCP memory writes through a queue that the vECU drains at a
   synchronization point it controls (e.g. step boundary), applying all
   pending writes atomically so no sim step observes a partially
   applied DOWNLOAD; the command response still acknowledges per
   protocol.
   Verify: a multi-byte DOWNLOAD issued mid-step is invisible to reads
   within that step and fully visible in the next; a torn-write test
   asserts no intermediate state is ever observable from the sim side.

.. issue:: Typed registration API and zero-dep A2L generation
   :id: ISSUE_0007
   :status: done
   :kind: feature
   :implements: REQ_0009

   Add the explicit typed registration API (measurements,
   characteristics, event channels bound to segment addresses ruxcp
   assigns) and the ``ruxcp-a2l`` crate — empty ``[dependencies]``,
   enforced — emitting an A2L with MEASUREMENT, CHARACTERISTIC,
   MEMORY_SEGMENT, DAQ event, and XCP IF_DATA (transport parameter)
   sections generated from the registry.
   Verify: register a small vECU, generate the A2L, and drive a
   measurement + calibration session from a standard master using only
   that file — no manual A2L edits.

.. issue:: Zero-dep A2L consumption for address layout
   :id: ISSUE_0008
   :status: done
   :kind: feature
   :implements: REQ_0010

   Add an A2L parser to ``ruxcp-a2l`` (still zero external
   dependencies) that reads an existing A2L and lays out ruxcp's
   virtual segments, pages, and addresses to match its MEMORY_SEGMENT
   and calibration descriptions, so a vECU can mimic a real ECU's
   calibration data layout; full semantic A2L validation is explicitly
   out of scope.
   Verify: round-trip test — an A2L generated by ISSUE_0007 parses back
   into an equivalent memory layout, and a real-world sample A2L
   produces segments whose addresses match its MEMORY_SEGMENT entries.

.. issue:: Region-granular user-backed memory (the ADR_0003 escape hatch)
   :id: ISSUE_0009
   :status: in-progress
   :kind: improvement
   :links: ADR_0003, REQ_0003

   ADR_0003 promises a trait escape hatch so advanced users can back a
   region with their own storage (zero-copy onto an existing sim's
   state), but the shipped ``Memory`` trait covers the whole address
   space — backing one region means reimplementing everything including
   PAG semantics. Add a region-granular seam: a user-implementable
   backing trait for a single segment/page buffer that plugs into
   ``SegmentedMemory`` alongside ruxcp-owned pages, preserving page
   permissions, page switching, and the pending-write overlay.
   Verify: a test backs one segment's working page with user storage,
   serves DOWNLOAD/UPLOAD and page switching over it unchanged, and
   observes the user buffer mutating; ruxcp-owned segments coexist.

.. issue:: Interop validation against an off-the-shelf master (pyxcp)
   :id: ISSUE_0010
   :status: in-progress
   :kind: improvement
   :links: REQ_0009, REQ_0010

   REQ_0009's "sufficient for a standard master" and ISSUE_0001's
   verify criterion (pyxcp) are currently demonstrated only by in-repo
   hand-rolled masters, and ISSUE_0008's "real-world A2L" by a
   synthetic vendor-shaped fixture. Close the gap: add pyxcp as a dev
   dependency of the Python toolchain, an example vECU binary, and an
   interop test in which pyxcp consumes the generated A2L, connects
   over Ethernet, uploads/calibrates, and runs a DAQ measurement.
   Verify: the pyxcp-driven session passes in CI-runnable form (make
   target or cargo-invoked script) using only the generated A2L.

.. issue:: Block transfer modes for bulk calibration transfers
   :id: ISSUE_0011
   :status: needs-triage
   :kind: feature
   :links: FEAT_0001

   FEAT_0001's scope lists block-transfer modes, but no requirement was
   sliced for them: DOWNLOAD_NEXT currently answers ERR_SEQUENCE
   unconditionally (block mode unadvertised), which the review flagged
   as a weaker-than-literal reading of ISSUE_0003's command list. Add
   master block mode (DOWNLOAD/DOWNLOAD_NEXT sequences with
   MAX_BS/MIN_ST advertisement) and slave block mode for UPLOAD, plus
   the matching A2L IF_DATA hints. Needs a requirement sliced under
   FEAT_0001 before implementation (this issue is the placeholder the
   triage flow should route).

.. issue:: Review cleanup: rustdoc links, StubMemory demotion, zero-dep guard
   :id: ISSUE_0012
   :status: in-progress
   :kind: chore
   :links: ADR_0006, ADR_0007

   Sweep the pass-with-findings items from the ISSUE_0001..0008 review
   that are pure hygiene: fix the two broken rustdoc intra-doc links
   (``fmt_num`` in ruxcp-a2l, ``Slave`` in ruxcp-transport's udp
   module) and deny broken links workspace-wide so they cannot recur;
   demote ``StubMemory`` from the public facade to test support (the
   turnkey API should not advertise a permissionless test double); make
   the empty-``[dependencies]`` guarantee of ruxcp-core and ruxcp-a2l
   mechanical (a test that fails when a dependency lands) instead of a
   manifest comment.
   Verify: cargo doc emits zero warnings; the facade no longer exports
   StubMemory; the guard test goes red when a dependency is added.
