use crate::daq::{DaqEngine, DaqError, EventChannel, UnknownEvent};
use crate::{
    Accessor, Memory, OutOfRange, PID_ERR, PID_RES, PageError, WriteError, WriteTarget, cmd, err,
};

/// One validated XCP write awaiting the vECU's sync point (REQ_0006),
/// pinned to the segment+page it resolved to at command time.
struct PendingWrite {
    addr: u32,
    data: Vec<u8>,
    target: WriteTarget,
}

/// SET_CAL_PAGE / GET_CAL_PAGE mode bit: the ECU-access selector.
const MODE_ECU: u8 = 0x01;
/// SET_CAL_PAGE / GET_CAL_PAGE mode bit: the XCP-access selector.
const MODE_XCP: u8 = 0x02;
/// SET_CAL_PAGE mode bit: apply to ALL segments.
const MODE_ALL: u8 = 0x80;

/// CONNECT RESOURCE byte: bit 0 = CAL/PAG, bit 2 = DAQ, bit 3 =
/// STIM, bit 4 = PGM. Calibration/page switching and DAQ are served.
const RESOURCE_CAL_PAG_DAQ: u8 = 0x01 | 0x04;

/// GET_STATUS session status bit: at least one DAQ list is running.
const SESSION_DAQ_RUNNING: u8 = 0x40;

/// Upper bound of the pending calibration-write queue in entries
/// (each at most MAX_CTO-2 = 6 bytes for DOWNLOAD, 4 for
/// MODIFY_BITS). When the queue is full, DOWNLOAD and MODIFY_BITS
/// answer ERR_MEMORY_OVERFLOW at command time until a sync point
/// drains it. Generous: a master would need thousands of writes
/// between two sim steps to hit it.
pub const PENDING_WRITE_CAPACITY: usize = 4096;

/// Maximum CTO (command transfer object) packet length in bytes.
pub const MAX_CTO: u8 = 8;
/// Maximum DTO (data transfer object) packet length in bytes.
pub const MAX_DTO: u16 = 8;
/// XCP protocol layer version (major), advertised in CONNECT.
pub const PROTOCOL_LAYER_VERSION: u8 = 0x01;
/// XCP transport layer version (major), advertised in CONNECT.
pub const TRANSPORT_LAYER_VERSION: u8 = 0x01;

/// The sans-io XCP slave state machine.
///
/// Owns the session state (connected or not) and the memory transfer
/// address; reads go through the [`Memory`] seam.
pub struct Slave<M: Memory> {
    memory: M,
    connected: bool,
    mta: u32,
    events: Vec<EventChannel>,
    /// Last simulation time seen (microseconds), as supplied by the
    /// vECU via [`Self::trigger_event`] or [`Self::set_sim_time`] —
    /// GET_DAQ_CLOCK reports this; 0 before any time arrived.
    sim_time: u32,
    daq: DaqEngine,
    /// XCP writes validated and acknowledged but not yet applied:
    /// they land — FIFO — at the next vECU sync point (REQ_0006,
    /// ADR_0005). XCP-side reads overlay this queue for
    /// read-your-writes; `ecu_read` never sees it.
    pending: Vec<PendingWrite>,
}

impl<M: Memory> Slave<M> {
    /// Creates a disconnected slave over the given memory, without
    /// DAQ event channels (measurement needs [`Self::with_events`]).
    pub fn new(memory: M) -> Self {
        Self::with_events(memory, Vec::new())
    }

    /// Creates a disconnected slave over the given memory with the
    /// vECU's declared DAQ event channels.
    pub fn with_events(memory: M, events: Vec<EventChannel>) -> Self {
        Self {
            memory,
            connected: false,
            mta: 0,
            events,
            sim_time: 0,
            daq: DaqEngine::default(),
            pending: Vec::new(),
        }
    }

    /// The declared DAQ event channels (A2L generation reads these).
    pub fn events(&self) -> &[EventChannel] {
        &self.events
    }

