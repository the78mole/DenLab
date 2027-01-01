//! Core of DenLab: the service, the drivers it contains and the command line.
//!
//! The core runs on hardware close to the device under test and the
//! instruments.
//!
//! @relation(ARCH-001, scope=file)

pub mod api;
pub mod capture;
pub mod cli;
mod discharge;
pub mod driver;
pub mod held;
mod messages;
pub mod mock;
pub mod mock_scope;
pub mod player;
pub mod ratings;
pub mod recording;
pub mod report;
pub mod service;
pub mod session;
pub mod setup;
pub mod signal;
pub mod sync;
mod test_capture;
pub mod test_file;
pub mod test_store;
pub mod units;
pub mod web;

/// Messages between the service and a driver, generated from
/// `proto/denlab/driver/v1/driver.proto`.
#[allow(clippy::all)]
pub mod protocol {
    include!(concat!(env!("OUT_DIR"), "/denlab.driver.v1.rs"));

    /// Version of the protocol. It changes when service and driver would no
    /// longer understand each other.
    ///
    /// @relation(ARCH-012, scope=line)
    pub const VERSION: u32 = 1;

    /// Version of a driver whose outputs have names. The service understands
    /// all of them, and a service that only knows the first one rejects the driver.
    ///
    /// @relation(ARCH-012, INS-017, scope=line)
    pub const VERSION_OUTPUTS: u32 = 2;

    /// Version of a driver with outputs that DenLab cannot switch, with or
    /// without names. An older service would wait for them to go off.
    ///
    /// @relation(ARCH-012, SAF-018, scope=line)
    pub const VERSION_SWITCHING: u32 = 3;

    /// Version of a driver with outputs that only switch together. An older
    /// service would switch on one of them without checking the others.
    ///
    /// @relation(ARCH-012, SAF-017, scope=line)
    pub const VERSION_TOGETHER: u32 = 4;

    /// Version of a driver for an instrument with several functions. An older
    /// service would not know their classes.
    ///
    /// @relation(ARCH-012, INS-028, scope=line)
    pub const VERSION_FUNCTIONS: u32 = 5;
}

/// Version of the core, set at build time (see `build.rs`).
pub const VERSION: &str = env!("DENLAB_CORE_VERSION");

/// Name, version and platform of the core as JSON.
///
/// @relation(ARCH-005, scope=function)
pub fn version_json() -> String {
    format!(
        "{{\"name\":\"denlab\",\"version\":\"{}\",\"os\":\"{}\",\"arch\":\"{}\"}}",
        VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}
