//! Generates the messages of the driver protocol and sets the version.
//!
//! The version comes from the environment variable `DENLAB_VERSION`. The build
//! workflow sets it to the version computed by paulhatch/semantic-version.
//! Without the variable, the version from `Cargo.toml` applies.
//!
//! Release builds contain the web UI, if `npm run build` has created it.

use std::fmt::Write;
use std::path::Path;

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
    if std::env::var("PROFILE")? == "release" {
        embed_web()?;
    }
    Ok(())
}

/// Writes a list of all files of the web UI with their content.
fn embed_web() -> Result<(), Box<dyn std::error::Error>> {
    let folder = Path::new(&std::env::var("CARGO_MANIFEST_DIR")?).join("../web/dist");
    println!("cargo:rerun-if-changed={}", folder.display());
    let mut list = String::from("&[\n");
    if folder.is_dir() {
        let folder = folder.canonicalize()?;
        let mut open = vec![folder.clone()];
        while let Some(current) = open.pop() {
            for entry in std::fs::read_dir(current)? {
                let path = entry?.path();
                if path.is_dir() {
                    open.push(path);
                    continue;
                }
                let name = path.strip_prefix(&folder)?.to_str().ok_or("not UTF-8")?;
                let name = name.replace('\\', "/");
                writeln!(list, "({name:?}, include_bytes!({path:?})),")?;
            }
        }
    } else {
        println!("cargo:warning=without web UI, run `npm run build` in web first");
    }
    list.push(']');
    let target = Path::new(&std::env::var("OUT_DIR")?).join("web.rs");
    std::fs::write(target, list)?;
    Ok(())
}
