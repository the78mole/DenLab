//! The setup file: which instruments there are and what their limits are.
//!
//! @relation(MOD-001, MOD-003, MOD-004, scope=file)

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::ratings::WhenOff;
use crate::units::{Ampere, Hertz, Ohm, Volt, Watt};

/// Limit for the voltage if the setup states none.
///
/// @relation(SAF-002, scope=line)
pub const DEFAULT_VOLTAGE_LIMIT: Volt = Volt(60.0);

/// The same for a signal that is not a DC voltage.
///
/// @relation(INS-029, scope=line)
pub const DEFAULT_SIGNAL_LIMIT: Volt = Volt(42.0);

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
    /// "supply.+" for an instrument, "supply.ch1.+" for one of its outputs,
    /// "combo.scope.CH1" for one of its functions,
    /// "adapter.X1" for the test adapter or "dut.VIN" for the device under test.
    // @relation(MOD-007, scope=line)
    #[serde(default)]
    #[schemars(extend("additionalProperties" = {
        "type": "array", "minItems": 2, "uniqueItems": true,
        "items": {"type": "string", "pattern": "^[a-z0-9][a-z0-9_-]*\\.\\S"}
    }))]
    pub connections: BTreeMap<String, Vec<String>>,
    /// All outputs by address, and all functions without an output.
    #[serde(skip)]
    pub outputs: BTreeMap<String, Supply>,
}

/// An output that the setup uses. Its address is the name of the instrument,
/// such as "supply", or "supply.ch1" if the instrument has several outputs. With
/// named functions, it is "combo.supply" or "combo.supply.ch1". An oscilloscope
/// counts as one output, although it has none.
///
/// @relation(MOD-014, MOD-015, scope=class)
#[derive(Clone, Debug)]
pub struct Supply {
    pub instrument: String,
    /// Empty if the setup names no functions.
    pub function: String,
    pub class: Class,
    /// Its address without the name of the instrument. Empty if the setup names
    /// neither a function nor an output.
    pub output: String,
    pub limits: Limits,
    /// Load of a simulated output.
    pub load: Option<Ohm>,
    /// Load of a function generator that its voltages apply to.
    ///
    /// @relation(INS-031, scope=line)
    pub signal_load: Option<Ohm>,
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
#[schemars(extend("oneOf" = [{"required": ["class"]}, {"required": ["functions"]}]))]
pub struct Instrument {
    /// Not for an instrument with several functions, which has "functions".
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Class")]
    pub class: Option<Class>,
    pub driver: Driver,
    /// The service rejects every set value above a limit. For an instrument
    /// with several outputs, every output has its own limits instead.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "StatedLimits")]
    pub limits: Option<StatedLimits>,
    /// Only for a function generator: the load that is always connected, such as
    /// "50 Ohm". All voltages are then those with this load. Otherwise, they are
    /// those without a load, which are twice as high for 50 Ohm.
    // @relation(INS-031, scope=line)
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Ohm")]
    pub load: Option<Ohm>,
    /// The outputs that are used, by the name that the driver gives them. Only
    /// for an instrument with several outputs. DenLab does not set or switch on
    /// an output that is missing here.
    // @relation(MOD-014, scope=line)
    #[serde(default, deserialize_with = "unique_outputs")]
    #[schemars(extend("minProperties" = 1, "propertyNames" = {"pattern": "^[a-z0-9][a-z0-9_-]*$"}))]
    pub outputs: BTreeMap<String, Output>,
    /// The functions that are used, by the name that the driver gives them. Only
    /// for an instrument with several functions, such as a power supply and an
    /// oscilloscope in one case. DenLab does not operate a function that is
    /// missing here.
    // @relation(MOD-015, scope=line)
    #[serde(default, deserialize_with = "unique_functions")]
    #[schemars(extend("minProperties" = 1, "propertyNames" = {"pattern": "^[a-z0-9][a-z0-9_-]*$"}))]
    pub functions: BTreeMap<String, Function>,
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

/// One of several outputs of an instrument.
#[derive(Clone, Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Output {
    /// The service rejects every set value above a limit.
    pub limits: StatedLimits,
    /// Only for a function generator: the load that is always connected, such as
    /// "50 Ohm". All voltages are then those with this load. Otherwise, they are
    /// those without a load, which are twice as high for 50 Ohm.
    // @relation(INS-031, scope=line)
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ohm")]
    pub load: Option<Ohm>,
}

/// One of several functions of an instrument. The user operates it like an
/// instrument of its class.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Function {
    pub class: Class,
    /// The service rejects every set value above a limit. For a function with
    /// several outputs, every output has its own limits instead.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "StatedLimits")]
    pub limits: Option<StatedLimits>,
    /// Only for a function generator: the load that is always connected, such as
    /// "50 Ohm". All voltages are then those with this load. Otherwise, they are
    /// those without a load, which are twice as high for 50 Ohm.
    // @relation(INS-031, scope=line)
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Ohm")]
    pub load: Option<Ohm>,
    /// The outputs that are used, as for an instrument.
    #[serde(default, deserialize_with = "unique_outputs")]
    #[schemars(extend("minProperties" = 1, "propertyNames" = {"pattern": "^[a-z0-9][a-z0-9_-]*$"}))]
    pub outputs: BTreeMap<String, Output>,
}