    /// Called by the vECU on its sim thread when the event channel
    /// `event` occurs at simulation time `sim_time` (microseconds):
    /// samples every running DAQ list assigned to the event — one
    /// consistent snapshot per event — and remembers the time for
    /// GET_DAQ_CLOCK. Sans-io: this is the only way time enters the
    /// slave (besides [`Self::set_sim_time`]).
    pub fn trigger_event(&mut self, event: u16, sim_time: u32) -> Result<(), UnknownEvent> {
        if !self.events.iter().any(|e| e.id == event) {
            return Err(UnknownEvent(event));
        }
        // A step boundary is a sync point (REQ_0006): queued XCP
        // writes land before sampling, so every DTO of this event
        // sees the fully calibrated state.
        self.apply_pending_writes();
        self.sim_time = sim_time;
        self.daq.sample_event(event, sim_time, &self.memory);
        Ok(())
    }

    /// The vECU's sync point (REQ_0006): applies every queued XCP
    /// calibration write to memory, in FIFO order, and returns how
    /// many were applied. Atomic from the sim's perspective — callers
    /// hold the slave (transports lock the whole `SharedSlave`
    /// mutex), so no `ecu_read` can interleave with the drain.
    /// [`Self::trigger_event`] calls this before sampling; vECUs
    /// stepping without measurement call it at their step boundary.
    pub fn apply_pending_writes(&mut self) -> usize {
        let n = self.pending.len();
        for w in self.pending.drain(..) {
            // Validated at command time and pinned to its page; the
            // segment layout and page permissions are immutable, so
            // this cannot fail now.
            let _ = self.memory.write_pinned(w.target, w.addr, &w.data);
        }
        n
    }

    /// Removes and returns the oldest queued DTO packet; the
    /// transport layer drains this after each trigger and ships the
    /// packets to the master (interleaved with responses on the same
    /// framed stream).
    pub fn pop_dto(&mut self) -> Option<Vec<u8>> {
        self.daq.dtos.pop_front()
    }

    /// How many events were dropped whole because the DTO queue was
    /// full ([`crate::DAQ_QUEUE_CAPACITY`]).
    pub fn daq_overflow_events(&self) -> u64 {
        self.daq.overflow_events
    }

    /// Updates the slave's notion of simulation time (microseconds)
    /// without triggering any event, e.g. so GET_DAQ_CLOCK is
    /// meaningful between events.
    pub fn set_sim_time(&mut self, sim_time: u32) {
        self.sim_time = sim_time;
    }

    /// Whether an XCP session is currently established.
    pub fn is_connected(&self) -> bool {
        self.connected
    }

    /// The memory behind this slave — the ECU-side seam: the vECU
    /// binding (and the future DAQ sampler) reads through it, e.g.
    /// via [`crate::SegmentedMemory::ecu_read`].
    pub fn memory(&self) -> &M {
        &self.memory
    }

    /// Mutable access to the memory — the vECU-side mutation seam:
    /// the sim loop writes its outputs here between event triggers.
    /// ISSUE_0006 (queued calibration writes) and ISSUE_0007 (typed
    /// registration) will layer richer APIs over this.
    pub fn memory_mut(&mut self) -> &mut M {
        &mut self.memory
    }

