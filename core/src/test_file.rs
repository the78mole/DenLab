//! The test file: steps with signals at the terminals of the device under
//! test, and what they do over time.
//!
//! @relation(TST-001, TST-002, TST-032, scope=file)

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::driver::Values;
use crate::setup::{place, stated, Class, Limits, Setup};
use crate::units::{Ampere, Ohm, Second, Volt};

/// Test for DenLab, in YAML or JSON. It names no commands of instruments, so
/// it also runs with other ones.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(title = "DenLab test")]
pub struct Test {
    /// Name to show, such as "Relay board, power-up".
    pub name: String,
    /// The steps in their order.
    #[schemars(length(min = 1))]
    pub steps: Vec<Step>,
}

/// Part of a test with a time of its own. Its signals begin and end with it.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Step {
    /// Name to show, such as "Input voltage rises".
    pub name: String,
    /// At its end, the outputs of all signals are switched off.
    pub duration: Second,
    /// Signals by name.
    #[serde(deserialize_with = "unique")]
    #[schemars(extend("minProperties" = 1))]
    pub signals: BTreeMap<String, Signal>,
    /// Where the step waits for a measured value, in the order of time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wait_until: Vec<Wait>,
    /// What is measured if the device under test is good.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expected: Vec<Expected>,
    /// How the device under test behaves in a simulation, by name. An empty
    /// one says that nothing is connected. Without a model, a simulation does
    /// not evaluate the expected values.
    #[serde(
        default,
        deserialize_with = "stated_models",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Models")]
    pub model: Option<Models>,
    /// Other models by name, for example of a device under test with a fault.
    /// A simulation also runs the step with each of them.
    #[serde(
        default,
        deserialize_with = "unique",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub variants: BTreeMap<String, Variant>,
}

/// Parts of the device under test in a simulation, by name.
pub type Models = BTreeMap<String, Model>;

/// Another model for a step. It shows whether the expected values find a fault.
///
/// @relation(TST-013, scope=class)
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Variant {
    /// What the step has to do with this model.
    pub must: Must,
    /// As the model of the step, which it replaces.
    #[serde(deserialize_with = "unique")]
    pub model: Models,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Must {
    /// All measured values are as expected.
    Pass,
    /// At least one measured value is not as expected.
    Fail,
}

impl fmt::Display for Must {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
        })
    }
}

/// Limits for everything that is measured at a signal in a part of the step.
///
/// @relation(TST-001, scope=class)
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("anyOf" = [{"required": ["voltage"]}, {"required": ["current"]}]))]
pub struct Expected {
    /// Name of a signal of this step.
    pub signal: String,
    /// Beginning in the step. Leave time for the values to settle.
    pub from: Second,
    /// End in the step.
    pub to: Second,
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<Volt>")]
    pub voltage: Option<Range<Volt>>,
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<Ampere>")]
    pub current: Option<Range<Ampere>>,
}

/// The step waits here until a measured value is within a range. Meanwhile, its
/// time stands still and its outputs keep their settings.
///
/// @relation(TST-039, TST-040, scope=class)
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("oneOf" = [{"required": ["voltage"]}, {"required": ["current"]}]))]
pub struct Wait {
    /// Time in the step. Events at the same time come first.
    pub at: Second,
    /// Name of a signal of this step, at which is measured.
    pub signal: String,
    /// Either the voltage or the current.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<Volt>")]
    pub voltage: Option<Range<Volt>>,
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<Ampere>")]
    pub current: Option<Range<Ampere>>,
    /// How long all measurements must be within the range, at least two of
    /// them. Without it, one measurement is enough.
    #[serde(
        default,
        rename = "for",
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Second")]
    pub hold: Option<Second>,
    /// Longest waiting time. After that, the step has failed.
    pub timeout: Second,
}

/// Lowest and highest value that is good. At least one of them.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields, bound(deserialize = "T: Deserialize<'de>"))]
#[schemars(extend("minProperties" = 1))]
pub struct Range<T> {
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "T")]
    pub min: Option<T>,
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "T")]
    pub max: Option<T>,
}

