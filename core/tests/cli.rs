//! Starts the program `denlab-core` the way a user does.

use std::process::Command;

fn core() -> Command {
    Command::new(env!("CARGO_BIN_EXE_denlab-core"))
}

/// @relation(ARCH-005, scope=function)
#[test]
fn version_is_json_with_platform() {
    let output = core().arg("--version").output().unwrap();
    assert!(output.status.success());
    let info: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(info["name"], "denlab-core");
    assert_eq!(info["version"], denlab_core::VERSION);
    assert_eq!(info["os"], std::env::consts::OS);
    assert_eq!(info["arch"], std::env::consts::ARCH);
}

#[test]
fn without_argument_exits_with_error() {
    let output = core().output().unwrap();
    assert_eq!(output.status.code(), Some(2));
}
