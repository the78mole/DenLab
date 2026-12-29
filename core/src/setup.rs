//! The setup file: which instruments there are and what their limits are.
//!
//! @relation(MOD-001, MOD-003, MOD-004, scope=file)

use std::collections::BTreeMap;
use std::fmt;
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
    /// The test station: the place with the instruments.
    #[serde(default)]
    pub station: Station,
    /// The instruments by name.
    #[serde(deserialize_with = "unique_instruments")]
    #[schemars(extend("minProperties" = 1, "propertyNames" = {"pattern": "^[a-z0-9][a-z0-9_-]*$", "not": {"enum": ["dut", "adapter"]}}))]
    pub instruments: BTreeMap<String, Instrument>,
    /// The test adapter between the instruments and the device under test.
    #[serde(default)]
    pub adapter: Adapter,
    /// The device under test.
    #[serde(default)]
    pub dut: Dut,
    /// Nets by name. A net joins two or more terminals, each written as
    /// "supply.+" for an instrument, "adapter.X1" for the test adapter or
    /// "dut.VIN" for the device under test.
    // @relation(MOD-007, scope=line)
    #[serde(default)]
    #[schemars(extend("additionalProperties" = {
        "type": "array", "minItems": 2, "uniqueItems": true,
        "items": {"type": "string", "pattern": "^[a-z0-9][a-z0-9_-]*\\.\\S"}
    }))]
    pub connections: BTreeMap<String, Vec<String>>,
}

/// The test station.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Station {
    /// Name to show, such as "Bench 2".
    pub name: String,
}

/// The test adapter, such as a needle bed or a cable harness. Its terminals are
/// those that a net names. It only passes signals on.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Adapter {
    /// Name to show, such as "Needle bed revision B".
    pub name: String,
}

/// The device under test. Its terminals are those that a net names.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Dut {
    /// Name to show, such as "DC/DC converter 5 V".
    pub name: String,
}

/// Name of the device under test in a net.
pub const DUT: &str = "dut";
/// Name of the test adapter in a net.
const ADAPTER: &str = "adapter";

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
    #[serde(deserialize_with = "filled")]
    SerialNumber(String),
    /// USB slot, such as "1-4.2". For instruments without a unique serial
    /// number.
    #[serde(deserialize_with = "filled")]
    UsbSlot(String),
    /// Serial port, such as "/dev/ttyUSB0" or "COM3".
    #[serde(deserialize_with = "filled")]
    Port(String),
}

/// Kind of an instrument. It determines what DenLab can do with it.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
pub enum Class {
    PowerSupply,
    /// It only measures. The user operates it with `denlab capture`.
    Oscilloscope,
}

impl Class {
    /// Terminals that a net can name.
    pub fn terminals(self) -> &'static [&'static str] {
        match self {
            Class::PowerSupply => &["+", "-"],
            Class::Oscilloscope => &["CH1", "CH2", "CH3", "CH4", "GND"],
        }
    }

    /// Whether DenLab has to switch it off.
    pub fn has_output(self) -> bool {
        match self {
            Class::PowerSupply => true,
            Class::Oscilloscope => false,
        }
    }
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

impl Driver {
    pub fn is_simulated(&self) -> bool {
        matches!(self, Self::BuiltIn(BuiltIn::Simulated))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum BuiltIn {
    /// Simulated instrument.
    Simulated,
}

/// Limits of the output.
// @relation(SAF-001, scope=line)
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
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
pub(crate) fn stated<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// The parser expects a YAML tag for an enum otherwise.
fn stated_connection<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Connection>, D::Error> {
    serde_yaml_ng::with::singleton_map::deserialize(d).map(Some)
}

/// With an empty text, a driver might use any instrument that it finds.
fn filled<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    struct Visitor;
    impl serde::de::Visitor<'_> for Visitor {
        type Value = String;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a text")
        }
        fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<String, E> {
            match text.trim() {
                "" => Err(E::custom("the connection is empty")),
                _ => Ok(text.to_string()),
            }
        }
    }
    // As a visitor, so that the error gets the line of the value.
    deserializer.deserialize_str(Visitor)
}

/// Without this, the last of two instruments with the same name would win, and
/// with it its limits.
///
/// Two names for the same instrument would be two drivers with different
/// limits.
fn unique_instruments<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, Instrument>, D::Error> {
    struct Visitor;
    impl<'de> serde::de::Visitor<'de> for Visitor {
        type Value = BTreeMap<String, Instrument>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("instruments by name")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut map = BTreeMap::<String, Instrument>::new();
            while let Some(name) = m.next_key_seed(NewName(&map))? {
                let new: Instrument = m.next_value()?;
                // Somebody could take them for a protection of its inputs.
                if !new.class.has_output() && new.limits != Limits::default() {
                    return Err(serde::de::Error::custom(format!(
                        "\"{name}\" has no output, so it cannot have limits"
                    )));
                }
                let same = |old: &Instrument| {
                    new.connection.is_some()
                        && (&old.driver, &old.connection) == (&new.driver, &new.connection)
                };
                if let Some((other, _)) = map.iter().find(|(_, old)| same(old)) {
                    return Err(serde::de::Error::custom(format!(
                        "\"{name}\" has the same connection as \"{other}\""
                    )));
                }
                map.insert(name, new);
            }
            if map.is_empty() {
                return Err(serde::de::Error::custom("there is no instrument"));
            }
            Ok(map)
        }
    }
    deserializer.deserialize_map(Visitor)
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
        if name == DUT {
            return Err(E::custom("\"dut\" is the device under test"));
        }
        if name == ADAPTER {
            return Err(E::custom("\"adapter\" is the test adapter"));
        }
        if self.0.contains_key(name) {
            return Err(E::custom(format!("the name \"{name}\" is used twice")));
        }
        Ok(name.to_string())
    }
}