    /// Handles one incoming CMD packet and returns the response
    /// packet, or `None` where the protocol says not to respond
    /// (before CONNECT, a slave only answers CONNECT).
    pub fn handle_command(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        let (&pid, params) = packet.split_first()?;
        if !self.connected && pid != cmd::CONNECT {
            return None;
        }
        Some(match pid {
            cmd::CONNECT => self.connect(params),
            cmd::DISCONNECT => self.disconnect(),
            cmd::GET_STATUS => self.get_status(),
            cmd::SET_MTA => self.set_mta(params),
            cmd::UPLOAD => self.upload(params),
            cmd::SHORT_UPLOAD => self.short_upload(params),
            cmd::DOWNLOAD => self.download(params),
            // Block-mode transfers are not supported yet, so a
            // DOWNLOAD_NEXT can never continue anything: it is always
            // out of sequence (masters that respect the advertised
            // standard mode never send it).
            cmd::DOWNLOAD_NEXT => error(err::SEQUENCE),
            cmd::MODIFY_BITS => self.modify_bits(params),
            cmd::SET_CAL_PAGE => self.set_cal_page(params),
            cmd::GET_CAL_PAGE => self.get_cal_page(params),
            cmd::GET_PAG_PROCESSOR_INFO => self.get_pag_processor_info(),
            cmd::GET_SEGMENT_INFO => self.get_segment_info(params),
            cmd::COPY_CAL_PAGE => self.copy_cal_page(params),
            cmd::GET_DAQ_CLOCK => self.get_daq_clock(),
            cmd::FREE_DAQ => self.free_daq(),
            cmd::ALLOC_DAQ => self.alloc_daq(params),
            cmd::ALLOC_ODT => self.alloc_odt(params),
            cmd::ALLOC_ODT_ENTRY => self.alloc_odt_entry(params),
            cmd::SET_DAQ_PTR => self.set_daq_ptr(params),
            cmd::WRITE_DAQ => self.write_daq(params),
            cmd::SET_DAQ_LIST_MODE => self.set_daq_list_mode(params),
            cmd::GET_DAQ_LIST_MODE => self.get_daq_list_mode(params),
            cmd::START_STOP_DAQ_LIST => self.start_stop_daq_list(params),
            cmd::START_STOP_SYNCH => self.start_stop_synch(params),
            cmd::GET_DAQ_PROCESSOR_INFO => self.get_daq_processor_info(),
            cmd::GET_DAQ_RESOLUTION_INFO => get_daq_resolution_info(),
            cmd::GET_DAQ_EVENT_INFO => self.get_daq_event_info(params),
            _ => error(err::CMD_UNKNOWN),
        })
    }

    fn connect(&mut self, params: &[u8]) -> Vec<u8> {
        // CONNECT carries a mode byte; without it the packet is malformed.
        if params.is_empty() {
            return error(err::CMD_SYNTAX);
        }
        self.connected = true;
        let [max_dto_0, max_dto_1] = MAX_DTO.to_le_bytes();
        vec![
            PID_RES,
            RESOURCE_CAL_PAG_DAQ, // RESOURCE: CAL/PAG + DAQ served; no STIM/PGM
            0x00,                 // COMM_MODE_BASIC: bit 0 clear => Intel (little-endian)
            MAX_CTO,
            max_dto_0,
            max_dto_1,
            PROTOCOL_LAYER_VERSION,
            TRANSPORT_LAYER_VERSION,
        ]
    }

    fn get_status(&self) -> Vec<u8> {
        // CURRENT_SESSION_STATUS: no store/clear requests; DAQ_RUNNING
        // while any list runs.
        let session = if self.daq.any_running() {
            SESSION_DAQ_RUNNING
        } else {
            0x00
        };
        vec![
            PID_RES, session, 0x00, // RESOURCE PROTECTION STATUS: nothing seed&key-protected
            0x00, // reserved
            0x00, // SESSION CONFIGURATION ID (u16 LE)
            0x00,
        ]
    }

    /// DISCONNECT ends the session and stops measurement: every DAQ
    /// list stops and queued DTOs are discarded (no master remains to
    /// receive them); the allocated configuration survives for a
    /// reconnecting master. Pending calibration writes were
    /// acknowledged to the master, so session end is a sync point:
    /// they apply rather than vanish (the transport synthesizes a
    /// DISCONNECT on socket close, giving abandoned sessions the
    /// same policy).
    fn disconnect(&mut self) -> Vec<u8> {
        self.apply_pending_writes();
        self.connected = false;
        self.daq.stop_all();
        vec![PID_RES]
    }