/// Part of the device under test in a simulation, between two terminals. The
/// names come from STD (IEEE 1641).
///
/// @relation(TST-011, TST-012, scope=class)
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Model {
    #[serde(rename = "type")]
    pub kind: ModelKind,
    /// The same terminals as those of a signal.
    pub hi: String,
    pub lo: String,
    pub resistance: Ohm,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModelKind {
    /// A resistor.
    Load,
}

/// A signal between two terminals. The names `hi` and `lo` come from STD
/// (IEEE 1641).
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Signal {
    #[serde(rename = "type")]
    pub kind: Kind,
    /// Positive terminal, such as "dut.VIN".
    pub hi: String,
    /// Negative terminal, such as "dut.GND".
    pub lo: String,
    /// Name of the instrument in the setup, or of its output such as
    /// "supply.ch1". Only needed if more than one can provide the signal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<String>,
    /// What changes, in the order of time.
    #[schemars(length(min = 1))]
    pub events: Vec<Event>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// DC voltage with a current limit, from a power supply.
    DcSupply,
}

/// New settings at a time. Settings that are not stated stay as they are.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// Time since the beginning of the step.
    pub at: Second,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voltage: Option<Volt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_limit: Option<Ampere>,
    /// Whether the output is on. It is off until an event switches it on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<bool>,
    /// How voltage and current limit get from their last event to this one.
    #[serde(default, skip_serializing_if = "Transition::is_step")]
    pub transition: Transition,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    /// The old value stays until this event.
    #[default]
    Step,
    /// A ramp from the last event with this setting.
    Linear,
}

impl Transition {
    fn is_step(&self) -> bool {
        *self == Self::Step
    }
}

/// Without this, the last of two entries with the same name would win.
fn unique<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<BTreeMap<String, T>, D::Error> {
    struct Visitor<T>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for Visitor<T> {
        type Value = BTreeMap<String, T>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("entries by name")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut entries = BTreeMap::new();
            while let Some((name, entry)) = m.next_entry::<String, T>()? {
                if entries.contains_key(&name) {
                    let message = format!("\"{name}\" is there twice");
                    return Err(serde::de::Error::custom(message));
                }
                entries.insert(name, entry);
            }
            Ok(entries)
        }
    }
    d.deserialize_map(Visitor(PhantomData))
}

fn stated_models<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Models>, D::Error> {
    unique(d).map(Some)
}

impl Test {
    /// Reads a test. The error names file, line and reason.
    pub fn read(path: &Path) -> Result<Self, String> {
        let shown = path.display();
        let text = std::fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))?;
        Self::parse(&text).map_err(|e| format!("{shown}{e}"))
    }

    /// The error begins with the line, so that a path can be put before it.
    pub fn parse(text: &str) -> Result<Self, String> {
        serde_yaml_ng::from_str(text).map_err(place)
    }

    /// Checks the sequence, and with a setup the instruments and their limits.
    /// The error names step, signal and time.
    pub fn check(&self, setup: &Setup) -> Result<(), String> {
        if self.steps.is_empty() {
            return Err("the test has no step".into());
        }
        for step in &self.steps {
            step.check(setup)
                .map_err(|e| format!("step \"{}\": {e}", step.name))?;
        }
        Ok(())
    }

    /// The different set values of every instrument, with the place in the test.
    /// Both ends of a ramp can be valid and the values between them not, for
    /// example because of the power, so there are some of them too.
    pub fn values<'a>(&self, setup: &'a Setup) -> BTreeMap<&'a str, Vec<(String, Values)>> {
        let mut values: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for step in &self.steps {
            for (name, signal) in &step.signals {
                let Ok(instrument) = signal.instrument(setup) else {
                    continue;
                };
                let all = values.entry(instrument).or_default();
                let (mut last, mut before) = (0.0, None);
                for event in &signal.events {
                    let part = |part| last + (event.at.0 - last) * part as f64 / PARTS as f64;
                    let mut times: Vec<f64> = (1..PARTS).map(part).collect();
                    times.extend(signal.power_peak(last, event.at.0));
                    times.sort_by(f64::total_cmp);
                    // Calculated, it could be just before the event.
                    times.push(event.at.0);
                    for at in times.into_iter().map(Second) {
                        let Settings { volt, ampere, .. } = signal.settings(at.0);
                        if before.replace((volt, ampere)) != Some((volt, ampere)) {
                            let place =
                                format!("step \"{}\": signal \"{name}\": at {at}", step.name);
                            all.push((
                                place,
                                Values {
                                    volt,
                                    ampere,
                                    ..Default::default()
                                },
                            ));
                        }
                    }
                    last = event.at.0;
                }
            }
        }
        values
    }

    /// The times of a step at which its signals `used` are checked together.
    pub fn times(used: &[&Signal]) -> Vec<Second> {
        let mut events = Vec::from_iter(used.iter().flat_map(|s| &s.events).map(|e| e.at.0));
        events.sort_by(f64::total_cmp);
        let mut times = events.clone();
        for pair in events.windows(2) {
            let part = |part| pair[0] + (pair[1] - pair[0]) * part as f64 / PARTS as f64;
            times.extend((1..PARTS).map(part));
        }
        times.sort_by(f64::total_cmp);
        times.dedup();
        times.into_iter().map(Second).collect()
    }

    /// As YAML, with `notes` as comments at the beginning.
    pub fn yaml(&self, notes: &[String]) -> String {
        let comment = |note: &String| format!("# {}\n", note.replace(['\n', '\r'], " "));
        let comments: String = notes.iter().map(comment).collect();
        comments + &serde_yaml_ng::to_string(self).expect("a test is valid YAML")
    }
}

