use crate::{Memory, PID_ERR, PID_RES, cmd, err};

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
    // TODO(slice 3): read via SET_MTA/UPLOAD; allow goes away then.
    #[allow(dead_code)]
    memory: M,
    connected: bool,
}

impl<M: Memory> Slave<M> {
    /// Creates a disconnected slave over the given memory.
    pub fn new(memory: M) -> Self {
        Self {
            memory,
            connected: false,
        }
    }

    /// Whether an XCP session is currently established.
    pub fn is_connected(&self) -> bool {
        self.connected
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
            0x00, // RESOURCE: no optional resources yet
            0x00, // COMM_MODE_BASIC: bit 0 clear => Intel (little-endian)
            MAX_CTO,
            max_dto_0,
            max_dto_1,
            PROTOCOL_LAYER_VERSION,
            TRANSPORT_LAYER_VERSION,
        ]
    }

    fn get_status(&self) -> Vec<u8> {
        vec![
            PID_RES, 0x00, // CURRENT_SESSION_STATUS: no store/clear requests, no DAQ
            0x00, // RESOURCE PROTECTION STATUS: nothing seed&key-protected
            0x00, // reserved
            0x00, // SESSION CONFIGURATION ID (u16 LE)
            0x00,
        ]
    }

    fn disconnect(&mut self) -> Vec<u8> {
        self.connected = false;
        vec![PID_RES]
    }
}

fn error(code: u8) -> Vec<u8> {
    vec![PID_ERR, code]
}
