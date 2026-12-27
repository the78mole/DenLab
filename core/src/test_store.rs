//! Test files next to the setup file, for the editor in the web UI.
//!
//! @relation(TST-030, scope=file)

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::recording::hash;
use crate::service::{rejected, Error};
use crate::setup::Setup;
use crate::test_file::Test;

/// A test file with its content.
#[derive(Debug, Serialize, Deserialize)]
pub struct Stored {
    pub name: String,
    /// Changes with the content of the file.
    pub version: String,
    pub test: Test,
    /// Why the test cannot run with this setup.
    pub problem: Option<String>,
}

/// New content of a test file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changed {
    /// Version of the file that was changed, `null` for a new file.
    pub version: Option<String>,
    pub test: Test,
}

/// The folder `tests` next to the setup file.
pub fn folder(setup: &Path) -> PathBuf {
    setup.with_file_name("tests")
}

fn path(folder: &Path, name: &str) -> Result<PathBuf, Error> {
    // Nothing that has a meaning in a path.
    let valid = |b: u8| b.is_ascii_alphanumeric() || b == b'-' || b == b'_';
    if name.is_empty() || name.len() > 100 || !name.bytes().all(valid) {
        return Err(rejected(
            "the name of a test may only contain letters, digits, \"-\" and \"_\"",
        ));
    }
    Ok(folder.join(format!("{name}.yaml")))
}

/// Names of all tests, without the ending `.yaml`.
pub fn list(folder: &Path) -> Result<Vec<String>, Error> {
    let files = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        files => files.map_err(|e| failure(folder, e))?,
    };
    let mut names = Vec::new();
    for file in files {
        let file = file.map_err(|e| failure(folder, e))?.file_name();
        let name = file.to_str().and_then(|name| name.strip_suffix(".yaml"));
        // Others cannot be opened here.
        if let Some(name) = name.filter(|name| path(folder, name).is_ok()) {
            names.push(name.to_string());
        }
    }
    names.sort();
    Ok(names)
}

fn failure(path: &Path, error: std::io::Error) -> Error {
    rejected(format!("{}: {error}", path.display()))
}

pub fn read(folder: &Path, name: &str, setup: &Setup) -> Result<Stored, Error> {
    let path = path(folder, name)?;
    let text = std::fs::read_to_string(&path).map_err(|e| failure(&path, e))?;
    let test = Test::parse(&text).map_err(|e| rejected(format!("{}{e}", path.display())))?;
    Ok(Stored {
        name: name.into(),
        version: hash(&text),
        problem: test.check(setup).err(),
        test,
    })
}

/// Writes a test, also one that cannot run yet. It never overwrites a file that
/// somebody else has changed. Comments in the file are lost.
pub fn write(folder: &Path, name: &str, new: Changed, setup: &Setup) -> Result<Stored, Error> {
    let path = path(folder, name)?;
    let text = new.test.yaml(&[]);
    // Otherwise two could replace the same version, and one would be lost.
    static WRITING: Mutex<()> = Mutex::new(());
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    replace(folder, name, &path, new.version.as_deref(), &text)?;
    Ok(Stored {
        name: name.into(),
        version: hash(&text),
        problem: new.test.check(setup).err(),
        test: new.test,
    })
}

fn replace(
    folder: &Path,
    name: &str,
    path: &Path,
    version: Option<&str>,
    text: &str,
) -> Result<(), Error> {
    let error = |e| failure(path, e);
    let now = match std::fs::read_to_string(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => None,
        now => Some(now.map_err(error)?),
    };
    match (version, now.as_deref()) {
        // The answer to the same request did not arrive.
        (_, Some(now)) if now == text => return Ok(()),
        (None, None) => {}
        (Some(version), Some(now)) if hash(now) == version => {}
        (None, Some(_)) => return Err(rejected(format!("there is already a test \"{name}\""))),
        (Some(_), _) => {
            return Err(rejected(format!(
                "{} was changed by somebody else. Save under another name.",
                path.display()
            )))
        }
    }
    std::fs::create_dir_all(folder).map_err(error)?;
    // Complete or not at all.
    let (temporary, mut file) = tempfile(folder, name).map_err(error)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let written = written.and_then(|()| std::fs::rename(&temporary, path));
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written.map_err(error)
}

/// A new file next to the test. Its name is not the one of a test.
fn tempfile(folder: &Path, name: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    let mut random = [0; 8];
    getrandom::fill(&mut random).map_err(|e| std::io::Error::other(e.to_string()))?;
    let random = u64::from_ne_bytes(random);
    let path = folder.join(format!(".{name}.{random:016x}.tmp"));
    std::fs::File::create_new(&path).map(|file| (path, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @relation(TST-030, scope=function)
    #[test]
    fn a_test_is_not_overwritten_by_mistake() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("tests");
        let setup = Setup::parse("instruments:\n  a: {class: PowerSupply, driver: simulated}\n");
        let setup = setup.unwrap();
        let text = "name: One\nsteps:\n- {name: a, duration: 1 s, signals: {s: {type: dc_supply, \
                    hi: a.+, lo: a.-, events: [{at: 0 s, voltage: 5 V}]}}}\n";
        let test = Test::parse(text).unwrap();
        let change = |name: &str, version: Option<&str>| {
            let version = version.map(Into::into);
            let new = Changed {
                version,
                test: Test {
                    name: name.into(),
                    ..test.clone()
                },
            };
            write(&folder, "one", new, &setup)
        };
        assert_eq!(list(&folder).unwrap(), [""; 0]);
        let first = change("First", None).unwrap();
        assert_eq!(first.problem, None);
        assert!(change("Other", None)
            .unwrap_err()
            .message
            .contains("already a test"));
        let second = change("Second", Some(&first.version)).unwrap();
        let error = change("Third", Some(&first.version)).unwrap_err();
        assert!(error.message.contains("by somebody else"), "{error:?}");
        // The answer to the second one got lost.
        let again = change("Second", Some(&first.version)).unwrap();
        assert_eq!(again.version, second.version);
        let read_again = read(&folder, "one", &setup).unwrap();
        assert_eq!(read_again.version, second.version);
        assert_eq!(read_again.test.name, "Second");
        assert_eq!(list(&folder).unwrap(), ["one"]);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        for name in ["", "../one", "a/b", "a.b", "C:x"] {
            assert!(read(&folder, name, &setup).is_err(), "{name}");
        }
    }
}
