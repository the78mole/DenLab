//! Program `denlab-core`.
//!
//! - `denlab-core --version` reports version and platform as JSON.
//!
//! @relation(ARCH-001, ARCH-002, scope=file)

use denlab_core::{version_json, VERSION};
use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("--version") | Some("-V") => {
            println!("{}", version_json());
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("denlab-core {VERSION}");
            eprintln!("Usage: denlab-core --version");
            ExitCode::from(2)
        }
    }
}
