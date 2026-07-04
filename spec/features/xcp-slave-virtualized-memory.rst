XCP slave with virtualized memory
=================================

.. feat:: XCP slave with virtualized memory for virtual ECUs
   :id: FEAT_0001
   :status: draft

   **Motivation.** Measurement and calibration of virtual ECUs (SIL
   targets, simulated controllers) with standard ASAM tooling such as
   CANape requires an XCP slave — but a virtual ECU has no physical
   address space for the slave to expose. ruxcp virtualizes the slave's
   memory: the address space is owned by the library, organized per the
   ASAM model, and bound to the simulation's variables and parameters.
   Because the simulation drives sampling and write application, every
   measurement run is deterministic and reproducible — including runs
   faster or slower than real time.

   **Scope.** XCP slave only (ASAM MCD-1 XCP 1.4 baseline). Sans-io
   protocol core driven by a tokio-based Ethernet transport layer (UDP
   and TCP behind a transport trait). Virtual memory as first-class ASAM
   segments and pages owned by ruxcp, with a ``MemoryRegion`` trait as
   escape hatch. Event-pumped DAQ with dynamic list allocation and
   sim-time stamping. Calibration page switching with independent
   ECU-access and XCP-access page pointers. A2L generation and
   consumption in a zero-dependency A2L module. Optional surfaces: seed
   & key (pluggable, default unlocked), GET_ID/EPK identification,
   USER_CMD escape hatch, BUILD_CHECKSUM, block-transfer modes. Explicit
   typed registration API for binding vECU variables and parameters.

   **Non-goals.** XCP master (tests inject raw frames into the sans-io
   core instead). Static DAQ lists. Wall-clock timestamps. Non-Ethernet
   transports (the trait allows them later). STIM (bypassing) and PGM
   (flash programming) are deferred — the DAQ data model is
   direction-aware and the segment model flash-shaped so both can land
   later without reshaping the core. Derive-macro registration sugar
   comes later as a separate crate on top of the explicit API.

   **Open ends.** License choice (OSS planned). STIM
   timeout/substitution semantics. The set of checksum algorithms
   BUILD_CHECKSUM advertises. Milestone ordering beyond "DAQ before
   STIM/PGM".

.. req:: Serve XCP over Ethernet via UDP
   :id: REQ_0001
   :status: implemented
   :satisfies: FEAT_0001

   The slave shall serve XCP over Ethernet via UDP using XCPonEth
   message framing (length/CTR headers) as defined by the ASAM XCP
   transport-layer specification.

.. req:: Serve XCP over Ethernet via TCP
   :id: REQ_0002
   :status: implemented
   :satisfies: FEAT_0001

   The slave shall serve XCP over Ethernet via TCP, reframing the byte
   stream into XCP messages via the XCPonEth length-prefixed header.

.. req:: Virtual memory is organized as ASAM segments and pages
   :id: REQ_0003
   :status: implemented
   :satisfies: FEAT_0001

   The slave shall organize its virtual address space as ASAM segments
   containing pages, with per-page access permissions; a write command
   (e.g. ``DOWNLOAD``) targeting a read-only page (ROM/FLASH) shall be
   rejected with an XCP error response.

.. req:: Independent ECU-access and XCP-access page selection
   :id: REQ_0004
   :status: implemented
   :satisfies: FEAT_0001

   Each calibration segment shall track independent ECU-access and
   XCP-access active-page selectors, settable per the ``SET_CAL_PAGE``
   mode bits and readable via ``GET_CAL_PAGE``, with ``COPY_CAL_PAGE``
   copying page contents (e.g. reference page to working page).

.. req:: DAQ sampling executes on the vECU thread at event trigger
   :id: REQ_0005
   :status: implemented
   :satisfies: FEAT_0001

   DAQ list sampling shall execute synchronously on the vECU's thread
   when the vECU triggers the associated event channel, so all values
   sampled for one event form a consistent snapshot of the sim step.

.. req:: Calibration writes apply atomically at vECU sync points
   :id: REQ_0006
   :status: implemented
   :satisfies: FEAT_0001

   Memory writes received via XCP shall be queued and applied atomically
   at a synchronization point controlled by the vECU, so no sim step
   observes a partially applied write.

.. req:: Dynamic DAQ list allocation
   :id: REQ_0007
   :status: implemented
   :satisfies: FEAT_0001

   The slave shall support dynamic DAQ list configuration via
   ``FREE_DAQ``, ``ALLOC_DAQ``, ``ALLOC_ODT``, and ``ALLOC_ODT_ENTRY``.

.. req:: DAQ data is stamped with vECU-supplied simulation time
   :id: REQ_0008
   :status: implemented
   :satisfies: FEAT_0001

   DAQ timestamps and ``GET_DAQ_CLOCK`` responses shall report the
   simulation time supplied by the vECU when triggering events, not a
   host clock.

.. req:: Generate an A2L from registered bindings
   :id: REQ_0009
   :status: implemented
   :satisfies: FEAT_0001

   ruxcp shall generate an A2L file describing the registered
   measurements, characteristics, memory segments, DAQ event channels,
   and XCP ``IF_DATA`` (transport parameters), sufficient for a standard
   master to connect and measure without manual A2L editing.

.. req:: Consume an existing A2L for address layout
   :id: REQ_0010
   :status: implemented
   :satisfies: FEAT_0001

   ruxcp shall parse an existing A2L file and lay out its virtual
   segments and addresses to match the A2L's memory description, so a
   vECU can mimic a real ECU's calibration data layout.