/// Joins the parts of an address. An empty one is left out.
pub fn address(parts: &[&str]) -> String {
    let parts = parts.iter().filter(|part| !part.is_empty());
    Vec::from_iter(parts.copied()).join(".")
}

impl Function {
    /// `load` and `ratings` say whether the simulation has them for the whole
    /// function, `several` whether it has "outputs".
    fn check(&self, load: bool, ratings: bool, several: bool) -> Result<(), String> {
        if !self.class.has_output() {
            // Somebody could take them for a protection of its inputs.
            if self.limits.is_some() {
                return Err("it has no output, so it cannot have limits".into());
            }
            if !self.outputs.is_empty() || several {
                return Err("it has no output, so it cannot have \"outputs\"".into());
            }
        }
        if !self.outputs.is_empty() {
            if self.limits.is_some() {
                return Err("with \"outputs\", every output has \"limits\" of its own".into());
            }
            if self.load.is_some() {
                return Err("with \"outputs\", every output has a \"load\" of its own".into());
            }
        }
        let single = (self.limits.as_ref(), self.load);
        let outputs = self.outputs.values();
        let outputs = outputs.map(|output| (Some(&output.limits), output.load));
        for (limits, load) in outputs.chain([single]) {
            self.class.check_output(limits, load)?;
        }
        if (!self.outputs.is_empty() || several) && (load || ratings) {
            return Err(
                "with several outputs, \"load\", \"source\" and \"ratings\" belong to \
                 \"outputs\" in \"simulation\""
                    .into(),
            );
        }
        Ok(())
    }
}

impl Instrument {
    /// The functions by name. An instrument that names none is one function
    /// with an empty name.
    pub fn functions(&self) -> BTreeMap<String, Function> {
        let Some(class) = self.class else {
            return self.functions.clone();
        };
        let function = Function {
            class,
            limits: self.limits.clone(),
            load: self.load,
            outputs: self.outputs.clone(),
        };
        BTreeMap::from([(String::new(), function)])
    }

    /// Terminals that a net can name, such as "+", "ch1.+" or "scope.CH1", with
    /// the class of their function.
    fn terminals(&self) -> Vec<(String, Class)> {
        let mut terminals = Vec::new();
        for (name, function) in self.functions() {
            let outputs = match function.outputs.is_empty() {
                true => vec![String::new()],
                false => function.outputs.into_keys().collect(),
            };
            for output in outputs {
                let own = function.class.terminals().iter();
                let own = own.map(|terminal| address(&[&name, &output, terminal]));
                terminals.extend(own.map(|terminal| (terminal, function.class)));
            }
        }
        terminals
    }

    /// Says what is missing or was stated at the wrong place.
    ///
    /// @relation(MOD-015, scope=function)
    fn check(&self) -> Result<(), String> {
        let simulation = &self.simulation;
        let outside = simulation.load.is_some()
            || simulation.source.is_some()
            || simulation.ratings.is_some()
            || !simulation.outputs.is_empty();
        if outside && (!self.functions.is_empty() || !simulation.functions.is_empty()) {
            return Err(
                "with \"functions\", \"load\", \"source\", \"ratings\" and \"outputs\" in \
                 \"simulation\" belong to one of its \"functions\""
                    .into(),
            );
        }
        for (name, simulated) in &simulation.functions {
            let function = Function {
                class: simulated.class,
                limits: None,
                load: None,
                outputs: BTreeMap::new(),
            };
            let load = simulated.load.is_some() || simulated.source.is_some();
            let ratings = simulated.ratings.is_some();
            function
                .check(load, ratings, !simulated.outputs.is_empty())
                .and_then(|()| {
                    let ratings = simulated.ratings.as_ref();
                    let single = (simulated.load, simulated.source, ratings);
                    simulated.class.check_simulated(single, &simulated.outputs)
                })
                .map_err(|e| format!("the simulated function \"{name}\": {e}"))?;
        }
        if self.functions.is_empty() {
            if self.class.is_none() {
                return Err("it needs a \"class\", or \"functions\" if it has several ones".into());
            }
            let load = simulation.load.is_some() || simulation.source.is_some();
            let ratings = simulation.ratings.is_some();
            let several = !simulation.outputs.is_empty();
            let single = (
                simulation.load,
                simulation.source,
                simulation.ratings.as_ref(),
            );
            let mut functions = self.functions().into_values();
            return functions.try_for_each(|own| {
                own.check(load, ratings, several)?;
                own.class.check_simulated(single, &simulation.outputs)
            });
        }
        let has_own = self.limits.is_some() || self.load.is_some() || !self.outputs.is_empty();
        if self.class.is_some() || has_own {
            return Err(
                "with \"functions\", every function has \"class\", \"limits\", \"load\" and \
                 \"outputs\" of its own"
                    .into(),
            );
        }
        for (name, function) in &self.functions {
            let simulated = simulation.functions.get(name);
            let load = simulated
                .is_some_and(|simulated| simulated.load.is_some() || simulated.source.is_some());
            let ratings = simulated.is_some_and(|simulated| simulated.ratings.is_some());
            function
                .check(load, ratings, false)
                .map_err(|e| format!("the function \"{name}\": {e}"))?;
        }
        Ok(())
    }