impl Step {
    fn check(&self, setup: &Setup) -> Result<(), String> {
        if self.duration.0 <= 0.0 {
            return Err("the duration must be more than 0 s".into());
        }
        if self.duration > LONGEST {
            return Err(format!("the duration must be at most {LONGEST}"));
        }
        if self.signals.is_empty() {
            return Err("there is no signal".into());
        }
        let mut used = BTreeMap::new();
        for (name, signal) in &self.signals {
            let error = |e| format!("signal \"{name}\": {e}");
            let instrument = signal.instrument(setup).map_err(error)?;
            if let Some(other) = used.insert(instrument, name) {
                return Err(error(format!(
                    "{instrument} already provides the signal \"{other}\""
                )));
            }
            let limits = &setup.outputs[instrument].limits;
            signal.check(self.duration, limits).map_err(error)?;
        }
        let mut before = None;
        for wait in &self.wait_until {
            let error = |e| format!("waiting at {}: {e}", wait.at);
            if before.is_some_and(|before| before >= wait.at) {
                return Err(error("it must be later than the one before".into()));
            }
            before = Some(wait.at);
            wait.check(self).map_err(error)?;
        }
        for expected in &self.expected {
            expected
                .check(self)
                .map_err(|e| format!("expected value for \"{}\": {e}", expected.signal))?;
        }
        self.model.iter().try_for_each(|m| self.check_models(m))?;
        for (name, variant) in &self.variants {
            let error = |e| format!("variant \"{name}\": {e}");
            if self.model.is_none() {
                return Err(error("the step itself has no model".into()));
            }
            if self.expected.is_empty() && self.wait_until.is_empty() {
                return Err(error("the step has no expected values".into()));
            }
            self.check_models(&variant.model).map_err(error)?;
        }
        Ok(())
    }

    fn check_models(&self, models: &Models) -> Result<(), String> {
        let mut places = Vec::new();
        for (name, model) in models {
            let error = |e| {
                Err(format!(
                    "model \"{name}\": {e} {} and {}",
                    model.hi, model.lo
                ))
            };
            let mut signals = self.signals.values();
            if !signals.any(|s| s.hi == model.hi && s.lo == model.lo) {
                return error("the step has no signal at");
            }
            if places.contains(&(&model.hi, &model.lo)) {
                return error("there is already another one at");
            }
            places.push((&model.hi, &model.lo));
        }
        Ok(())
    }
}

/// The resistance that a model has at a signal.
pub fn load(models: &Models, signal: &Signal) -> Option<f64> {
    let mut models = models.values();
    models
        .find(|model| model.hi == signal.hi && model.lo == signal.lo)
        .map(|model| model.resistance.0)
}

/// One year. The time of an event must stay a valid time of the computer.
const LONGEST: Second = Second(365.0 * 86400.0);

/// Into so many parts, the time between two events is divided to find the values
/// of a ramp.
const PARTS: usize = 20;

impl Expected {
    fn check(&self, step: &Step) -> Result<(), String> {
        if !step.signals.contains_key(&self.signal) {
            return Err("the step has no such signal".into());
        }
        if self.from >= self.to {
            return Err("\"from\" must be before \"to\"".into());
        }
        if self.to > step.duration {
            return Err(format!("the step ends at {}", step.duration));
        }
        if self.voltage.is_none() && self.current.is_none() {
            return Err("\"voltage\", \"current\" or both must be stated".into());
        }
        self.voltage.iter().try_for_each(Range::check)?;
        self.current.iter().try_for_each(Range::check)
    }
}

impl Wait {
    /// @relation(TST-039, TST-040, scope=function)
    fn check(&self, step: &Step) -> Result<(), String> {
        if !step.signals.contains_key(&self.signal) {
            return Err(format!("the step has no signal \"{}\"", self.signal));
        }
        if self.at > step.duration {
            return Err(format!("the step ends at {}", step.duration));
        }
        match (&self.voltage, &self.current) {
            (Some(voltage), None) => voltage.check()?,
            (None, Some(current)) => current.check()?,
            _ => return Err("either \"voltage\" or \"current\" must be stated".into()),
        }
        if self.timeout.0 <= 0.0 {
            return Err("\"timeout\" must be more than 0 s".into());
        }
        if self.timeout > LONGEST {
            return Err(format!("\"timeout\" must be at most {LONGEST}"));
        }
        if self.hold.is_some_and(|hold| hold.0 <= 0.0) {
            return Err("\"for\" must be more than 0 s".into());
        }
        if self.hold.is_some_and(|hold| hold >= self.timeout) {
            return Err("\"for\" must be less than \"timeout\"".into());
        }
        for (name, signal) in &step.signals {
            if let Some(end) = signal.ramp_across(self.at) {
                return Err(format!(
                    "the signal \"{name}\" has a linear transition until {end}, which must not \
                     go across it"
                ));
            }
        }
        Ok(())
    }
}