/// Checks the nets with all instruments known. It reads the text once more, so
/// that an error gets the line of the terminal.
///
/// @relation(MOD-002, MOD-007, scope=class)
struct Nets<'a> {
    instruments: &'a BTreeMap<String, Instrument>,
    /// Net of every terminal so far.
    used: BTreeMap<String, String>,
    names: Vec<String>,
}

impl<'de> serde::de::Visitor<'de> for Nets<'_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a setup")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(mut self, mut m: A) -> Result<(), A::Error> {
        while let Some(key) = m.next_key::<String>()? {
            if key == "connections" {
                m.next_value_seed(NetMap(&mut self))?;
            } else {
                m.next_value::<serde::de::IgnoredAny>()?;
            }
        }
        Ok(())
    }
}

struct NetMap<'a, 'b>(&'a mut Nets<'b>);
struct NetName<'a, 'b>(&'a mut Nets<'b>);
struct Net<'a, 'b>(&'a mut Nets<'b>);
struct Terminal<'a, 'b>(&'a mut Nets<'b>);

impl<'de> serde::de::DeserializeSeed<'de> for NetMap<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> serde::de::Visitor<'de> for NetMap<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("nets by name")
    }
    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<(), A::Error> {
        while m.next_key_seed(NetName(self.0))?.is_some() {
            m.next_value_seed(Net(self.0))?;
        }
        Ok(())
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for NetName<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl serde::de::Visitor<'_> for NetName<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("the name of a net")
    }
    fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<(), E> {
        if self.0.names.iter().any(|other| other == name) {
            return Err(E::custom(format!("the net \"{name}\" is there twice")));
        }
        self.0.names.push(name.to_string());
        Ok(())
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for Net<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_seq(self)
    }
}

impl<'de> serde::de::Visitor<'de> for Net<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a list of terminals")
    }
    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut s: A) -> Result<(), A::Error> {
        let mut count = 0;
        while s.next_element_seed(Terminal(self.0))?.is_some() {
            count += 1;
        }
        if count < 2 {
            let net = self.0.names.last().expect("the name comes first");
            return Err(serde::de::Error::custom(format!(
                "the net \"{net}\" needs at least two terminals"
            )));
        }
        Ok(())
    }
}

impl<'de> serde::de::DeserializeSeed<'de> for Terminal<'_, '_> {
    type Value = ();
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_str(self)
    }
}

impl serde::de::Visitor<'_> for Terminal<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("a terminal such as supply.+ or dut.VIN")
    }
    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<(), E> {
        let nets = self.0;
        let Some((owner, terminal)) = text
            .split_once('.')
            .filter(|(_, terminal)| !terminal.is_empty() && terminal.trim() == *terminal)
        else {
            return Err(E::custom(format!(
                "\"{text}\" is not a terminal such as supply.+ or dut.VIN"
            )));
        };
        let net = nets.names.last().expect("the name comes first").clone();
        if owner != DUT && owner != ADAPTER {
            let Some(instrument) = nets.instruments.get(owner) else {
                return Err(E::custom(format!("there is no instrument \"{owner}\"")));
            };
            let terminals = instrument.class.terminals();
            if !terminals.contains(&terminal) {
                return Err(E::custom(format!(
                    "\"{owner}\" has no terminal \"{terminal}\", only {}",
                    terminals.join(" and ")
                )));
            }
            // Several inputs may measure the same signal.
            let shorts = |t: &str| {
                t != terminal && (instrument.class.has_output() || [t, terminal].contains(&"GND"))
            };
            let joined = |t: &str| nets.used.get(&format!("{owner}.{t}")) == Some(&net);
            if let Some(other) = terminals.iter().find(|t| shorts(t) && joined(t)) {
                return Err(E::custom(format!(
                    "the net \"{net}\" shorts {owner}.{other} and {text}"
                )));
            }
        }
        if let Some(other) = nets.used.insert(text.to_string(), net) {
            return Err(E::custom(format!(
                "\"{text}\" is already in the net \"{other}\""
            )));
        }
        Ok(())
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
        let setup = Setup::parse(&text).map_err(|e| format!("{shown}{e}"))?;
        let path = std::path::absolute(path).map_err(|e| format!("{shown}: {e}"))?;
        // The same file must have the same path, whichever way it was named.
        #[cfg(not(windows))]
        let path = path.canonicalize().unwrap_or(path);
        Ok(Self { path, text, setup })
    }
}

