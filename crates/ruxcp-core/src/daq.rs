//! The DAQ engine data model (ADR_0005, ADR_0008): event channels
//! declared by the vECU, dynamically allocated DAQ lists, and the
//! DTO queue filled by [`crate::Slave::trigger_event`] on the sim
//! thread.
//!
//! Sim time is a `u32` in **microseconds**, supplied by the vECU —
//! never a host clock (ADR_0002): it stamps timestamped DTOs and is
//! reported by GET_DAQ_CLOCK.

/// One DAQ event channel, declared by the vECU at slave construction.
/// Only declared events may be assigned to DAQ lists and triggered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventChannel {
    /// The event channel number the master and the vECU refer to.
    pub id: u16,
    /// Human-readable name (EVENT_CHANNEL_NAME in the A2L later).
    pub name: String,
}

impl EventChannel {
    /// Declares an event channel.
    pub fn new(id: u16, name: impl Into<String>) -> Self {
        Self {
            id,
            name: name.into(),
        }
    }
}

/// Transfer direction of a DAQ list. The data model carries this so
/// STIM can land later without reshaping it (ISSUE_0005), but only
/// [`Direction::Daq`] is accepted — STIM is not advertised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Direction {
    /// Slave → master (measurement).
    #[default]
    Daq,
    /// Master → slave (stimulation) — carried, never accepted yet.
    Stim,
}

/// Upper bound of the DTO queue in packets. When an event's DTOs
/// would push the queue past this, the **whole event** is dropped
/// (no partial samples) and counted in
/// [`crate::Slave::daq_overflow_events`].
pub const DAQ_QUEUE_CAPACITY: usize = 1024;

/// Ceiling for ALLOC_DAQ: more lists than ODT PIDs could ever serve.
pub(crate) const MAX_DAQ_LISTS: u16 = 252;
/// Ceiling for the sum of all ODTs: absolute PIDs are one byte and
/// 0xFC..=0xFF are reserved for RES/ERR/EV/SERV, leaving 0x00..=0xFB.
pub(crate) const MAX_TOTAL_ODTS: usize = 252;
/// Ceiling for ALLOC_ODT_ENTRY: with MAX_DTO = 8 an ODT carries at
/// most 7 payload bytes, and a written entry is at least one byte.
pub(crate) const MAX_ODT_ENTRIES: usize = 7;

/// One DAQ element: `size` bytes at virtual address `addr`. Freshly
/// allocated entries have size 0 (skipped) until WRITE_DAQ fills them.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct OdtEntry {
    pub(crate) addr: u32,
    pub(crate) size: u8,
}

/// One object descriptor table: the entries sampled into one DTO.
#[derive(Debug, Clone, Default)]
pub(crate) struct Odt {
    pub(crate) entries: Vec<OdtEntry>,
}

/// One dynamically allocated DAQ list and its transfer mode.
#[derive(Debug, Clone)]
pub(crate) struct DaqList {
    pub(crate) odts: Vec<Odt>,
    pub(crate) direction: Direction,
    /// SET_DAQ_LIST_MODE assigned event channel; `None` until set.
    pub(crate) event: Option<u16>,
    pub(crate) timestamped: bool,
    pub(crate) prescaler: u8,
    pub(crate) priority: u8,
    pub(crate) running: bool,
    pub(crate) selected: bool,
    /// Triggers seen since the list last sampled (prescaler counter).
    pub(crate) triggers_seen: u8,
}

impl Default for DaqList {
    fn default() -> Self {
        Self {
            odts: Vec::new(),
            direction: Direction::default(),
            event: None,
            timestamped: false,
            prescaler: 1,
            priority: 0,
            running: false,
            selected: false,
            triggers_seen: 0,
        }
    }
}

/// A DAQ configuration command failed; the command handlers map the
/// variants to XCP error codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DaqError {
    /// The strict allocation sequence was violated (`ERR_SEQUENCE`).
    Sequence,
    /// A referenced list/ODT/entry/event does not exist
    /// (`ERR_OUT_OF_RANGE`).
    OutOfRange,
    /// The requested allocation exceeds the slave's limits
    /// (`ERR_MEMORY_OVERFLOW`); the configuration is invalid until
    /// the next FREE_DAQ.
    MemoryOverflow,
}