impl<T: PartialOrd + fmt::Display> Range<T> {
    fn check(&self) -> Result<(), String> {
        match (&self.min, &self.max) {
            (None, None) => Err("\"min\", \"max\" or both must be stated".into()),
            (Some(min), Some(max)) if min > max => Err(format!("{min} is more than {max}")),
            _ => Ok(()),
        }
    }
}

impl Signal {
    /// Address of the output that provides this signal: the one that is
    /// connected to both terminals.
    ///
    /// @relation(TST-002, scope=function)
    pub fn instrument<'a>(&self, setup: &'a Setup) -> Result<&'a str, String> {
        let joined = |terminal: &str, name: &str, own: &str| {
            let own = format!("{name}.{own}");
            let both = |net: &&Vec<String>| net.contains(&own) && net.iter().any(|t| t == terminal);
            match terminal.split_once('.') {
                Some((owner, _)) if setup.instruments.contains_key(owner) => own == terminal,
                _ => setup.connections.values().any(|net| both(&net)),
            }
        };
        let connected: Vec<&str> = setup
            .outputs
            .iter()
            .filter(|(_, output)| output.class.is_a(Class::PowerSupply))
            .map(|(name, _)| name.as_str())
            .filter(|name| joined(&self.hi, name, "+") && joined(&self.lo, name, "-"))
            .collect();
        let place = format!("{} and {}", self.hi, self.lo);
        match (&self.instrument, &connected[..]) {
            (Some(wanted), _) => connected
                .into_iter()
                .find(|name| name == wanted)
                .ok_or_else(|| format!("{wanted} is not connected with + and - to {place}")),
            (None, [one]) => Ok(one),
            (None, []) => Err(format!(
                "no power supply is connected with + and - to {place}"
            )),
            (None, several) => Err(format!(
                "\"instrument\" must say which one is used: {}",
                several.join(", ")
            )),
        }
    }

    fn check(&self, duration: Second, limits: &Limits) -> Result<(), String> {
        let mut before: Option<Second> = None;
        let (mut voltage, mut current) = (false, false);
        for event in &self.events {
            let error = |e: &str| format!("event at {}: {e}", event.at);
            if before.is_some_and(|before| before >= event.at) {
                return Err(error("it must be later than the one before"));
            }
            if event.at > duration {
                return Err(error(&format!("the step ends at {duration}")));
            }
            // Recordings of a source measure unit can contain one, but not a file.
            if event.voltage.is_some_and(|volt| volt.0 < 0.0) {
                return Err(error("a test cannot have negative voltages yet"));
            }
            let (new_voltage, new_current) =
                (event.voltage.is_some(), event.current_limit.is_some());
            if !new_voltage && !new_current {
                if event.output.is_none() {
                    return Err(error("it changes nothing"));
                }
                if event.transition == Transition::Linear {
                    return Err(error("an output cannot change linearly"));
                }
            }
            if event.transition == Transition::Linear
                && (new_voltage && !voltage || new_current && !current)
            {
                return Err(error("a linear transition needs an earlier value"));
            }
            voltage |= new_voltage;
            current |= new_current;
            if event.output == Some(true) && !(voltage && current) {
                return Err(error(
                    "voltage and current limit must be stated before the output is on",
                ));
            }
            before = Some(event.at);
        }
        if self.events.is_empty() {
            return Err("there is no event".into());
        }
        self.check_limits(limits)
    }

    /// End of a linear transition that begins before this time and ends after it.
    fn ramp_across(&self, time: Second) -> Option<Second> {
        let of = |is_stated: fn(&Event) -> bool| {
            let mut stated = self.events.iter().filter(|event| is_stated(event));
            let before = stated.clone().rfind(|event| event.at <= time)?;
            let next = stated.find(|event| event.at > time)?;
            let ramp = next.transition == Transition::Linear && before.at < time;
            ramp.then_some(next.at)
        };
        of(|event| event.voltage.is_some()).or_else(|| of(|event| event.current_limit.is_some()))
    }

    /// Between two events, voltage and current limit are straight lines. So
    /// their highest values are at the ends, that of the power may be between.
    ///
    /// @relation(TST-003, SAF-001, scope=function)
    fn check_limits(&self, limits: &Limits) -> Result<(), String> {
        for (i, event) in self.events.iter().enumerate() {
            let at = event.at.0;
            let check = |time: f64, volt, ampere| {
                limits
                    .check(volt, ampere)
                    .map_err(|e| format!("at {}: {e}", Second(time)))
            };
            let start = self.settings(at);
            check(at, start.volt, start.ampere)?;
            let Some(next) = self.events.get(i + 1).map(|next| next.at.0) else {
                break;
            };
            let end = self.settings_before(next);
            check(next, end.volt, end.ampere)?;
            if let Some(time) = self.power_peak(at, next) {
                let peak = self.settings(time);
                check(time, peak.volt, peak.ampere)?;
            }
        }
        Ok(())
    }

    /// When the power is highest between two events, if that is not at one of
    /// them.
    fn power_peak(&self, at: f64, next: f64) -> Option<f64> {
        let (start, end) = (self.settings(at), self.settings_before(next));
        let (v, a) = (start.volt?, start.ampere?);
        let (dv, da) = (end.volt? - v, end.ampere? - a);
        let peak = -(v * da + a * dv) / (2.0 * dv * da);
        (dv * da < 0.0 && peak > 0.0 && peak < 1.0).then_some(at + peak * (next - at))
    }

    /// What applies at a time in seconds.
    ///
    /// @relation(TST-032, scope=function)
    pub fn settings(&self, time: f64) -> Settings {
        self.settings_if(time, |event| event.at.0 <= time)
    }

    /// What applies directly before a time.
    fn settings_before(&self, time: f64) -> Settings {
        self.settings_if(time, |event| event.at.0 < time)
    }

    fn settings_if(&self, time: f64, reached: impl Fn(&Event) -> bool) -> Settings {
        let value = |get: fn(&Event) -> Option<f64>| {
            let mut values = self.events.iter().filter_map(|e| Some((e, get(e)?)));
            let mut last = None;
            loop {
                match (last, values.next()) {
                    (_, Some((event, value))) if reached(event) => last = Some((event.at.0, value)),
                    (Some((from, old)), Some((event, new)))
                        if event.transition == Transition::Linear =>
                    {
                        let part = (time - from) / (event.at.0 - from);
                        return Some(old + part * (new - old));
                    }
                    (last, _) => return last.map(|(_, value)| value),
                }
            }
        };
        let outputs = self.events.iter().filter(|e| reached(e));
        Settings {
            volt: value(|e| e.voltage.map(|v| v.0)),
            ampere: value(|e| e.current_limit.map(|a| a.0)),
            output_on: outputs
                .filter_map(|e| e.output)
                .next_back()
                .unwrap_or(false),
        }
    }
}