/// Line and reason of an error, to be put after the name of the file.
pub fn place(error: serde_yaml_ng::Error) -> String {
    let place = error
        .location()
        .map_or(String::new(), |l| format!(":{}:{}", l.line(), l.column()));
    let mut reason = error.to_string();
    if let Some(end) = reason.rfind(" at line ") {
        reason.truncate(end);
    }
    format!("{place}: {reason}")
}

impl Setup {
    /// Reads and checks the text of a setup. The error begins with the line.
    pub fn parse(text: &str) -> Result<Self, String> {
        // JSON is read by the same parser, because YAML contains it.
        let setup: Setup = serde_yaml_ng::from_str(text).map_err(place)?;
        let nets = Nets {
            instruments: &setup.instruments,
            used: BTreeMap::new(),
            names: Vec::new(),
        };
        serde_yaml_ng::Deserializer::from_str(text)
            .deserialize_map(nets)
            .map_err(place)?;
        Ok(setup)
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

    /// @relation(MOD-003, MOD-004, scope=function)
    #[test]
    fn all_parts_fit_in_one_file() {
        let setup = read(
            "station: {name: Bench 2}\n\
             instruments:\n  supply: {class: PowerSupply, driver: simulated}\n\
             adapter: {name: Needle bed}\n\
             dut: {name: Board}\n\
             connections:\n  vin: [supply.+, adapter.X1, adapter.P7, dut.VIN]\n",
        )
        .unwrap();
        assert_eq!(setup.station.name, "Bench 2");
        assert_eq!(setup.adapter.name, "Needle bed");
        assert_eq!(setup.dut.name, "Board");
        assert_eq!(setup.connections["vin"][1], "adapter.X1");
    }

    /// @relation(MOD-007, scope=function)
    #[test]
    fn nets_join_terminals() {
        let start = "instruments:\n  a: {class: PowerSupply, driver: simulated}\n  \
                     b: {class: PowerSupply, driver: simulated}\n\
                     dut: {name: Board}\nconnections:\n";
        let nets = "  vin: [a.+, dut.VIN]\n  gnd: [a.-, b.-, dut.J1.2]\n";
        let setup = read(&format!("{start}{nets}")).unwrap();
        assert_eq!(setup.dut.name, "Board");
        assert_eq!(setup.connections["gnd"], ["a.-", "b.-", "dut.J1.2"]);
        for (net, line, reason) in [
            ("  x: [b.+, c.+]\n", 8, "no instrument \"c\""),
            (
                "  x: [b.+, b.OUT]\n",
                8,
                "no terminal \"OUT\", only + and -",
            ),
            ("  x: [b.+, dut]\n", 8, "\"dut\" is not a terminal"),
            (
                "  x:\n    - b.+\n    - a.+\n",
                10,
                "already in the net \"vin\"",
            ),
            ("  vin: [b.+, dut.X]\n", 8, "\"vin\" is there twice"),
            ("  x: [b.+]\n", 8, "at least two"),
        ] {
            let error = read(&format!("{start}{nets}{net}")).unwrap_err();
            assert!(error.contains(reason), "{error} does not contain {reason}");
            let place = format!("denlab.yaml:{line}:");
            assert!(error.contains(&place), "{error} does not name line {line}");
        }
        let error = read(&format!("{start}  x: [a.+, dut.X, a.-]\n")).unwrap_err();
        assert!(error.contains("shorts a.+ and a.-"), "{error}");
        // Two inputs may measure the same signal, but not the ground.
        let scope = "instruments: {s: {class: Oscilloscope, driver: simulated}}\nconnections:\n";
        read(&format!("{scope}  x: [s.CH1, s.CH2, dut.X]\n")).unwrap();
        let error = read(&format!("{scope}  x: [s.CH1, s.CH2, s.GND]\n")).unwrap_err();
        assert!(error.contains("shorts s.CH1 and s.GND"), "{error}");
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
            ("    connection: {port: \"\"}\n", 5, "connection is empty"),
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
            "instruments: {dut: {class: PowerSupply, driver: simulated}}",
            "instruments: {adapter: {class: PowerSupply, driver: simulated}}",
            "instruments: {../x: {class: PowerSupply, driver: simulated}}",
            "instruments: {supply: {class: Lamp, driver: simulated}}",
            "instruments: {supply: {class: PowerSupply, driver: other}}",
            "instruments: {supply: {class: PowerSupply, driver: []}}",
            "instruments: {supply: {class: PowerSupply}}",
            "instruments: {scope: {class: Oscilloscope, driver: simulated, limits: {voltage: 5 V}}}",
            "instruments: {scope: {class: Oscilloscope, driver: simulated}}\n\
             connections: {signal: [scope.CH5, dut.OUT]}",
            "instruments: {a: {class: PowerSupply, driver: [x], connection: {port: p}}, \
             b: {class: PowerSupply, driver: [x], connection: {port: p}}}",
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
