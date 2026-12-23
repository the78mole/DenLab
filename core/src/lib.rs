//! Core of DenLab.
//!
//! The core runs on hardware close to the device under test and the
//! instruments. So far it only reports its version.
//!
//! @relation(ARCH-001, scope=file)

/// Version of the core, set at build time (see `build.rs`).
pub const VERSION: &str = env!("DENLAB_CORE_VERSION");

/// Name, version and platform of the core as JSON.
///
/// @relation(ARCH-005, scope=function)
pub fn version_json() -> String {
    format!(
        "{{\"name\":\"denlab-core\",\"version\":\"{}\",\"os\":\"{}\",\"arch\":\"{}\"}}",
        VERSION,
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}