/// Settings of a signal at one time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    /// `None` before the first event that states it.
    pub volt: Option<f64>,
    pub ampere: Option<f64>,
    pub output_on: bool,
}

/// JSON Schema of the test file, as published in `schema/test.schema.json`.
pub fn schema() -> String {
    let schema = schemars::schema_for!(Test);
    serde_json::to_string_pretty(&schema).expect("the schema is valid JSON") + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETUP: &str = "
instruments:
  main: {class: PowerSupply, driver: simulated, limits: {voltage: 30 V, current: 2 A, power: 20 W}}
  relay: {class: PowerSupply, driver: simulated}
  spare: {class: PowerSupply, driver: simulated}
connections:
  vin: [main.+, adapter.X1, dut.VIN]
  coil: [relay.+, spare.+, dut.COIL]
  ground: [main.-, relay.-, spare.-, dut.GND]
";

    fn signal(events: &str) -> Signal {
        let text = format!("{{type: dc_supply, hi: dut.VIN, lo: dut.GND, events: [{events}]}}");
        serde_yaml_ng::from_str(&text).unwrap()
    }

    fn checked(signals: &[(&str, Signal)]) -> Result<(), String> {
        test(signals).check(&Setup::parse(SETUP).unwrap())
    }

    fn test(signals: &[(&str, Signal)]) -> Test {
        let signals = signals.iter().map(|(n, s)| (n.to_string(), s.clone()));
        Test {
            name: "Test".into(),
            steps: vec![Step {
                name: "One".into(),
                duration: Second(30.0),
                signals: signals.collect(),
                wait_until: vec![],
                expected: vec![],
                model: None,
                variants: BTreeMap::new(),
            }],
        }
    }

    const RAMP: &str = "{at: 0 s, voltage: 12 V, current_limit: 500 mA, output: true},
        {at: 5 s, current_limit: 800 mA}, {at: 10 s, voltage: 12 V},
        {at: 20 s, voltage: 24 V, transition: linear}, {at: 25 s, output: false}";

    /// The example of the requirement.
    ///
    /// @relation(TST-032, scope=function)
    #[test]
    fn voltage_rises_linearly_between_two_events() {
        let signal = signal(RAMP);
        let at = |time| {
            let Settings {
                volt,
                ampere,
                output_on,
            } = signal.settings(time);
            (volt.unwrap(), ampere.unwrap(), output_on)
        };
        assert_eq!(at(0.0), (12.0, 0.5, true));
        assert_eq!(at(5.0), (12.0, 0.8, true));
        assert_eq!(at(10.0), (12.0, 0.8, true));
        assert_eq!(at(15.0), (18.0, 0.8, true));
        assert_eq!(at(20.0), (24.0, 0.8, true));
        assert_eq!(at(29.0), (24.0, 0.8, false));
        assert_eq!(checked(&[("vin", signal)]), Ok(()));
    }

    #[test]
    fn oscilloscope_cannot_provide_a_signal() {
        let setup = "
instruments:
  scope: {class: Oscilloscope, driver: simulated}
connections:
  out: [scope.CH1, dut.VIN]
  ground: [scope.GND, dut.GND]
";
        let mut signal = signal(RAMP);
        (signal.hi, signal.lo) = ("scope.+".into(), "scope.-".into());
        signal
            .instrument(&Setup::parse(setup).unwrap())
            .unwrap_err();
    }

    /// @relation(TST-001, TST-002, scope=function)
    #[test]
    fn instrument_is_found_through_the_connections() {
        let setup = Setup::parse(SETUP).unwrap();
        let mut signal = signal(RAMP);
        assert_eq!(signal.instrument(&setup), Ok("main"));
        signal.instrument = Some("relay".into());
        let error = signal.instrument(&setup).unwrap_err();
        assert!(error.contains("relay is not connected"), "{error}");
        signal.hi = "dut.COIL".into();
        assert_eq!(signal.instrument(&setup), Ok("relay"));
        signal.instrument = None;
        let error = signal.instrument(&setup).unwrap_err();
        assert!(error.contains("relay, spare"), "{error}");
        // Without a device under test in the setup.
        (signal.hi, signal.lo) = ("spare.+".into(), "spare.-".into());
        assert_eq!(signal.instrument(&setup), Ok("spare"));
        (signal.hi, signal.lo) = ("dut.GND".into(), "dut.VIN".into());
        assert!(signal.instrument(&setup).is_err());
    }

    /// @relation(TST-035, scope=function)
    #[test]
    fn values_of_a_ramp_are_checked_too() {
        // The current changes while the voltage rises.
        let events = "{at: 0 s, voltage: 10 V, current_limit: 2 A}, \
            {at: 5 s, current_limit: 1 A}, {at: 10 s, voltage: 20 V, transition: linear}, \
            {at: 20 s, output: false}";
        let setup = Setup::parse(SETUP).unwrap();
        let test = test(&[("a", signal(events))]);
        let values = &test.values(&setup)["main"];
        let at = |time: &str| {
            let end = format!(": at {time}");
            let (_, values) = values.iter().find(|(place, _)| place.ends_with(&end))?;
            Some((values.volt?, values.ampere?))
        };
        assert_eq!(at("0 s"), Some((10.0, 2.0)));
        assert_eq!(at("2.5 s"), Some((12.5, 2.0)));
        assert_eq!(at("5 s"), Some((15.0, 1.0)));
        assert_eq!(at("7.5 s"), Some((17.5, 1.0)));
        assert_eq!(at("10 s"), Some((20.0, 1.0)));
        // Nothing changes after that.
        assert_eq!(values.len(), 1 + 20 + 20);
    }

    /// @relation(TST-035, scope=function)
    #[test]
    fn values_of_the_last_event_are_always_checked() {
        // 0.2 + (0.9 - 0.2) is less than 0.9.
        let events = "{at: 0.2 s, voltage: 10 V, current_limit: 1 A}, \
            {at: 0.9 s, voltage: 20 V}";
        let setup = Setup::parse(SETUP).unwrap();
        let values = &test(&[("a", signal(events))]).values(&setup)["main"];
        assert_eq!(values.last().unwrap().1.volt, Some(20.0));
    }

    #[test]
    fn one_instrument_provides_one_signal() {
        let error = checked(&[("a", signal(RAMP)), ("b", signal(RAMP))]).unwrap_err();
        assert!(error.contains("already provides"), "{error}");
    }

    /// @relation(TST-003, scope=function)
    #[test]
    fn wrong_events_are_reported_with_their_time() {
        for (events, expected) in [
            ("", "no event"),
            ("{at: 1 s}", "event at 1 s: it changes nothing"),
            ("{at: 31 s, output: false}", "the step ends at 30 s"),
            (
                "{at: 1 s, output: false}, {at: 1 s, output: false}",
                "later",
            ),
            ("{at: 0 s, voltage: 5 V, output: true}", "must be stated"),
            (
                "{at: 1 s, voltage: 5 V, transition: linear}",
                "earlier value",
            ),
            ("{at: 0 s, output: false, transition: linear}", "linearly"),
            ("{at: 0 s, voltage: 31 V}", "at 0 s: 31 V"),
            // 10 V at 2 A and 20 V at 0.9 A are allowed, 15 V at 1.45 A not.
            (
                "{at: 0 s, voltage: 10 V, current_limit: 2 A},
                 {at: 10 s, voltage: 20 V, current_limit: 900 mA, transition: linear}",
                "limit",
            ),
            // The current limit falls only after the voltage has risen.
            (
                "{at: 0 s, voltage: 10 V, current_limit: 2 A},
                 {at: 10 s, voltage: 20 V, transition: linear}, {at: 11 s, current_limit: 1 A}",
                "at 10 s",
            ),
        ] {
            let error = checked(&[("vin", signal(events))]).unwrap_err();
            assert!(
                error.starts_with("step \"One\": signal \"vin\": "),
                "{error}"
            );
            assert!(error.contains(expected), "{error} instead of {expected}");
        }
    }

    /// @relation(TST-001, TST-011, TST-012, scope=function)
    #[test]
    fn expected_values_and_model_belong_to_a_signal() {
        let checked = |more: &str| {
            let text = format!(
                "name: a\nsteps:\n- {{name: b, duration: 30 s, signals: {{vin: {{type: dc_supply, \
                 hi: dut.VIN, lo: dut.GND, events: [{RAMP}]}}}}, {more}}}"
            );
            let test: Test = serde_yaml_ng::from_str(&text).map_err(|e| e.to_string())?;
            test.check(&Setup::parse(SETUP).unwrap())?;
            let step = &test.steps[0];
            let model = step.model.as_ref();
            Ok::<_, String>(model.and_then(|model| load(model, &step.signals["vin"])))
        };
        let load = "{type: load, hi: dut.VIN, lo: dut.GND, resistance: 48 Ohm}";
        let expected = "signal: vin, from: 1 s, to: 2 s";
        assert_eq!(
            checked(&format!(
                "model: {{relay: {load}}}, expected: [{{{expected}, current: {{max: 1 A}}}}]"
            )),
            Ok(Some(48.0))
        );
        assert_eq!(checked("model: {}"), Ok(None));
        for (more, reason) in [
            (
                "expected: [{signal: a, from: 1 s, to: 2 s, voltage: {min: 1 V}}]".into(),
                "no such signal",
            ),
            (
                "expected: [{signal: vin, from: 2 s, to: 2 s, voltage: {min: 1 V}}]".into(),
                "before",
            ),
            (
                "expected: [{signal: vin, from: 2 s, to: 31 s, voltage: {min: 1 V}}]".into(),
                "ends at 30 s",
            ),
            (format!("expected: [{{{expected}}}]"), "must be stated"),
            (
                format!("expected: [{{{expected}, voltage: {{}}}}]"),
                "must be stated",
            ),
            (
                format!("expected: [{{{expected}, voltage: {{min: }}}}]"),
                "invalid type",
            ),
            (
                format!("expected: [{{{expected}, voltage: {{min: 2 V, max: 1 V}}}}]"),
                "more than",
            ),
            (format!("model: {{a: {load}, b: {load}}}"), "another one"),
            (
                format!("model: {{a: {}}}", load.replace("VIN", "COIL")),
                "no signal at dut.COIL",
            ),
        ] {
            let error = checked(&more).unwrap_err();
            assert!(error.contains(reason), "{error} instead of {reason}");
        }
    }

    /// @relation(TST-039, TST-040, scope=function)
    #[test]
    fn wait_point_needs_one_range_and_no_ramp_across_it() {
        let checked = |wait: &str| {
            // Ramps from 1 s to 2 s and from 4 s to 6 s.
            let text = format!(
                "name: a\nsteps:\n- {{name: b, duration: 10 s, wait_until: [{wait}], signals: \
                 {{vin: {{type: dc_supply, hi: dut.VIN, lo: dut.GND, events: [\
                 {{at: 1 s, voltage: 5 V, current_limit: 1 A, output: true}}, \
                 {{at: 2 s, voltage: 6 V, transition: linear}}, \
                 {{at: 4 s, current_limit: 1 A}}, {{at: 5 s, output: true}}, \
                 {{at: 6 s, current_limit: 2 A, transition: linear}}]}}}}}}"
            );
            let test: Test = serde_yaml_ng::from_str(&text).map_err(|e| e.to_string())?;
            let again = serde_yaml_ng::from_str::<Test>(&test.yaml(&[])).unwrap();
            assert_eq!(again, test);
            test.check(&Setup::parse(SETUP).unwrap())
        };
        let wait = |at: &str, more: &str| {
            format!("{{at: {at}, signal: vin, timeout: 5 s, voltage: {{min: 4 V}}{more}}}")
        };
        for at in ["0 s", "1 s", "2 s", "3 s", "4 s", "6 s", "10 s"] {
            assert_eq!(checked(&wait(at, ", for: 1 s")), Ok(()), "{at}");
        }
        let base = "at: 3 s, signal: vin";
        for (wait, reason) in [
            (wait("1.5 s", ""), "linear transition until 2 s"),
            (wait("5 s", ""), "linear transition until 6 s"),
            (wait("11 s", ""), "ends at 10 s"),
            (wait("3 s", ", current: {min: 1 A}"), "either"),
            (format!("{{{base}, timeout: 5 s}}"), "either"),
            (format!("{{{base}, timeout: 5 s, current: {{}}}}"), "stated"),
            (format!("{{{base}, voltage: {{min: 1 V}}}}"), "`timeout`"),
            (
                format!("{{{base}, voltage: {{min: 1 V}}, timeout: 0 s}}"),
                "more than 0 s",
            ),
            (wait("3 s", ", for: 0 s"), "more than 0 s"),
            (wait("3 s", ", for: 5 s"), "less than"),
            (wait("3 s", "").replace("vin", "vout"), "no signal \"vout\""),
            (format!("{0}, {0}", wait("3 s", "")), "later"),
        ] {
            let error = checked(&wait).unwrap_err();
            assert!(error.contains(reason), "{error} instead of {reason}");
        }
    }

    /// @relation(TST-013, scope=function)
    #[test]
    fn variant_needs_a_model_of_the_step_and_expected_values() {
        let checked = |more: &str| {
            let text = format!(
                "name: a\nsteps:\n- {{name: b, duration: 30 s, signals: {{vin: {{type: dc_supply, \
                 hi: dut.VIN, lo: dut.GND, events: [{RAMP}]}}}}, {more}}}"
            );
            let test: Test = serde_yaml_ng::from_str(&text).map_err(|e| e.to_string())?;
            test.check(&Setup::parse(SETUP).unwrap())
        };
        let expected = "expected: [{signal: vin, from: 1 s, to: 2 s, current: {max: 1 A}}]";
        let open = "variants: {open: {must: fail, model: {}}}";
        assert_eq!(checked(&format!("model: {{}}, {expected}, {open}")), Ok(()));
        let elsewhere = "variants: {open: {must: pass, model: {a: {type: load, hi: dut.COIL, \
                         lo: dut.GND, resistance: 1 Ohm}}}}";
        let load = "a: {type: load, hi: dut.VIN, lo: dut.GND, resistance: 1 Ohm}";
        let models = format!("{{{load}, {load}}}");
        let twice = "variants: {open: {must: fail, model: {}}, open: {must: pass, model: {}}}";
        for (more, reason) in [
            (
                format!("{expected}, {open}"),
                "the step itself has no model",
            ),
            (format!("model: {{}}, {open}"), "no expected values"),
            (
                format!("model: {{}}, {expected}, {elsewhere}"),
                "variant \"open\": model \"a\": the step has no signal at",
            ),
            (format!("model: {{}}, {expected}, {twice}"), "there twice"),
            (
                format!("model: {models}, {expected}"),
                "\"a\" is there twice",
            ),
            (
                format!(
                    "model: {{}}, {expected}, variants: {{b: {{must: fail, model: {models}}}}}"
                ),
                "\"a\" is there twice",
            ),
            (
                format!("model: {{}}, {expected}, variants: {{open: {{model: {{}}}}}}"),
                "missing field `must`",
            ),
        ] {
            let error = checked(&more).unwrap_err();
            assert!(error.contains(reason), "{error} instead of {reason}");
        }
    }

    #[test]
    fn error_names_the_line() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("test.yaml");
        for (text, expected) in [
            (
                "name: a\nsteps:\n  - name: b\n    duration: 5\n    signals: {}\n",
                "test.yaml:4:15: ",
            ),
            (
                "name: a\nsteps:\n  - name: b\n    duration: 5 s\n    signals:\n      \
                 c: {type: dc_supply, hi: a, lo: b, events: []}\n      \
                 c: {type: dc_supply, hi: a, lo: b, events: []}\n",
                "there twice",
            ),
        ] {
            std::fs::write(&path, text).unwrap();
            let error = Test::read(&path).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
    }

    #[test]
    fn yaml_can_be_read_again() {
        let test = Test {
            name: "a: b # c".into(),
            steps: vec![Step {
                name: "yes".into(),
                duration: Second(0.25),
                signals: [("on".to_string(), signal(RAMP))].into(),
                wait_until: vec![],
                expected: vec![],
                model: Some(BTreeMap::new()),
                variants: [(
                    "open".to_string(),
                    Variant {
                        must: Must::Fail,
                        model: BTreeMap::new(),
                    },
                )]
                .into(),
            }],
        };
        let text = test.yaml(&["first\nsteps: []".into()]);
        assert!(text.starts_with("# first steps: []\n"), "{text}");
        assert_eq!(serde_yaml_ng::from_str::<Test>(&text).unwrap(), test);
    }

    #[test]
    fn schema_is_published() {
        let published = include_str!("../../schema/test.schema.json").replace("\r\n", "\n");
        assert_eq!(
            published,
            schema(),
            "denlab test schema > schema/test.schema.json"
        );
    }
}