    /// SET_MTA parameters: reserved, reserved, address extension,
    /// address (u32 LE).
    fn set_mta(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([_, _, ext, a0, a1, a2, a3]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        if *ext != 0 {
            return error(err::OUT_OF_RANGE);
        }
        self.mta = u32::from_le_bytes([*a0, *a1, *a2, *a3]);
        vec![PID_RES]
    }

    /// UPLOAD parameters: number of data elements to read at the MTA.
    fn upload(&mut self, params: &[u8]) -> Vec<u8> {
        let Some(&n) = params.first() else {
            return error(err::CMD_SYNTAX);
        };
        match self.read_response(self.mta, n) {
            Ok(resp) => {
                self.mta = self.mta.wrapping_add(u32::from(n));
                resp
            }
            Err(resp) => resp,
        }
    }

    /// SHORT_UPLOAD parameters: number of data elements, reserved,
    /// address extension, address (u32 LE). Sets the MTA past the
    /// read bytes (equivalent to SET_MTA + UPLOAD).
    fn short_upload(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([n, _, ext, a0, a1, a2, a3]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        if *ext != 0 {
            return error(err::OUT_OF_RANGE);
        }
        let addr = u32::from_le_bytes([*a0, *a1, *a2, *a3]);
        match self.read_response(addr, *n) {
            Ok(resp) => {
                self.mta = addr.wrapping_add(u32::from(*n));
                resp
            }
            Err(resp) => resp,
        }
    }

    /// DOWNLOAD parameters: number of data elements, data bytes.
    /// Writes at the MTA and post-increments it on success. Standard
    /// (non-block) mode only: at most MAX_CTO-2 data bytes fit.
    fn download(&mut self, params: &[u8]) -> Vec<u8> {
        let Some((&n, data)) = params.split_first() else {
            return error(err::CMD_SYNTAX);
        };
        if usize::from(n) > usize::from(MAX_CTO) - 2 {
            return error(err::OUT_OF_RANGE);
        }
        let Some(data) = data.get(..usize::from(n)) else {
            return error(err::CMD_SYNTAX);
        };
        match self.write_response(self.mta, data) {
            Ok(resp) => {
                self.mta = self.mta.wrapping_add(u32::from(n));
                resp
            }
            Err(resp) => resp,
        }
    }

    /// MODIFY_BITS parameters: shift value S, AND mask A (u16 LE),
    /// XOR mask X (u16 LE). Per ASAM MCD-1 XCP, on the 32-bit word M
    /// at the MTA (little-endian per COMM_MODE_BASIC):
    /// `M = (M & !(A << S)) ^ (X << S)`. The MTA is not advanced.
    ///
    /// The word is read through the XCP overlay (read-your-writes:
    /// masks stack on still-pending DOWNLOADs the way the master
    /// observes them) and the result is queued as its **resolved
    /// byte-write**, not as a mask operation — applying masks at the
    /// sync point against possibly sim-mutated state would produce
    /// values the master never saw or verified.
    fn modify_bits(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([s, a0, a1, x0, x1]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        // A shift of 32 or more pushes both masks out of the word.
        if *s >= 32 {
            return error(err::OUT_OF_RANGE);
        }
        let a = u32::from(u16::from_le_bytes([*a0, *a1])) << s;
        let x = u32::from(u16::from_le_bytes([*x0, *x1])) << s;
        let mut word = [0u8; 4];
        if self.xcp_read(self.mta, &mut word).is_err() {
            return error(err::OUT_OF_RANGE);
        }
        let m = (u32::from_le_bytes(word) & !a) ^ x;
        match self.write_response(self.mta, &m.to_le_bytes()) {
            Ok(resp) | Err(resp) => resp,
        }
    }

    /// SET_CAL_PAGE parameters: mode byte, logical segment number,
    /// logical page number. Mode bits 0x01 (ECU access) and 0x02
    /// (XCP access) select which page selectors switch — at least
    /// one must be set; bit 0x80 switches ALL segments, ignoring
    /// the segment number parameter.
    fn set_cal_page(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([mode, segment, page]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        if mode & (MODE_ECU | MODE_XCP) == 0 {
            return error(err::MODE_NOT_VALID);
        }
        for (bit, accessor) in [(MODE_ECU, Accessor::Ecu), (MODE_XCP, Accessor::Xcp)] {
            if mode & bit == 0 {
                continue;
            }
            let result = if mode & MODE_ALL != 0 {
                self.memory.set_page_all(accessor, *page)
            } else {
                self.memory.set_page(accessor, *segment, *page)
            };
            // Both accessors switch to the same segment/page, so a
            // failure here means nothing was switched at all.
            if let Err(e) = result {
                return page_error(e);
            }
        }
        vec![PID_RES]
    }

    /// GET_CAL_PAGE parameters: access mode (exactly one of the ECU
    /// or XCP bit), logical segment number. Responds with RES, two
    /// reserved bytes, and the logical page number.
    fn get_cal_page(&self, params: &[u8]) -> Vec<u8> {
        let Some([mode, segment]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        let accessor = match *mode {
            MODE_ECU => Accessor::Ecu,
            MODE_XCP => Accessor::Xcp,
            _ => return error(err::MODE_NOT_VALID),
        };
        match self.memory.get_page(accessor, *segment) {
            Ok(page) => vec![PID_RES, 0x00, 0x00, page],
            Err(e) => page_error(e),
        }
    }

    /// GET_PAG_PROCESSOR_INFO: responds with MAX_SEGMENT (the number
    /// of declared segments) and PAG_PROPERTIES (bit 0 =
    /// FREEZE_SUPPORTED — not supported, so 0).
    fn get_pag_processor_info(&self) -> Vec<u8> {
        vec![PID_RES, self.memory.segment_count(), 0x00]
    }

    /// GET_SEGMENT_INFO parameters: mode, logical segment number,
    /// SEGMENT_INFO selector, mapping index. Mode 0 answers basic
    /// address info (selector 0 = address, 1 = length), mode 1 the
    /// standard info (MAX_PAGES, ADDRESS_EXTENSION 0, MAX_MAPPING 0,
    /// no compression/encryption). Mode 2 (address mapping) and
    /// beyond are answered ERR_OUT_OF_RANGE: with MAX_MAPPING = 0 no
    /// mapping exists to describe.
    fn get_segment_info(&self, params: &[u8]) -> Vec<u8> {
        let Some([mode, segment, info, _mapping]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        let Some(seg) = self.memory.segment_info(*segment) else {
            return error(err::SEGMENT_NOT_VALID);
        };
        match (mode, info) {
            (0, 0) | (0, 1) => {
                let value = if *info == 0 { seg.base } else { seg.length };
                let [b0, b1, b2, b3] = value.to_le_bytes();
                vec![PID_RES, 0x00, 0x00, 0x00, b0, b1, b2, b3]
            }
            (1, _) => vec![PID_RES, seg.pages, 0x00, 0x00, 0x00, 0x00],
            _ => error(err::OUT_OF_RANGE),
        }
    }

    /// COPY_CAL_PAGE parameters: source logical segment number,
    /// source logical page number, destination segment number,
    /// destination page number.
    fn copy_cal_page(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([src_seg, src_page, dst_seg, dst_page]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        match self
            .memory
            .copy_page(*src_seg, *src_page, *dst_seg, *dst_page)
        {
            Ok(()) => vec![PID_RES],
            Err(e) => page_error(e),
        }
    }

    /// GET_DAQ_CLOCK: three reserved bytes, then the receive
    /// timestamp (u32 LE) — the last vECU-supplied simulation time in
    /// microseconds, 0 before any arrived (REQ_0008: never a host
    /// clock).
    fn get_daq_clock(&self) -> Vec<u8> {
        let [t0, t1, t2, t3] = self.sim_time.to_le_bytes();
        vec![PID_RES, 0x00, 0x00, 0x00, t0, t1, t2, t3]
    }

    /// FREE_DAQ: drops the dynamic DAQ configuration (always allowed;
    /// restarts the strict allocation sequence).
    fn free_daq(&mut self) -> Vec<u8> {
        self.daq.free();
        vec![PID_RES]
    }

    /// ALLOC_DAQ parameters: reserved, DAQ_COUNT (u16 LE).
    fn alloc_daq(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([_, c0, c1]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        daq_result(self.daq.alloc_daq(u16::from_le_bytes([*c0, *c1])))
    }

    /// ALLOC_ODT parameters: reserved, DAQ list number (u16 LE),
    /// ODT_COUNT.
    fn alloc_odt(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([_, d0, d1, count]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        daq_result(self.daq.alloc_odt(u16::from_le_bytes([*d0, *d1]), *count))
    }

    /// ALLOC_ODT_ENTRY parameters: reserved, DAQ list number (u16
    /// LE), ODT number, ODT_ENTRIES_COUNT.
    fn alloc_odt_entry(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([_, d0, d1, odt, count]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        daq_result(
            self.daq
                .alloc_odt_entry(u16::from_le_bytes([*d0, *d1]), *odt, *count),
        )
    }

    /// SET_DAQ_PTR parameters: reserved, DAQ list number (u16 LE),
    /// ODT number, ODT entry number.
    fn set_daq_ptr(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([_, d0, d1, odt, entry]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        daq_result(
            self.daq
                .set_ptr(u16::from_le_bytes([*d0, *d1]), *odt, *entry),
        )
    }

    /// WRITE_DAQ parameters: BIT_OFFSET (0xFF = no bit-wise element;
    /// bit-wise DAQ is not supported), element size, address
    /// extension (must be 0), address (u32 LE). The address is
    /// validated against the memory bounds here, so sampling at
    /// trigger time can never leave backed memory.
    fn write_daq(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([bit_offset, size, ext, a0, a1, a2, a3]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        if *bit_offset != 0xFF || *ext != 0 || *size == 0 || u16::from(*size) > MAX_DTO - 1 {
            return error(err::OUT_OF_RANGE);
        }
        let addr = u32::from_le_bytes([*a0, *a1, *a2, *a3]);
        // Bounds probe: the segment layout is fixed and identical
        // across pages, so a readable address stays readable.
        let mut probe = vec![0u8; usize::from(*size)];
        if self.memory.read(addr, &mut probe).is_err() {
            return error(err::OUT_OF_RANGE);
        }
        daq_result(self.daq.write_entry(addr, *size))
    }

    /// SET_DAQ_LIST_MODE parameters: mode byte, DAQ list number (u16
    /// LE), event channel number (u16 LE), prescaler (≥ 1), priority.
    /// Mode bit 0x10 = TIMESTAMP. Direction bit 0x02 (STIM) and
    /// PID_OFF bit 0x20 are rejected as out of range: neither
    /// resource is advertised.
    fn set_daq_list_mode(&mut self, params: &[u8]) -> Vec<u8> {
        /// DIRECTION (1 = STIM).
        const MODE_STIM: u8 = 0x02;
        /// Timestamped transfer.
        const MODE_TIMESTAMP: u8 = 0x10;
        /// Identification field off — impossible with absolute PIDs.
        const MODE_PID_OFF: u8 = 0x20;
        let Some([mode, d0, d1, e0, e1, prescaler, priority]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        if mode & (MODE_STIM | MODE_PID_OFF) != 0 || *prescaler == 0 {
            return error(err::OUT_OF_RANGE);
        }
        let event = u16::from_le_bytes([*e0, *e1]);
        if !self.events.iter().any(|e| e.id == event) {
            return error(err::OUT_OF_RANGE);
        }
        daq_result(self.daq.set_list_mode(
            u16::from_le_bytes([*d0, *d1]),
            event,
            mode & MODE_TIMESTAMP != 0,
            *prescaler,
            *priority,
        ))
    }

    /// GET_DAQ_LIST_MODE parameters: reserved, DAQ list number (u16
    /// LE). Responds with the mode byte, two reserved bytes, the
    /// assigned event channel (u16 LE), prescaler, and priority.
    fn get_daq_list_mode(&self, params: &[u8]) -> Vec<u8> {
        let Some([_, d0, d1]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        match self.daq.list(u16::from_le_bytes([*d0, *d1])) {
            Ok(list) => {
                let mode = if list.timestamped { 0x10 } else { 0x00 }
                    | if list.direction == crate::Direction::Stim {
                        0x02
                    } else {
                        0x00
                    };
                let [e0, e1] = list.event.unwrap_or(0).to_le_bytes();
                vec![
                    PID_RES,
                    mode,
                    0x00,
                    0x00,
                    e0,
                    e1,
                    list.prescaler,
                    list.priority,
                ]
            }
            Err(e) => daq_result(Err(e)),
        }
    }

    /// START_STOP_DAQ_LIST parameters: mode (0 = stop, 1 = start, 2 =
    /// select), DAQ list number (u16 LE). Responds with the list's
    /// FIRST_PID (absolute ODT numbering).
    fn start_stop_daq_list(&mut self, params: &[u8]) -> Vec<u8> {
        let Some([mode, d0, d1]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        match self
            .daq
            .start_stop_list(*mode, u16::from_le_bytes([*d0, *d1]))
        {
            Ok(first_pid) => vec![PID_RES, first_pid],
            Err(e) => daq_result(Err(e)),
        }
    }

    /// START_STOP_SYNCH parameters: mode (0 = stop all, 1 = start
    /// selected, 2 = stop selected, 3 = prepare for start selected).
    fn start_stop_synch(&mut self, params: &[u8]) -> Vec<u8> {
        let Some(&mode) = params.first() else {
            return error(err::CMD_SYNTAX);
        };
        daq_result(self.daq.synch(mode))
    }

    /// GET_DAQ_PROCESSOR_INFO: DAQ_PROPERTIES (dynamic configuration,
    /// prescaler supported, timestamps supported), MAX_DAQ 0 (dynamic
    /// only, no predefined lists), MAX_EVENT_CHANNEL (the declared
    /// count), MIN_DAQ 0, and DAQ_KEY_BYTE 0x00: Identification field
    /// type = absolute ODT number, no optimisations.
    fn get_daq_processor_info(&self) -> Vec<u8> {
        /// Dynamic DAQ configuration (bit 0), PRESCALER_SUPPORTED
        /// (bit 1), TIMESTAMP_SUPPORTED (bit 4).
        const DAQ_PROPERTIES: u8 = 0x01 | 0x02 | 0x10;
        // Event ids are u16 and unique; saturate into the field.
        let count = u16::try_from(self.events.len()).unwrap_or(u16::MAX);
        let [e0, e1] = count.to_le_bytes();
        vec![PID_RES, DAQ_PROPERTIES, 0x00, 0x00, e0, e1, 0x00, 0x00]
    }

    /// GET_DAQ_EVENT_INFO parameters: reserved, event channel number
    /// (u16 LE). Responds with DAQ_EVENT_PROPERTIES (DAQ direction
    /// only; consistency = event channel, because trigger_event
    /// samples the whole event as one snapshot), MAX_DAQ_LIST 0xFF
    /// (no per-event limit), EVENT_CHANNEL_NAME_LENGTH 0 (names are
    /// served via the A2L, not via MTA upload), TIME_CYCLE/TIME_UNIT
    /// 0 (not declared cyclic), PRIORITY 0.
    fn get_daq_event_info(&self, params: &[u8]) -> Vec<u8> {
        /// DAQ direction (bit 2) + consistency event channel (bit 7).
        const DAQ_EVENT_PROPERTIES: u8 = 0x04 | 0x80;
        let Some([_, e0, e1]) = params.first_chunk() else {
            return error(err::CMD_SYNTAX);
        };
        let event = u16::from_le_bytes([*e0, *e1]);
        if !self.events.iter().any(|e| e.id == event) {
            return error(err::OUT_OF_RANGE);
        }
        vec![PID_RES, DAQ_EVENT_PROPERTIES, 0xFF, 0x00, 0x00, 0x00, 0x00]
    }

    /// Reads through the XCP-side view **with read-your-writes**: the
    /// page bytes first, then the pending queue overlaid in FIFO
    /// order (later writes win), so a master that verifies its
    /// DOWNLOAD with an UPLOAD sees the acknowledged bytes before the
    /// vECU's sync point applied them.
    fn xcp_read(&self, addr: u32, buf: &mut [u8]) -> Result<(), OutOfRange> {
        self.memory.read(addr, buf)?;
        for w in &self.pending {
            // A pending write is only visible while the XCP view still
            // resolves its range to the page it was pinned to — after
            // a page switch the master reads the other page, pristine.
            if self.memory.resolve_write(w.addr, w.data.len()) == Ok(w.target) {
                overlay(addr, buf, w.addr, &w.data);
            }
        }
        Ok(())
    }

    /// Builds `RES + n data bytes` read at `addr`, or the ERR packet
    /// if `n` overflows MAX_CTO or the read leaves the memory region.
    fn read_response(&self, addr: u32, n: u8) -> Result<Vec<u8>, Vec<u8>> {
        if usize::from(n) > usize::from(MAX_CTO) - 1 {
            return Err(error(err::OUT_OF_RANGE));
        }
        let mut resp = vec![0u8; 1 + usize::from(n)];
        resp[0] = PID_RES;
        match self.xcp_read(addr, &mut resp[1..]) {
            Ok(()) => Ok(resp),
            Err(_) => Err(error(err::OUT_OF_RANGE)),
        }
    }

    /// Validates a write of `data` at `addr` — full addressing and
    /// page-permission checks, exactly the error responses an
    /// immediate write would produce — and **queues** it for the next
    /// vECU sync point instead of applying it (REQ_0006). The RES
    /// acknowledgment is per protocol; ADR_0005 knowingly accepts
    /// acknowledged-but-not-yet-applied.
    fn write_response(&mut self, addr: u32, data: &[u8]) -> Result<Vec<u8>, Vec<u8>> {
        let target = match self.memory.resolve_write(addr, data.len()) {
            Ok(target) => target,
            Err(WriteError::OutOfRange) => return Err(error(err::OUT_OF_RANGE)),
            Err(WriteError::WriteProtected) => return Err(error(err::WRITE_PROTECTED)),
        };
        if !data.is_empty() {
            if self.pending.len() >= PENDING_WRITE_CAPACITY {
                return Err(error(err::MEMORY_OVERFLOW));
            }
            self.pending.push(PendingWrite {
                addr,
                data: data.to_vec(),
                target,
            });
        }
        Ok(vec![PID_RES])
    }
}

fn error(code: u8) -> Vec<u8> {
    vec![PID_ERR, code]
}

/// Copies the intersection of a pending write (`w_addr`, `w_data`)
/// onto a read buffer (`addr`, `buf`).
fn overlay(addr: u32, buf: &mut [u8], w_addr: u32, w_data: &[u8]) {
    // Work in u64 so ranges near the top of the address space can't
    // overflow.
    let (r_start, r_end) = (u64::from(addr), u64::from(addr) + buf.len() as u64);
    let (w_start, w_end) = (u64::from(w_addr), u64::from(w_addr) + w_data.len() as u64);
    let start = r_start.max(w_start);
    let end = r_end.min(w_end);
    if start >= end {
        return;
    }
    buf[(start - r_start) as usize..(end - r_start) as usize]
        .copy_from_slice(&w_data[(start - w_start) as usize..(end - w_start) as usize]);
}

/// GET_DAQ_RESOLUTION_INFO: ODT entry granularity 1 byte and
/// MAX_ODT_ENTRY_SIZE 7 (MAX_DTO minus the PID byte) for DAQ; STIM
/// is not served (granularity 1, size 0). TIMESTAMP_MODE 0x34: 4-byte
/// timestamp, unit 1 microsecond, not fixed (lists opt in via
/// SET_DAQ_LIST_MODE); TIMESTAMP_TICKS 1 — one tick per microsecond,
/// matching the u32 sim time of trigger_event and GET_DAQ_CLOCK.
fn get_daq_resolution_info() -> Vec<u8> {
    /// 4-byte timestamp size (bits 0..2) | unit 1us (3) << 4.
    const TIMESTAMP_MODE: u8 = 0x04 | (3 << 4);
    let max_entry = (MAX_DTO - 1) as u8;
    vec![
        PID_RES,
        0x01,
        max_entry,
        0x01,
        0x00,
        TIMESTAMP_MODE,
        0x01,
        0x00,
    ]
}

/// The RES packet for a successful DAQ configuration command, or the
/// ERR packet for a failed one.
fn daq_result(result: Result<(), DaqError>) -> Vec<u8> {
    match result {
        Ok(()) => vec![PID_RES],
        Err(DaqError::Sequence) => error(err::SEQUENCE),
        Err(DaqError::OutOfRange) => error(err::OUT_OF_RANGE),
        Err(DaqError::MemoryOverflow) => error(err::MEMORY_OVERFLOW),
    }
}

/// The ERR packet for a failed calibration page operation.
fn page_error(e: PageError) -> Vec<u8> {
    error(match e {
        PageError::SegmentNotValid => err::SEGMENT_NOT_VALID,
        PageError::PageNotValid => err::PAGE_NOT_VALID,
        PageError::WriteProtected => err::WRITE_PROTECTED,
    })
}
