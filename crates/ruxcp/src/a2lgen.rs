//! The turnkey A2L generation (REQ_0009): maps a [`Registry`] plus
//! transport parameters into the plain [`ruxcp_a2l::A2l`] description
//! and emits it — the same declarations that built the slave, so the
//! file matches the served protocol by construction.

use ruxcp_core::{Conversion, PageAccess, Registry, Scalar};

/// Generation parameters the registry does not know: naming and
/// where the slave is served.
#[derive(Debug, Clone)]
pub struct A2lConfig {
    /// A2L PROJECT identifier.
    pub project: String,
    /// A2L MODULE identifier.
    pub module: String,
    /// IP address the transport blocks advertise.
    pub host: String,
    /// Port of the served [`crate::UdpServer`], if any.
    pub udp_port: Option<u16>,
    /// Port of the served [`crate::TcpServer`], if any.
    pub tcp_port: Option<u16>,
}

/// Generates the canonical A2L text for a registry served with the
/// given transport parameters. Segments are named `SEG_<number>`.
pub fn generate_a2l(registry: &Registry, config: &A2lConfig) -> String {
    let transport = |port: Option<u16>| {
        port.map(|port| ruxcp_a2l::TransportIp {
            address: config.host.clone(),
            port,
        })
    };
    ruxcp_a2l::A2l {
        project: config.project.clone(),
        module: config.module.clone(),
        segments: registry
            .segments()
            .iter()
            .map(|s| ruxcp_a2l::MemorySegment {
                name: format!("SEG_{}", s.number),
                number: s.number,
                address: s.base,
                length: s.length,
                pages: s
                    .pages
                    .iter()
                    .map(|p| ruxcp_a2l::Page {
                        writable: p.access == PageAccess::ReadWrite,
                    })
                    .collect(),
            })
            .collect(),
        events: registry
            .events()
            .iter()
            .map(|e| ruxcp_a2l::Event {
                id: e.id,
                name: e.name.clone(),
            })
            .collect(),
        measurements: registry
            .measurements()
            .iter()
            .map(|m| ruxcp_a2l::Measurement {
                name: m.name.clone(),
                datatype: datatype(m.scalar),
                address: m.address,
                unit: m.unit.clone(),
                lower_limit: m.lower_limit,
                upper_limit: m.upper_limit,
                conversion: conversion(m.conversion),
                events: m.events.clone(),
            })
            .collect(),
        characteristics: registry
            .characteristics()
            .iter()
            .map(|c| ruxcp_a2l::Characteristic {
                name: c.name.clone(),
                datatype: datatype(c.scalar),
                address: c.address,
                unit: c.unit.clone(),
                lower_limit: c.lower_limit,
                upper_limit: c.upper_limit,
                conversion: conversion(c.conversion),
            })
            .collect(),
        max_cto: ruxcp_core::MAX_CTO,
        max_dto: ruxcp_core::MAX_DTO,
        udp: transport(config.udp_port),
        tcp: transport(config.tcp_port),
    }
    .emit()
}

fn datatype(scalar: Scalar) -> ruxcp_a2l::DataType {
    match scalar {
        Scalar::U8 => ruxcp_a2l::DataType::Ubyte,
        Scalar::I8 => ruxcp_a2l::DataType::Sbyte,
        Scalar::U16 => ruxcp_a2l::DataType::Uword,
        Scalar::I16 => ruxcp_a2l::DataType::Sword,
        Scalar::U32 => ruxcp_a2l::DataType::Ulong,
        Scalar::I32 => ruxcp_a2l::DataType::Slong,
        Scalar::F32 => ruxcp_a2l::DataType::Float32Ieee,
        Scalar::F64 => ruxcp_a2l::DataType::Float64Ieee,
    }
}

fn conversion(c: Conversion) -> ruxcp_a2l::Conversion {
    match c {
        Conversion::Identity => ruxcp_a2l::Conversion::Identity,
        Conversion::Linear { factor, offset } => ruxcp_a2l::Conversion::Linear { factor, offset },
    }
}
