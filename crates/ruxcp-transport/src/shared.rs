//! The shared slave handle bridging the vECU's sim thread and the
//! transport task (ADR_0005 lives here, outside the sans-io core).
//!
//! Locking shape: one `std::sync::Mutex` around the whole [`Slave`].
//! The sim thread holds it for the duration of one `trigger_event`
//! (sampling included), the transport for one command or one queue
//! drain — so `handle_command` and `trigger_event` never interleave
//! and every event samples a consistent snapshot (REQ_0005). Both
//! critical sections are short and never held across `.await`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ruxcp_core::{Memory, Slave, UnknownEvent};
use tokio::sync::Notify;

struct Inner<M: Memory> {
    slave: Mutex<Slave<M>>,
    /// Signalled by [`SharedSlave::trigger_event`] so the transport
    /// task wakes up and drains the DTO queue.
    dto_ready: Notify,
}

/// A cheap, cloneable handle to one [`Slave`] shared between the
/// vECU's sim loop and a transport server: the vECU calls
/// [`trigger_event`](Self::trigger_event) from its thread while the
/// transport serves the socket from the clone it was given.
pub struct SharedSlave<M: Memory> {
    inner: Arc<Inner<M>>,
}

impl<M: Memory> Clone for SharedSlave<M> {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<M: Memory> From<Slave<M>> for SharedSlave<M> {
    fn from(slave: Slave<M>) -> Self {
        Self::new(slave)
    }
}

impl<M: Memory> SharedSlave<M> {
    /// Wraps a slave for sharing.
    pub fn new(slave: Slave<M>) -> Self {
        Self {
            inner: Arc::new(Inner {
                slave: Mutex::new(slave),
                dto_ready: Notify::new(),
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Slave<M>> {
        // A poisoned lock only means another thread panicked while
        // holding it; the slave state itself is never left torn by a
        // panic mid-command, so serving on is safer than poisoning
        // every future caller.
        self.inner
            .slave
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// [`Slave::trigger_event`] under the lock, then wakes the
    /// transport task to drain the sampled DTOs. Call this from the
    /// vECU's sim loop; it blocks only for the sampling itself.
    pub fn trigger_event(&self, event: u16, sim_time: u32) -> Result<(), UnknownEvent> {
        self.lock().trigger_event(event, sim_time)?;
        self.inner.dto_ready.notify_one();
        Ok(())
    }

    /// [`Slave::set_sim_time`] under the lock.
    pub fn set_sim_time(&self, sim_time: u32) {
        self.lock().set_sim_time(sim_time);
    }

    /// [`Slave::apply_pending_writes`] under the lock — the sync
    /// point for vECUs stepping without measurement (REQ_0006):
    /// queued XCP calibration writes land atomically with respect to
    /// everything else on this handle. Measuring vECUs get the same
    /// drain for free at the top of [`Self::trigger_event`].
    pub fn apply_pending_writes(&self) -> usize {
        self.lock().apply_pending_writes()
    }

    /// Runs `f` on the slave under the lock — the general-purpose
    /// access for the vECU side (e.g. mutating memory between
    /// triggers, or reading [`Slave::daq_overflow_events`]).
    pub fn with_slave<R>(&self, f: impl FnOnce(&mut Slave<M>) -> R) -> R {
        f(&mut self.lock())
    }

    /// Waits until a trigger queued DTOs (transport side).
    pub(crate) async fn dto_ready(&self) {
        self.inner.dto_ready.notified().await;
    }
}