    /// Load that the simulation states for an output.
    fn load(&self, function: &str, output: &str) -> Option<Ohm> {
        let simulation = &self.simulation;
        let (load, outputs) = match simulation.functions.get(function) {
            Some(function) => (function.load, &function.outputs),
            None => (simulation.load, &simulation.outputs),
        };
        match output.is_empty() {
            true => load,
            false => outputs.get(output)?.load,
        }
    }

    fn supplies(&self, name: &str) -> Vec<(String, Supply)> {
        let mut supplies = Vec::new();
        for (function, own) in self.functions() {
            let mut outputs = own.outputs;
            if outputs.is_empty() {
                let limits = own.limits.unwrap_or_default();
                let load = own.load;
                outputs.insert(String::new(), Output { limits, load });
            }
            for (output, Output { limits, load }) in outputs {
                let supply = Supply {
                    instrument: name.into(),
                    function: function.clone(),
                    class: own.class,
                    output: address(&[&function, &output]),
                    limits: limits.of(own.class),
                    load: self.load(&function, &output),
                    signal_load: load,
                };
                supplies.push((address(&[name, &supply.output]), supply));
            }
        }
        supplies
    }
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
    /// A power supply whose outputs can also have a negative voltage, absorb
    /// power or both. It can do everything that a `PowerSupply` can.
    // @relation(INS-022, scope=line)
    SourceMeasureUnit,
    /// It only measures. The user operates it with `denlab capture`.
    Oscilloscope,
    /// It generates signals, also those of an own waveform. The user sets them
    /// with `denlab generate`.
    // @relation(INS-031, scope=line)
    FunctionGenerator,
}

impl Class {
    /// The class with this name, as in the messages of a driver.
    pub fn named(name: &str) -> Option<Self> {
        let all = [
            Class::PowerSupply,
            Class::SourceMeasureUnit,
            Class::Oscilloscope,
            Class::FunctionGenerator,
        ];
        all.into_iter().find(|class| class.to_string() == name)
    }

    /// Whether an instrument of this class can be used as one of the other class.
    ///
    /// @relation(INS-022, scope=function)
    pub fn is_a(self, other: Self) -> bool {
        self == other || (self == Class::SourceMeasureUnit && other == Class::PowerSupply)
    }

    /// Terminals that a net can name.
    pub fn terminals(self) -> &'static [&'static str] {
        match self {
            Class::PowerSupply | Class::SourceMeasureUnit => &["+", "-"],
            Class::Oscilloscope => &["CH1", "CH2", "CH3", "CH4", "GND"],
            Class::FunctionGenerator => &["OUT", "GND"],
        }
    }

    /// Whether DenLab has to switch it off.
    pub fn has_output(self) -> bool {
        match self {
            Class::PowerSupply | Class::SourceMeasureUnit | Class::FunctionGenerator => true,
            Class::Oscilloscope => false,
        }
    }

    /// Whether an output of this class can have these limits and this load.
    ///
    /// @relation(INS-029, INS-031, scope=function)
    fn check_output(self, limits: Option<&StatedLimits>, load: Option<Ohm>) -> Result<(), String> {
        // Somebody could take a power supply for one that absorbs current.
        let of_both = |limits: &StatedLimits| {
            limits.negative_voltage.is_some()
                || limits.current_in.is_some()
                || limits.lowest_voltage.is_some()
                || !limits.allow.is_empty()
        };
        if self != Class::SourceMeasureUnit && limits.is_some_and(of_both) {
            return Err(
                "only a SourceMeasureUnit can have the limits \"negative_voltage\", \
                 \"current_in\", \"lowest_voltage\" and \"allow\""
                    .into(),
            );
        }
        limits.map_or(Ok(()), StatedLimits::check_lowest)?;
        if self != Class::FunctionGenerator {
            return match load {
                None => Ok(()),
                Some(_) => Err("only a function generator can have a \"load\" here".into()),
            };
        }
        // Somebody could rely on it.
        if limits.is_some_and(|limits| limits.current.is_some() || limits.power.is_some()) {
            return Err("DenLab can only limit the voltage of a function generator".into());
        }
        match load.is_some_and(|load| load.0 <= 0.0) {
            true => Err("the \"load\" must be more than 0 Ohm".into()),
            false => Ok(()),
        }
    }

    /// Whether a simulated instrument of this class can have these loads and
    /// ratings.
    fn check_simulated(
        self,
        single: (Option<Ohm>, Option<Volt>, Option<&SimulatedRatings>),
        outputs: &BTreeMap<String, SimulatedOutput>,
    ) -> Result<(), String> {
        let outputs = outputs.values();
        let outputs = outputs.map(|output| (output.load, output.source, output.ratings.as_ref()));
        for (load, source, ratings) in outputs.chain([single]) {
            // @relation(INS-022, scope=line)
            if source.is_some() && self != Class::SourceMeasureUnit {
                return Err("only a simulated SourceMeasureUnit can have a \"source\"".into());
            }
            if source.is_some() && load.is_none_or(|load| load.0 <= 0.0) {
                return Err(
                    "a \"source\" needs a \"load\" of more than 0 Ohm, which is its \
                     internal resistance"
                        .into(),
                );
            }
            let is_generator = self == Class::FunctionGenerator;
            if is_generator && load.is_some() {
                return Err(
                    "the load of a function generator is not simulated. If its voltages \
                     are to apply to a load, \"load\" belongs beside \"limits\""
                        .into(),
                );
            }
            let Some(ratings) = ratings else { continue };
            let wrong = match self {
                Class::FunctionGenerator => ratings.only_for_supplies(),
                Class::SourceMeasureUnit => ratings.only_for_generators(),
                _ => ratings.only_for_generators().or(ratings.only_for_units()),
            };
            if let Some(wrong) = wrong {
                return Err(format!(
                    "a simulated {self} has no \"{wrong}\" in \"ratings\""
                ));
            }
        }
        Ok(())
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
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
#[schemars(rename = "Limits")]
pub struct StatedLimits {
    /// 60 V if not stated, or 42 V for a function generator. For the latter, it
    /// applies to the highest and to the lowest value of the signal.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Volt")]
    pub voltage: Option<Volt>,
    /// Limit for negative voltages of a source measure unit, without the sign:
    /// 5 V allows down to -5 V. If not stated, no negative voltage is allowed.
    // @relation(SAF-025, scope=line)
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Volt")]
    pub negative_voltage: Option<Volt>,
    /// For a source measure unit, it applies to both directions.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ampere")]
    pub current: Option<Ampere>,
    /// Limit for the current that flows into `+` of a source measure unit, instead
    /// of `current`.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ampere")]
    pub current_in: Option<Ampere>,
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Watt")]
    pub power: Option<Watt>,
    /// Lowest voltage of a source at a source measure unit, such as a battery,
    /// without the sign. Below it, the output must not absorb power.
    // @relation(SAF-028, scope=line)
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Volt")]
    pub lowest_voltage: Option<Volt>,
    /// What DenLab otherwise refuses at a source measure unit, because it can
    /// damage a battery.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub allow: Vec<Permission>,
}

/// Something that can damage a battery at a source measure unit.
// @relation(SAF-028, scope=class)
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// The output may absorb power down to 0 V. Only for sources that this cannot
    /// damage, never for a battery.
    AbsorbWithoutLowestVoltage,
    /// The output may be switched on although it is perhaps not disconnected
    /// while it is off.
    NotDisconnectedWhenOff,
    /// The output may discharge although nothing stops it if the connection to the
    /// instrument is lost.
    DischargeWithoutOwnProtection,
}

