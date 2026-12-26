//! The setup file: which instruments there are and what their limits are.
//!
//! @relation(MOD-001, MOD-004, scope=file)

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::units::{Ampere, Ohm, Volt, Watt};

/// Limit for the voltage if the setup states none.
///
/// @relation(SAF-002, scope=line)
pub const DEFAULT_VOLTAGE_LIMIT: Volt = Volt(60.0);

/// Setup of a test station for DenLab, in YAML or JSON.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "DenLab setup")]
pub struct Setup {
    /// The instruments by name.
    #[serde(deserialize_with = "unique_names")]
    #[schemars(extend("minProperties" = 1, "propertyNames" = {"pattern": "^[a-z0-9][a-z0-9_-]*$"}))]
    pub instruments: BTreeMap<String, Instrument>,
}

#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Instrument {
    pub class: Class,
    pub driver: Driver,
    /// The service rejects every set value above a limit.
    #[serde(default)]
    pub limits: Limits,
    /// How the driver finds the instrument.
    #[serde(
        default,
        deserialize_with = "stated_connection",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Connection")]
    pub connection: Option<Connection>,
    /// What the driver "simulated" simulates. Other drivers ignore it.
    #[serde(default)]
    pub simulation: Simulation,
}

/// How a driver finds its instrument: exactly one of these.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    /// Serial number of the instrument, regardless of the port.
    SerialNumber(String),
    /// USB slot, such as "1-4.2". For instruments without a unique serial
    /// number.
    UsbSlot(String),
    /// Serial port, such as "/dev/ttyUSB0" or "COM3".
    Port(String),
}

/// Kind of an instrument. It determines what DenLab can do with it.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
pub enum Class {
    PowerSupply,
}

impl fmt::Display for Class {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// Name of a driver that DenLab contains, or the command that starts another
/// one, as a list of program and arguments.
#[derive(Clone, Debug, PartialEq, JsonSchema)]
#[schemars(untagged)]
pub enum Driver {
    BuiltIn(BuiltIn),
    Command(#[schemars(length(min = 1))] Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum BuiltIn {
    /// Simulated instrument.
    Simulated,
}

/// Limits of the output.
// @relation(SAF-001, scope=line)
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    /// 60 V if not stated.
    pub voltage: Volt,
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ampere")]
    pub current: Option<Ampere>,
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Watt")]
    pub power: Option<Watt>,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            voltage: DEFAULT_VOLTAGE_LIMIT,
            current: None,
            power: None,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Simulation {
    /// Resistance of the load at the output. No load if not stated.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ohm")]
    pub load: Option<Ohm>,
}

impl<'de> Deserialize<'de> for Driver {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Driver;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("the name of a driver or a list of program and arguments")
            }
            fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<Driver, E> {
                BuiltIn::deserialize(serde::de::value::StrDeserializer::new(name))
                    .map(Driver::BuiltIn)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> Result<Driver, A::Error> {
                let mut command = Vec::new();
                while let Some(part) = s.next_element()? {
                    command.push(part);
                }
                if command.is_empty() {
                    return Err(serde::de::Error::custom("the command is empty"));
                }
                Ok(Driver::Command(command))
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// Without this, `current:` without a value would mean that there is no limit.
fn stated<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// The parser expects a YAML tag for an enum otherwise.
fn stated_connection<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Connection>, D::Error> {
    serde_yaml_ng::with::singleton_map::deserialize(d).map(Some)
}

/// Without this, the last of two instruments with the same name would win, and
/// with it its limits.
fn unique_names<'de, D, T>(deserializer: D) -> Result<BTreeMap<String, T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Visitor<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("instruments by name")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut map = BTreeMap::new();
            while let Some(name) = m.next_key_seed(NewName(&map))? {
                map.insert(name, m.next_value()?);
            }
            if map.is_empty() {
                return Err(serde::de::Error::custom("there is no instrument"));
            }
            Ok(map)
        }
    }
    deserializer.deserialize_map(Visitor(PhantomData))
}

/// Reads the name of an instrument that is not in the map yet. Names are used
/// in commands, addresses and file names.
struct NewName<'a, T>(&'a BTreeMap<String, T>);

impl<'de, T> serde::de::DeserializeSeed<'de> for NewName<'_, T> {
    type Value = String;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<String, D::Error> {
        // As a visitor, so that the error gets the line of the name.
        deserializer.deserialize_str(self)
    }
}

impl<T> serde::de::Visitor<'_> for NewName<'_, T> {
    type Value = String;
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("the name of an instrument")
    }
    fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<String, E> {
        let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
        if !name.starts_with(valid) || !name.chars().all(|c| valid(c) || "-_".contains(c)) {
            return Err(E::custom(format!(
                "the name \"{name}\" is not valid, it may contain a-z, 0-9, - and _"
            )));
        }
        if self.0.contains_key(name) {
            return Err(E::custom(format!("the name \"{name}\" is used twice")));
        }
        Ok(name.to_string())
    }
}

/// A setup together with the file it comes from.
#[derive(Clone, Debug)]
pub struct SetupFile {
    /// Absolute path.
    pub path: PathBuf,
    pub text: String,
    pub setup: Setup,
}