/// Where the master is in the strict dynamic allocation sequence
/// FREE_DAQ → ALLOC_DAQ → ALLOC_ODT* → ALLOC_ODT_ENTRY* (ADR_0008).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum AllocState {
    /// Nothing allocated / configuration invalidated: only FREE_DAQ
    /// is accepted.
    #[default]
    Undefined,
    Freed,
    DaqsAllocated,
    OdtsAllocated,
    EntriesAllocated,
}

/// The DAQ processor: allocation state and the allocated lists.
#[derive(Debug, Default)]
pub(crate) struct DaqEngine {
    state: AllocState,
    pub(crate) lists: Vec<DaqList>,
    /// The SET_DAQ_PTR target of the next WRITE_DAQ: (list, ODT,
    /// entry); auto-incremented over the entries by WRITE_DAQ.
    ptr: Option<(u16, u8, u8)>,
    /// Sampled DTO packets awaiting transport pickup, FIFO.
    pub(crate) dtos: std::collections::VecDeque<Vec<u8>>,
    /// Events whose DTOs were dropped because the queue was full.
    pub(crate) overflow_events: u64,
}

impl DaqEngine {
    /// FREE_DAQ: drops the whole configuration; always allowed.
    /// Queued DTOs belong to the dropped configuration, so they are
    /// discarded with it.
    pub(crate) fn free(&mut self) {
        self.lists.clear();
        self.ptr = None;
        self.dtos.clear();
        self.state = AllocState::Freed;
    }

    /// Samples every running DAQ list assigned to `event` — in one
    /// pass, on the caller's (sim) thread, so all values form one
    /// consistent snapshot (REQ_0005) — and enqueues the resulting
    /// DTO packets: absolute-PID byte, the u32 LE `sim_time` in ODT0
    /// of timestamped lists, then the entry bytes read through the
    /// ECU-side view of `memory`.
    pub(crate) fn sample_event<M: crate::Memory>(&mut self, event: u16, sim_time: u32, memory: &M) {
        let mut packets: Vec<Vec<u8>> = Vec::new();
        let mut next_first_pid = 0u8;
        for list in &mut self.lists {
            let first_pid = next_first_pid;
            next_first_pid = next_first_pid.wrapping_add(list.odts.len() as u8);
            if !list.running || list.event != Some(event) {
                continue;
            }
            list.triggers_seen += 1;
            if list.triggers_seen < list.prescaler {
                continue;
            }
            list.triggers_seen = 0;
            for (k, odt) in list.odts.iter().enumerate() {
                let mut pkt = Vec::with_capacity(usize::from(crate::slave::MAX_DTO));
                pkt.push(first_pid + k as u8);
                if k == 0 && list.timestamped {
                    pkt.extend_from_slice(&sim_time.to_le_bytes());
                }
                for entry in odt.entries.iter().filter(|e| e.size > 0) {
                    let start = pkt.len();
                    pkt.resize(start + usize::from(entry.size), 0);
                    // Entry addresses were validated at WRITE_DAQ and
                    // the segment layout is immutable, so this cannot
                    // fail; zero bytes would keep the packet shape if
                    // it ever did.
                    let _ = memory.ecu_read(entry.addr, &mut pkt[start..]);
                }
                packets.push(pkt);
            }
        }
        if packets.is_empty() {
            return;
        }
        if self.dtos.len() + packets.len() > DAQ_QUEUE_CAPACITY {
            // All-or-nothing per event: a partially transferred event
            // would masquerade as a consistent snapshot.
            self.overflow_events += 1;
            return;
        }
        self.dtos.extend(packets);
    }

    /// SET_DAQ_PTR: points the next WRITE_DAQ at one allocated entry.
    pub(crate) fn set_ptr(&mut self, daq: u16, odt: u8, entry: u8) -> Result<(), DaqError> {
        let exists = self
            .lists
            .get(usize::from(daq))
            .and_then(|l| l.odts.get(usize::from(odt)))
            .is_some_and(|o| usize::from(entry) < o.entries.len());
        if !exists {
            return Err(DaqError::OutOfRange);
        }
        self.ptr = Some((daq, odt, entry));
        Ok(())
    }