impl StatedLimits {
    /// Whether the lowest voltage makes sense.
    ///
    /// @relation(SAF-028, scope=function)
    fn check_lowest(&self) -> Result<(), String> {
        let Some(lowest) = self.lowest_voltage else {
            return Ok(());
        };
        let highest = self.voltage.unwrap_or(DEFAULT_VOLTAGE_LIMIT);
        if lowest.0 <= 0.0 || lowest.0 >= highest.0 {
            return Err(format!(
                "\"lowest_voltage\" must be more than 0 V and less than the limit \"voltage\" of \
                 {highest}"
            ));
        }
        if self.allow.contains(&Permission::AbsorbWithoutLowestVoltage) {
            return Err(
                "\"allow\" must not contain \"absorb_without_lowest_voltage\" together with a \
                 \"lowest_voltage\""
                    .into(),
            );
        }
        Ok(())
    }

    /// The limits that apply to an output of this class.
    ///
    /// @relation(SAF-002, INS-029, scope=function)
    fn of(self, class: Class) -> Limits {
        let default = match class {
            Class::FunctionGenerator => DEFAULT_SIGNAL_LIMIT,
            _ => DEFAULT_VOLTAGE_LIMIT,
        };
        Limits {
            voltage: self.voltage.unwrap_or(default),
            negative_voltage: self.negative_voltage,
            current: self.current,
            current_in: self.current_in.or(self.current),
            power: self.power,
            absorbs: class.is_a(Class::SourceMeasureUnit),
            lowest_voltage: self.lowest_voltage,
            allow: self.allow,
        }
    }
}

/// Limits that apply to an output.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub voltage: Volt,
    /// Without the sign. `None`: no negative voltage is allowed.
    pub negative_voltage: Option<Volt>,
    /// Out of `+`.
    pub current: Option<Ampere>,
    /// Into `+`.
    pub current_in: Option<Ampere>,
    pub power: Option<Watt>,
    /// Whether the output may absorb power.
    pub absorbs: bool,
    /// While the output absorbs power, without the sign.
    pub lowest_voltage: Option<Volt>,
    pub allow: Vec<Permission>,
}

