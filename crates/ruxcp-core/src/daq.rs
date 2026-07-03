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
