//! The transport-shared protocol drive: decoded XCP packets go into
//! the sans-io [`Slave`], framed response messages with a
//! free-running CTR come back out — and queued DTO packets drain
//! through the same CTR stream. Both the datagram and the stream
//! server delegate here, so only the socket handling differs.

use ruxcp_core::{Memory, cmd};

use crate::frame;
use crate::shared::SharedSlave;

/// Drives one shared sans-io slave on behalf of a transport.
pub(crate) struct Driver<M: Memory> {
    slave: SharedSlave<M>,
    ctr: u16,
}

impl<M: Memory> Driver<M> {
    pub(crate) fn new(slave: SharedSlave<M>) -> Self {
        Self { slave, ctr: 0 }
    }

    /// Handles one incoming XCP packet and returns the framed
    /// response message, or `None` where the protocol says not to
    /// respond (before CONNECT, a slave only answers CONNECT).
    pub(crate) fn handle_packet(&mut self, packet: &[u8]) -> Option<Vec<u8>> {
        let response = self.slave.with_slave(|s| s.handle_command(packet))?;
        Some(self.frame(&response))
    }

    /// Drains every queued DTO packet into framed messages; the CTR
    /// free-runs across responses and DTOs alike.
    pub(crate) fn drain_dtos(&mut self) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        self.slave.with_slave(|s| {
            while let Some(dto) = s.pop_dto() {
                packets.push(dto);
            }
        });
        packets.into_iter().map(|p| self.frame(&p)).collect()
    }

    /// Whether an XCP session is currently established.
    pub(crate) fn is_connected(&self) -> bool {
        self.slave.with_slave(|s| s.is_connected())
    }

    /// Ends a session the master abandoned without DISCONNECT (e.g.
    /// its socket closed), so the next master can CONNECT. The core
    /// has no transport-facing reset hook; feeding a DISCONNECT
    /// command keeps the session lifecycle in the state machine.
    pub(crate) fn reset_session(&mut self) {
        self.slave.with_slave(|s| {
            if s.is_connected() {
                s.handle_command(&[cmd::DISCONNECT]);
            }
        });
    }

    fn frame(&mut self, packet: &[u8]) -> Vec<u8> {
        let message = frame::encode(self.ctr, packet);
        self.ctr = self.ctr.wrapping_add(1);
        message
    }
}