impl Default for Limits {
    fn default() -> Self {
        StatedLimits::default().of(Class::PowerSupply)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct Simulation {
    /// Resistance of the load at the output. No load if not stated.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ohm")]
    pub load: Option<Ohm>,
    /// Only for a source measure unit: voltage of a source behind the `load`, such
    /// as a battery with this internal resistance.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Volt")]
    pub source: Option<Volt>,
    /// Ratings of the instrument. It accepts every value if not stated.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "SimulatedRatings")]
    pub ratings: Option<SimulatedRatings>,
    /// All outputs of an instrument with several ones. If not stated, it has
    /// those that the setup uses.
    #[serde(
        deserialize_with = "unique_outputs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    #[schemars(extend("minProperties" = 1, "propertyNames" = {"pattern": "^[a-z0-9][a-z0-9_-]*$"}))]
    pub outputs: BTreeMap<String, SimulatedOutput>,
    /// All functions of an instrument with several ones. If not stated, it has
    /// those that the setup uses.
    #[serde(
        deserialize_with = "unique_functions",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    #[schemars(extend("minProperties" = 1, "propertyNames" = {"pattern": "^[a-z0-9][a-z0-9_-]*$"}))]
    pub functions: BTreeMap<String, SimulatedFunction>,
    /// Highest power of all outputs together. Unknown if not stated.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Watt")]
    pub total_power: Option<Watt>,
    /// Terminals of different outputs that are connected inside the instrument,
    /// such as `[[ch1.-, ch2.-]]`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub connected_terminals: Vec<Vec<String>>,
}

/// One of several functions of a simulated instrument.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SimulatedFunction {
    pub class: Class,
    /// Resistance of the load at the output. No load if not stated.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Ohm")]
    pub load: Option<Ohm>,
    /// Only for a source measure unit: voltage of a source behind the `load`, such
    /// as a battery with this internal resistance.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Volt")]
    pub source: Option<Volt>,
    /// Ratings of the output. It accepts every value if not stated.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "SimulatedRatings")]
    pub ratings: Option<SimulatedRatings>,
    /// All outputs of a function with several ones. If not stated, it has those
    /// that the setup uses, or one without a name.
    #[serde(
        default,
        deserialize_with = "unique_outputs",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    #[schemars(extend("minProperties" = 1, "propertyNames" = {"pattern": "^[a-z0-9][a-z0-9_-]*$"}))]
    pub outputs: BTreeMap<String, SimulatedOutput>,
}

/// One of several outputs of a simulated instrument.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SimulatedOutput {
    /// Resistance of the load at the output. No load if not stated.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ohm")]
    pub load: Option<Ohm>,
    /// Only for a source measure unit: voltage of a source behind the `load`, such
    /// as a battery with this internal resistance.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Volt")]
    pub source: Option<Volt>,
    /// Ratings of the output. It accepts every value if not stated.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "SimulatedRatings")]
    pub ratings: Option<SimulatedRatings>,
}

/// Highest values of a simulated instrument. One that is not stated is unknown.
#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, default)]
pub struct SimulatedRatings {
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Volt")]
    pub voltage: Option<Volt>,
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ampere")]
    pub current: Option<Ampere>,
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Watt")]
    pub power: Option<Watt>,
    /// Of a source measure unit: highest negative voltage without the sign, highest
    /// current into `+` and highest power that it can absorb.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Volt")]
    pub negative_voltage: Option<Volt>,
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ampere")]
    pub current_in: Option<Ampere>,
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Watt")]
    pub power_in: Option<Watt>,
    /// The only voltages that the output can have, instead of `voltage`. If it
    /// has several fixed ones, the highest one is selected, but the instrument
    /// does not say which.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub voltages: Vec<Volt>,
    /// The voltage cannot be set by DenLab.
    pub fixed_voltage: bool,
    /// The current cannot be set by DenLab. It is limited to `current`.
    pub fixed_current: bool,
    /// The instrument does not measure this output.
    pub not_measured: bool,
    /// The instrument has no thresholds for OCP and OPP.
    pub without_thresholds: bool,
    /// Only for a source measure unit: it switches off by itself below the lowest
    /// voltage while it absorbs power.
    pub undervoltage_protection: bool,
    /// Only for a source measure unit: it cannot hold a set current.
    pub without_set_current: bool,
    /// The output is always on, because DenLab cannot switch it.
    pub not_switchable: bool,
    /// What the output does while it is switched off. Disconnected if not stated.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "stated")]
    #[schemars(with = "WhenOff")]
    pub when_off: Option<WhenOff>,
    /// The output must not be switched on while a voltage from outside is applied
    /// to it.
    pub no_external_voltage: bool,
    /// Names of the other outputs that only switch together with this one. Each
    /// of them must name all others.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub switched_with: Vec<String>,
    /// Highest frequency of a function generator.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Hertz")]
    pub frequency: Option<Hertz>,
    /// Impedance of the output of a function generator. 50 Ohm if not stated.
    #[serde(deserialize_with = "stated", skip_serializing_if = "Option::is_none")]
    #[schemars(with = "Ohm")]
    pub output_impedance: Option<Ohm>,
}

