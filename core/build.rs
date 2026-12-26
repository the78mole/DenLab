//! Generates the messages of the driver protocol and sets the version.
//!
//! The version comes from the environment variable `DENLAB_VERSION`. The build
//! workflow sets it to the version computed by paulhatch/semantic-version.
//! Without the variable, the version from `Cargo.toml` applies.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rerun-if-env-changed=DENLAB_VERSION");
    let version = std::env::var("DENLAB_VERSION")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| std::env::var("CARGO_PKG_VERSION").unwrap());
    println!("cargo:rustc-env=DENLAB_CORE_VERSION={}", version.trim());

    let schema = "../proto/denlab/driver/v1/driver.proto";
    println!("cargo:rerun-if-changed={schema}");
    prost_build::Config::new().compile_fds(protox::compile([schema], ["../proto"])?)?;
    Ok(())
}
