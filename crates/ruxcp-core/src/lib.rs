//! Sans-io XCP slave protocol core.
//!
//! Pure state machine per ADR_0002: feed incoming CMD packets in as
//! bytes, get response packets back as bytes. No I/O, no clocks, no
//! async — transports drive this from the outside.