impl SimulatedRatings {
    /// Something stated that a function generator does not have.
    fn only_for_supplies(&self) -> Option<&'static str> {
        [
            (self.current.is_some(), "current"),
            (self.power.is_some(), "power"),
            (self.negative_voltage.is_some(), "negative_voltage"),
            (self.current_in.is_some(), "current_in"),
            (self.power_in.is_some(), "power_in"),
            (!self.voltages.is_empty(), "voltages"),
            (self.fixed_voltage, "fixed_voltage"),
            (self.fixed_current, "fixed_current"),
            (self.not_measured, "not_measured"),
            (self.without_thresholds, "without_thresholds"),
            (self.undervoltage_protection, "undervoltage_protection"),
            (self.without_set_current, "without_set_current"),
            (self.when_off.is_some(), "when_off"),
            (self.no_external_voltage, "no_external_voltage"),
        ]
        .into_iter()
        .find_map(|(stated, name)| stated.then_some(name))
    }

    /// Something stated that only a source measure unit has.
    fn only_for_units(&self) -> Option<&'static str> {
        [
            (self.negative_voltage.is_some(), "negative_voltage"),
            (self.current_in.is_some(), "current_in"),
            (self.power_in.is_some(), "power_in"),
            (self.undervoltage_protection, "undervoltage_protection"),
            (self.without_set_current, "without_set_current"),
        ]
        .into_iter()
        .find_map(|(stated, name)| stated.then_some(name))
    }

    /// Something stated that only a function generator has.
    fn only_for_generators(&self) -> Option<&'static str> {
        [
            (self.frequency.is_some(), "frequency"),
            (self.output_impedance.is_some(), "output_impedance"),
        ]
        .into_iter()
        .find_map(|(stated, name)| stated.then_some(name))
    }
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
                if name == DUT || name == ADAPTER {
                    return Err(serde::de::Error::custom(match &name[..] {
                        DUT => "\"dut\" is the device under test",
                        _ => "\"adapter\" is the test adapter",
                    }));
                }
                let new: Instrument = m.next_value()?;
                new.check()
                    .map_err(|e| serde::de::Error::custom(format!("\"{name}\": {e}")))?;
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

fn unique_outputs<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    unique(deserializer, "output")
}

fn unique_functions<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    unique(deserializer, "function")
}

/// Without this, the last of two outputs or functions with the same name would
/// win.
fn unique<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
    what: &'static str,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Visitor<T>(&'static str, std::marker::PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "{}s by name", self.0)
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut map = BTreeMap::new();
            while let Some(name) = m.next_key_seed(NewName(&map))? {
                map.insert(name, m.next_value()?);
            }
            match map.is_empty() {
                true => {
                    let what = self.0;
                    Err(serde::de::Error::custom(format!("there is no {what}")))
                }
                false => Ok(map),
            }
        }
    }
    deserializer.deserialize_map(Visitor(what, std::marker::PhantomData))
}

/// Whether an instrument, a function or an output can have this name.
pub fn is_name(name: &str) -> bool {
    let valid = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    name.starts_with(valid) && name.chars().all(|c| valid(c) || "-_".contains(c))
}