impl SetupFile {
    /// Reads and checks a setup. The error names file, line and reason.
    ///
    /// @relation(MOD-002, scope=function)
    pub fn read(path: &Path) -> Result<Self, String> {
        let shown = path.display();
        let text = std::fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))?;
        // JSON is read by the same parser, because YAML contains it.
        let setup = serde_yaml_ng::from_str(&text).map_err(|error| {
            let place = error
                .location()
                .map_or(String::new(), |l| format!(":{}:{}", l.line(), l.column()));
            let mut reason = error.to_string();
            if let Some(end) = reason.rfind(" at line ") {
                reason.truncate(end);
            }
            format!("{shown}{place}: {reason}")
        })?;
        let path = std::path::absolute(path).map_err(|e| format!("{shown}: {e}"))?;
        // The same file must have the same path, whichever way it was named.
        #[cfg(not(windows))]
        let path = path.canonicalize().unwrap_or(path);
        Ok(Self { path, text, setup })
    }
}

/// JSON Schema of the setup file, as published in `schema/setup.schema.json`.
///
/// @relation(MOD-002, scope=function)
pub fn schema() -> String {
    let schema = schemars::schema_for!(Setup);
    serde_json::to_string_pretty(&schema).expect("the schema is valid JSON") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Result<Setup, String> {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("denlab.yaml");
        std::fs::write(&path, text).unwrap();
        SetupFile::read(&path)
            .map(|file| file.setup)
            .map_err(|e| e.replace(&*directory.path().to_string_lossy(), ""))
    }

    /// @relation(MOD-004, SAF-002, scope=function)
    #[test]
    fn one_instrument_is_enough() {
        let setup =
            read("instruments:\n  supply:\n    class: PowerSupply\n    driver: simulated\n")
                .unwrap();
        let limits = &setup.instruments["supply"].limits;
        assert_eq!(limits.voltage, Volt(60.0));
        assert_eq!(limits.current, None);
    }

    /// @relation(MOD-001, scope=function)
    #[test]
    fn json_works_too() {
        let setup = read(
            r#"{"instruments": {"supply": {"class": "PowerSupply",
                "driver": ["python3", "driver.py"], "limits": {"current": "500 mA"}}}}"#,
        )
        .unwrap();
        let supply = &setup.instruments["supply"];
        assert_eq!(
            supply.driver,
            Driver::Command(vec!["python3".into(), "driver.py".into()])
        );
        assert_eq!(supply.limits.current, Some(Ampere(0.5)));
    }

    /// @relation(MOD-006, MOD-009, scope=function)
    #[test]
    fn instrument_is_named_by_serial_number_or_usb_slot() {
        for (text, connection) in [
            (
                "serial_number: \"0012\"",
                Connection::SerialNumber("0012".into()),
            ),
            ("usb_slot: 1-4.2", Connection::UsbSlot("1-4.2".into())),
        ] {
            let setup = read(&format!(
                "instruments:\n  supply:\n    class: PowerSupply\n    driver: [x]\n    connection: {{{text}}}\n"
            ))
            .unwrap();
            assert_eq!(setup.instruments["supply"].connection, Some(connection));
        }
    }

    /// @relation(MOD-002, MOD-005, scope=function)
    #[test]
    fn error_names_file_line_and_reason() {
        let start = "instruments:\n  supply:\n    class: PowerSupply\n    driver: simulated\n";
        for (rest, line, reason) in [
            ("    limits:\n      voltage: 12\n", 6, "has no unit"),
            (
                "    limits:\n      voltage: 12 A\n",
                6,
                "\"12 A\" is not valid",
            ),
            ("    limits:\n      voltage: -1 V\n", 6, "negative"),
            ("    limits:\n      volt: 12 V\n", 6, "unknown field `volt`"),
            ("    simulation:\n      load: 10\n", 6, "has no unit"),
            (
                "    limits:\n      current:\n",
                6,
                "a value with the unit A",
            ),
            ("    connection: {slot: 1-1}\n", 5, "unknown variant `slot`"),
            ("    connection: {port: COM3, usb_slot: 1-1}\n", 5, ""),
            (&start["instruments:\n".len()..], 5, "used twice"),
        ] {
            let error = read(&format!("{start}{rest}")).unwrap_err();
            let place = format!("denlab.yaml:{line}:");
            assert!(error.contains(&place), "{error} does not name line {line}");
            assert!(error.contains(reason), "{error} does not contain {reason}");
        }
        for wrong in [
            "instruments: {}",
            "instruments: {Supply: {class: PowerSupply, driver: simulated}}",
            "instruments: {../x: {class: PowerSupply, driver: simulated}}",
            "instruments: {supply: {class: Lamp, driver: simulated}}",
            "instruments: {supply: {class: PowerSupply, driver: other}}",
            "instruments: {supply: {class: PowerSupply, driver: []}}",
            "instruments: {supply: {class: PowerSupply}}",
            "instruments: [",
            "",
        ] {
            let error = read(wrong).unwrap_err();
            assert!(error.contains("denlab.yaml"), "{error}");
        }
    }

    /// After a change, `denlab schema > schema/setup.schema.json` updates it.
    ///
    /// @relation(MOD-002, scope=function)
    #[test]
    fn published_schema_is_current() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../schema/setup.schema.json");
        let published = std::fs::read_to_string(path).unwrap().replace("\r\n", "\n");
        assert_eq!(published, schema());
    }
}
