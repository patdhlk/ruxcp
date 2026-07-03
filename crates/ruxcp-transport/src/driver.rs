//! The transport-shared protocol drive: decoded XCP packets go into
//! the sans-io [`Slave`], framed response messages with a
//! free-running CTR come back out. Both the datagram and the stream
//! server delegate here, so only the socket handling differs.

use ruxcp_core::{Memory, Slave, cmd};

use crate::frame;

/// Drives one sans-io [`Slave`] on behalf of a transport.
pub(crate) struct Driver<M: Memory> {
    slave: Slave<M>,
    ctr: u16,
}

impl<M: Memory> Driver<M> {
    pub(crate) fn new(slave: Slave<M>) -> Self {
        Self { slave, ctr: 0 }
    }

    /// Handles one incoming XCP packet and returns the framed
    /// response message, or `None` where the protocol says not to
    /// respond (before CONNECT, a slave only answers CONNECT).
    pub(crate) fn handle_packet(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        let response = self.slave.handle_command(packet)?;
        let message = frame::encode(self.ctr, &response);
        self.ctr = self.ctr.wrapping_add(1);
        Some(message)
    }

    /// Whether an XCP session is currently established.
    pub(crate) fn is_connected(&self) -> bool {
        self.slave.is_connected()
    }

    /// Ends a session the master abandoned without DISCONNECT (e.g.
    /// its socket closed), so the next master can CONNECT. The core
    /// has no transport-facing reset hook; feeding a DISCONNECT
    /// command keeps the session lifecycle in the state machine.
    pub(crate) fn reset_session(&mut self) {
        if self.slave.is_connected() {
            self.slave.handle_command(&[cmd::DISCONNECT]);
        }
    }
}