/// Reads the name of an instrument or output that is not in the map yet. Names are used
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
        f.write_str("a name")
    }
    fn visit_str<E: serde::de::Error>(self, name: &str) -> Result<String, E> {
        if !is_name(name) {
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
            let terminals = instrument.terminals();
            let Some((_, class)) = terminals.iter().find(|(own, _)| own == terminal) else {
                let terminals = terminals.into_iter().map(|(own, _)| own);
                return Err(E::custom(format!(
                    "\"{owner}\" has no terminal \"{terminal}\", only {}",
                    Vec::from_iter(terminals).join(", ")
                )));
            };
            // Several inputs may measure the same signal, and the outputs of one
            // instrument may be joined with each other.
            let (output, terminal) = match terminal.rsplit_once('.') {
                Some((output, terminal)) => (format!("{owner}.{output}."), terminal),
                None => (format!("{owner}."), terminal),
            };
            let shorts =
                |t: &str| t != terminal && (class.has_output() || [t, terminal].contains(&"GND"));
            let others = class.terminals().iter().filter(|t| shorts(t));
            let mut others = others.map(|t| format!("{output}{t}"));
            if let Some(other) = others.find(|other| nets.used.get(other) == Some(&net)) {
                return Err(E::custom(format!(
                    "the net \"{net}\" shorts {other} and {text}"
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
        let mut setup: Setup = serde_yaml_ng::from_str(text).map_err(place)?;
        let instruments = setup.instruments.iter();
        setup.outputs = instruments
            .flat_map(|(name, instrument)| instrument.supplies(name))
            .collect();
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
        let limits = &setup.outputs["supply"].limits;
        assert_eq!(limits.voltage, Volt(60.0));
        assert_eq!(limits.current, None);
    }

    /// @relation(MOD-014, scope=function)
    #[test]
    fn outputs_have_limits_and_terminals_of_their_own() {
        let setup = |supply: &str, nets: &str| {
            read(&format!(
                "instruments:\n  supply: {{class: PowerSupply, driver: simulated, {supply}}}\n\
                 connections: {{{nets}}}\n"
            ))
        };
        let two = "outputs: {ch1: {limits: {voltage: 5 V}}, ch2: {}}";
        let nets = "a: [supply.ch1.+, dut.A], b: [supply.ch2.+, dut.B], \
                    ground: [supply.ch1.-, supply.ch2.-, dut.GND]";
        let outputs = setup(two, nets).unwrap().outputs;
        assert_eq!(Vec::from_iter(outputs.keys()), ["supply.ch1", "supply.ch2"]);
        assert_eq!(outputs["supply.ch1"].limits.voltage, Volt(5.0));
        assert_eq!(outputs["supply.ch2"].limits.voltage, Volt(60.0));
        for (supply, nets, reason) in [
            (
                two,
                "a: [supply.+, dut.A]",
                "has no terminal \"+\", only ch1.+",
            ),
            (two, "a: [supply.ch3.+, dut.A]", "has no terminal \"ch3.+\""),
            (
                two,
                "a: [supply.ch1.+, supply.ch1.-]",
                "shorts supply.ch1.+",
            ),
            ("outputs: {ch1: {}, ch1: {}}", "", "used twice"),
            ("outputs: {}", "", "there is no output"),
            ("outputs: {CH1: {}}", "", "is not valid"),
            (
                "outputs: {ch1: {}}, limits: {}",
                "",
                "\"limits\" of its own",
            ),
            (
                "outputs: {ch1: {}}, simulation: {load: 1 Ohm}",
                "",
                "belong to",
            ),
        ] {
            let error = setup(supply, nets).unwrap_err();
            assert!(error.contains(reason), "{supply}, {nets}: {error}");
        }
    }

    /// @relation(MOD-015, scope=function)
    #[test]
    fn functions_have_classes_limits_and_terminals_of_their_own() {
        let setup = |combo: &str, nets: &str| {
            read(&format!(
                "instruments:\n  combo: {{driver: simulated, {combo}}}\n\
                 connections: {{{nets}}}\n"
            ))
        };
        let two = "functions: {scope: {class: Oscilloscope}, \
                   supply: {class: PowerSupply, outputs: {ch1: {limits: {voltage: 5 V}}, ch2: {}}}, \
                   aux: {class: PowerSupply, limits: {current: 1 A}}}";
        let nets = "a: [combo.supply.ch1.+, combo.scope.CH1, combo.scope.CH2, dut.A], \
                    b: [combo.aux.+, dut.B], ground: [combo.supply.ch1.-, combo.scope.GND]";
        let simulated = "simulation: {functions: {aux: {class: PowerSupply, load: 5 Ohm}}}";
        let outputs = setup(&format!("{two}, {simulated}"), nets).unwrap().outputs;
        let names = [
            "combo.aux",
            "combo.scope",
            "combo.supply.ch1",
            "combo.supply.ch2",
        ];
        assert_eq!(Vec::from_iter(outputs.keys()), names);
        let aux = &outputs["combo.aux"];
        assert_eq!((&aux.output[..], &aux.function[..]), ("aux", "aux"));
        assert_eq!(aux.limits.current, Some(Ampere(1.0)));
        assert_eq!(aux.load, Some(Ohm(5.0)));
        let first = &outputs["combo.supply.ch1"];
        assert_eq!(
            (&first.output[..], &first.function[..]),
            ("supply.ch1", "supply")
        );
        assert_eq!(first.limits.voltage, Volt(5.0));
        assert_eq!(outputs["combo.scope"].class, Class::Oscilloscope);
        for (combo, nets, reason) in [
            (two, "a: [combo.+, dut.A]", "no terminal \"+\", only aux.+"),
            (two, "a: [combo.scope.+, dut.A]", "no terminal \"scope.+\""),
            (two, "a: [combo.aux.+, combo.aux.-]", "shorts combo.aux.+"),
            (
                two,
                "a: [combo.scope.CH1, combo.scope.GND]",
                "shorts combo.scope.CH1",
            ),
            ("limits: {}", "", "needs a \"class\", or \"functions\""),
            ("functions: {}", "", "there is no function"),
            (
                "functions: {a: {class: PowerSupply}, a: {class: PowerSupply}}",
                "",
                "used twice",
            ),
            ("functions: {a: {}}", "", "missing field `class`"),
            (
                "functions: {a: {class: Oscilloscope, limits: {}}}",
                "",
                "the function \"a\": it has no output",
            ),
            (
                "class: PowerSupply, functions: {a: {class: PowerSupply}}",
                "",
                "of its own",
            ),
            (
                "limits: {}, functions: {a: {class: PowerSupply}}",
                "",
                "of its own",
            ),
            (
                "functions: {a: {class: PowerSupply}}, simulation: {load: 1 Ohm}",
                "",
                "belong to one of its",
            ),
            (
                "functions: {a: {class: PowerSupply, outputs: {b: {}}}}, \
                 simulation: {functions: {a: {class: PowerSupply, load: 1 Ohm}}}",
                "",
                "with several outputs",
            ),
            (
                "functions: {a: {class: PowerSupply}}, \
                 simulation: {functions: {a: {class: Oscilloscope, outputs: {b: {}}}}}",
                "",
                "the simulated function \"a\"",
            ),
        ] {
            let error = setup(combo, nets).unwrap_err();
            assert!(error.contains(reason), "{combo}, {nets}: {error}");
        }
    }

    /// @relation(INS-022, SAF-025, scope=function)
    #[test]
    fn source_measure_unit_has_limits_for_both_signs() {
        let setup = |class: &str, rest: &str| {
            read(&format!(
                "instruments:\n  smu: {{class: {class}, driver: simulated, {rest}}}\n"
            ))
        };
        let smu = |rest: &str| setup("SourceMeasureUnit", rest);
        let limits = |rest: &str| smu(rest).unwrap().outputs["smu"].limits.clone();
        let stated = limits("limits: {negative_voltage: 5 V, current: 2 A, current_in: 1 A}");
        assert_eq!(stated.negative_voltage, Some(Volt(5.0)));
        assert_eq!(stated.current_in, Some(Ampere(1.0)));
        let default = limits("limits: {current: 2 A}");
        assert_eq!(default.negative_voltage, None);
        assert_eq!(default.current_in, Some(Ampere(2.0)));
        for limit in [
            "negative_voltage: 5 V",
            "current_in: 1 A",
            "lowest_voltage: 5 V",
            "allow: [not_disconnected_when_off]",
        ] {
            let error = setup("PowerSupply", &format!("limits: {{{limit}}}")).unwrap_err();
            assert!(error.contains("only a SourceMeasureUnit"), "{error}");
        }
        // @relation(SAF-028, scope=line)
        for (limits, reason) in [
            ("lowest_voltage: 0 V", "more than 0 V"),
            ("lowest_voltage: 60 V", "less than the limit"),
            (
                "lowest_voltage: 5 V, allow: [absorb_without_lowest_voltage]",
                "together",
            ),
        ] {
            let error = smu(&format!("limits: {{{limits}}}")).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        smu("simulation: {load: 1 Ohm, source: 12 V}").unwrap();
        for (class, simulation, reason) in [
            ("SourceMeasureUnit", "source: 12 V", "needs a \"load\""),
            (
                "SourceMeasureUnit",
                "source: 12 V, load: 0 Ohm",
                "needs a \"load\"",
            ),
            (
                "PowerSupply",
                "source: 12 V, load: 1 Ohm",
                "only a simulated",
            ),
            ("PowerSupply", "ratings: {power_in: 5 W}", "no \"power_in\""),
            (
                "SourceMeasureUnit",
                "ratings: {frequency: 5 Hz}",
                "no \"frequency\"",
            ),
            (
                "SourceMeasureUnit",
                "source: 12 V, outputs: {a: {}}",
                "belong to \"outputs\"",
            ),
        ] {
            let error = setup(class, &format!("simulation: {{{simulation}}}")).unwrap_err();
            assert!(error.contains(reason), "{simulation}: {error}");
        }
    }

    /// @relation(SAF-002, INS-029, INS-031, scope=function)
    #[test]
    fn function_generator_has_limits_of_its_own() {
        let setup = |rest: &str| {
            read(&format!(
                "instruments:\n  gen: {{driver: simulated, {rest}}}\n"
            ))
        };
        let gen = "class: FunctionGenerator";
        let outputs = setup(gen).unwrap().outputs;
        assert_eq!(outputs["gen"].limits.voltage, Volt(42.0));
        assert_eq!(outputs["gen"].signal_load, None);
        let stated = "outputs: {a: {limits: {voltage: 60 V}, load: 50 Ohm}, b: {}}";
        let outputs = setup(&format!("{gen}, {stated}")).unwrap().outputs;
        assert_eq!(outputs["gen.a"].limits.voltage, Volt(60.0));
        assert_eq!(outputs["gen.a"].signal_load, Some(Ohm(50.0)));
        assert_eq!(outputs["gen.b"].limits.voltage, Volt(42.0));
        for (wrong, reason) in [
            (
                "class: FunctionGenerator, limits: {current: 1 A}",
                "only limit the voltage",
            ),
            ("class: FunctionGenerator, load: 0 Ohm", "more than 0 Ohm"),
            (
                "class: FunctionGenerator, load: 50 Ohm, outputs: {a: {}}",
                "of its own",
            ),
            (
                "class: PowerSupply, load: 50 Ohm",
                "only a function generator",
            ),
            (
                "class: PowerSupply, outputs: {a: {load: 1 Ohm}}",
                "only a function generator",
            ),
            (
                "load: 1 Ohm, functions: {a: {class: PowerSupply}}",
                "of its own",
            ),
            (
                "functions: {a: {class: Oscilloscope, load: 1 Ohm}}",
                "only a function generator",
            ),
            (
                "class: FunctionGenerator, simulation: {load: 50 Ohm}",
                "belongs beside \"limits\"",
            ),
            (
                "class: FunctionGenerator, simulation: {ratings: {current: 1 A}}",
                "has no \"current\"",
            ),
            (
                "class: PowerSupply, simulation: {ratings: {frequency: 1 Hz}}",
                "has no \"frequency\"",
            ),
        ] {
            let error = setup(wrong).unwrap_err();
            assert!(error.contains(reason), "{wrong}: {error}");
        }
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
        let limits = &setup.outputs["supply"].limits;
        assert_eq!(limits.current, Some(Ampere(0.5)));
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
            ("  x: [b.+, b.OUT]\n", 8, "no terminal \"OUT\", only +, -"),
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
            "instruments: {scope: {class: Oscilloscope, driver: simulated, limits: {voltage: 60 V}}}",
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