    /// WRITE_DAQ (the engine half): fills the entry under the DAQ
    /// pointer and advances the pointer to the next entry. Without a
    /// preceding SET_DAQ_PTR this is out of sequence; past the last
    /// entry of the ODT it is out of range.
    pub(crate) fn write_entry(&mut self, addr: u32, size: u8) -> Result<(), DaqError> {
        let (daq, odt, entry) = self.ptr.ok_or(DaqError::Sequence)?;
        let slot = self
            .lists
            .get_mut(usize::from(daq))
            .and_then(|l| l.odts.get_mut(usize::from(odt)))
            .and_then(|o| o.entries.get_mut(usize::from(entry)))
            .ok_or(DaqError::OutOfRange)?;
        *slot = OdtEntry { addr, size };
        self.ptr = Some((daq, odt, entry.wrapping_add(1)));
        Ok(())
    }

    /// ALLOC_DAQ: allocates `count` empty DAQ lists.
    pub(crate) fn alloc_daq(&mut self, count: u16) -> Result<(), DaqError> {
        if self.state != AllocState::Freed {
            return Err(DaqError::Sequence);
        }
        if count > MAX_DAQ_LISTS {
            return Err(self.overflow());
        }
        self.lists = vec![DaqList::default(); usize::from(count)];
        self.ptr = None;
        self.state = AllocState::DaqsAllocated;
        Ok(())
    }

    /// ALLOC_ODT: appends `count` empty ODTs to list `daq`.
    pub(crate) fn alloc_odt(&mut self, daq: u16, count: u8) -> Result<(), DaqError> {
        if !matches!(
            self.state,
            AllocState::DaqsAllocated | AllocState::OdtsAllocated
        ) {
            return Err(DaqError::Sequence);
        }
        let total: usize = self.lists.iter().map(|l| l.odts.len()).sum();
        let list = self
            .lists
            .get_mut(usize::from(daq))
            .ok_or(DaqError::OutOfRange)?;
        if total + usize::from(count) > MAX_TOTAL_ODTS {
            return Err(self.overflow());
        }
        list.odts
            .extend(core::iter::repeat_n(Odt::default(), usize::from(count)));
        self.state = AllocState::OdtsAllocated;
        Ok(())
    }

    /// ALLOC_ODT_ENTRY: appends `count` blank entries to ODT `odt` of
    /// list `daq`.
    pub(crate) fn alloc_odt_entry(&mut self, daq: u16, odt: u8, count: u8) -> Result<(), DaqError> {
        if !matches!(
            self.state,
            AllocState::OdtsAllocated | AllocState::EntriesAllocated
        ) {
            return Err(DaqError::Sequence);
        }
        let odt = self
            .lists
            .get_mut(usize::from(daq))
            .and_then(|l| l.odts.get_mut(usize::from(odt)))
            .ok_or(DaqError::OutOfRange)?;
        if odt.entries.len() + usize::from(count) > MAX_ODT_ENTRIES {
            return Err(self.overflow());
        }
        odt.entries.extend(core::iter::repeat_n(
            OdtEntry::default(),
            usize::from(count),
        ));
        self.state = AllocState::EntriesAllocated;
        Ok(())
    }

    /// SET_DAQ_LIST_MODE (the engine half): records the transfer mode
    /// of one list. Direction is always [`Direction::Daq`] — the
    /// handler rejects STIM before it gets here.
    pub(crate) fn set_list_mode(
        &mut self,
        daq: u16,
        event: u16,
        timestamped: bool,
        prescaler: u8,
        priority: u8,
    ) -> Result<(), DaqError> {
        let list = self
            .lists
            .get_mut(usize::from(daq))
            .ok_or(DaqError::OutOfRange)?;
        list.direction = Direction::Daq;
        list.event = Some(event);
        list.timestamped = timestamped;
        list.prescaler = prescaler;
        list.priority = priority;
        Ok(())
    }

    /// The list with number `daq` (GET_DAQ_LIST_MODE).
    pub(crate) fn list(&self, daq: u16) -> Result<&DaqList, DaqError> {
        self.lists.get(usize::from(daq)).ok_or(DaqError::OutOfRange)
    }

    /// The absolute PID of the first ODT of list `daq`: lists own
    /// consecutive PID ranges in list order (absolute ODT numbering).
    /// Total ODTs are capped at [`MAX_TOTAL_ODTS`], so this fits u8.
    fn first_pid(&self, daq: u16) -> u8 {
        self.lists[..usize::from(daq)]
            .iter()
            .map(|l| l.odts.len())
            .sum::<usize>() as u8
    }

    /// START_STOP_DAQ_LIST: mode 0 = stop, 1 = start, 2 = select for
    /// START_STOP_SYNCH. Answers the list's FIRST_PID.
    pub(crate) fn start_stop_list(&mut self, mode: u8, daq: u16) -> Result<u8, DaqError> {
        if usize::from(daq) >= self.lists.len() {
            return Err(DaqError::OutOfRange);
        }
        match mode {
            0 => self.lists[usize::from(daq)].running = false,
            1 => self.start(daq)?,
            2 => self.lists[usize::from(daq)].selected = true,
            _ => return Err(DaqError::OutOfRange),
        }
        Ok(self.first_pid(daq))
    }

    /// START_STOP_SYNCH: mode 0 = stop all, 1 = start selected, 2 =
    /// stop selected, 3 = prepare for start selected (nothing to
    /// precompute here).
    pub(crate) fn synch(&mut self, mode: u8) -> Result<(), DaqError> {
        match mode {
            0 => {
                for l in &mut self.lists {
                    l.running = false;
                    l.selected = false;
                }
            }
            1 => {
                // Validate every selected list first, so the whole
                // selection starts or nothing does.
                let selected: Vec<u16> = (0..self.lists.len() as u16)
                    .filter(|&d| self.lists[usize::from(d)].selected)
                    .collect();
                for &d in &selected {
                    self.validate_start(d)?;
                }
                for d in selected {
                    self.start(d)?;
                    self.lists[usize::from(d)].selected = false;
                }
            }
            2 => {
                for l in &mut self.lists {
                    if l.selected {
                        l.running = false;
                        l.selected = false;
                    }
                }
            }
            3 => {}
            _ => return Err(DaqError::OutOfRange),
        }
        Ok(())
    }

    /// Whether starting list `daq` is legal: its mode must have been
    /// set (else the configuration sequence is incomplete —
    /// ERR_SEQUENCE) and every DTO it produces must fit MAX_DTO
    /// (checked here because entry sizes and the timestamp flag only
    /// meet once configuration is complete).
    fn validate_start(&self, daq: u16) -> Result<(), DaqError> {
        let list = &self.lists[usize::from(daq)];
        if list.event.is_none() {
            return Err(DaqError::Sequence);
        }
        for (k, odt) in list.odts.iter().enumerate() {
            let payload: usize = odt.entries.iter().map(|e| usize::from(e.size)).sum();
            let header = 1 + if k == 0 && list.timestamped { 4 } else { 0 };
            if header + payload > usize::from(crate::slave::MAX_DTO) {
                return Err(DaqError::OutOfRange);
            }
        }
        Ok(())
    }

    fn start(&mut self, daq: u16) -> Result<(), DaqError> {
        self.validate_start(daq)?;
        let list = &mut self.lists[usize::from(daq)];
        list.running = true;
        list.triggers_seen = 0;
        Ok(())
    }

    /// Whether any DAQ list is currently running (GET_STATUS's
    /// DAQ_RUNNING session bit).
    pub(crate) fn any_running(&self) -> bool {
        self.lists.iter().any(|l| l.running)
    }

    /// Stops measurement without touching the allocated configuration
    /// (DISCONNECT): every list stops, queued DTOs are discarded.
    pub(crate) fn stop_all(&mut self) {
        for l in &mut self.lists {
            l.running = false;
            l.selected = false;
        }
        self.dtos.clear();
    }

    /// Invalidates the configuration (spec: after ERR_MEMORY_OVERFLOW
    /// the whole DAQ configuration is invalid until FREE_DAQ).
    fn overflow(&mut self) -> DaqError {
        self.lists.clear();
        self.ptr = None;
        self.dtos.clear();
        self.state = AllocState::Undefined;
        DaqError::MemoryOverflow
    }
}

/// [`crate::Slave::trigger_event`] was called with an event channel
/// number the vECU never declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownEvent(pub u16);

impl core::fmt::Display for UnknownEvent {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "event channel {} was never declared", self.0)
    }
}

impl core::error::Error for UnknownEvent {}
