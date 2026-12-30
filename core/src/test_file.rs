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

use crate::capture;
use crate::driver::Values;
use crate::setup::{place, stated, Class, Limits, Setup};
use crate::signal::{self, Shape};
use crate::units::{Ampere, Hertz, Ohm, Second, ShortTime, SignedVolt, Volt};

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
    /// What an oscilloscope captures during the step, by name.
    #[serde(
        default,
        deserialize_with = "unique",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub captures: BTreeMap<String, Capture>,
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

/// Starts something together with a signal of the same step, by a trigger between
/// the instruments. DenLab chooses the path of the trigger.
///
/// @relation(SYN-006, scope=class)
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sync {
    /// Name of the signal. The event is the first time that its output is
    /// switched on.
    pub signal: String,
    /// Time from the event to the start.
    #[serde(default, skip_serializing_if = "ShortTime::is_zero")]
    pub delay: ShortTime,
    /// Largest error of this time. A path with a larger or an unknown error is
    /// then not used.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "ShortTime")]
    pub max_time_error: Option<ShortTime>,
}

/// One capture of an oscilloscope. While it waits for its trigger, the step goes
/// on.
///
/// @relation(TST-041, scope=class)
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    /// Time in the step. Events and a wait point at the same time come first.
    /// Either this or "sync" must be stated.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Second")]
    pub at: Option<Second>,
    /// The start of a signal triggers the capture. It is in the middle of the
    /// screen, a delay moves it to the left.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Sync")]
    pub sync: Option<Sync>,
    /// Time per division. The screen has 10 divisions.
    pub time_per_div: ShortTime,
    /// The places where is measured, by name.
    #[serde(deserialize_with = "unique")]
    #[schemars(extend("minProperties" = 1))]
    pub channels: BTreeMap<String, Channel>,
    /// Without it, the capture starts at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<Trigger>,
    /// Name of the oscilloscope in the setup. Only needed if more than one is
    /// connected.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instrument: Option<String>,
}

/// Voltage between two terminals that an oscilloscope captures.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    /// Terminal at a channel of the oscilloscope, such as "dut.OUT".
    pub hi: String,
    /// Terminal at its ground, such as "dut.GND".
    pub lo: String,
    /// Volts per division. The screen shows 0 V in its middle.
    pub volt_per_div: Volt,
    /// What the capture shows if the device under test is good.
    #[serde(default, skip_serializing_if = "Features::is_empty")]
    pub expected: Features,
}

/// Limits for what a waveform shows.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Features {
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<SignedVolt>")]
    pub minimum: Option<Range<SignedVolt>>,
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<SignedVolt>")]
    pub maximum: Option<Range<SignedVolt>>,
    /// Difference between maximum and minimum.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<Volt>")]
    pub peak_to_peak: Option<Range<Volt>>,
    /// Mean value over whole periods.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<SignedVolt>")]
    pub mean: Option<Range<SignedVolt>>,
    /// Effective value over whole periods, with the direct voltage.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<Volt>")]
    pub rms: Option<Range<Volt>>,
    /// Needs at least one whole period in the capture.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Range<Hertz>")]
    pub frequency: Option<Range<Hertz>>,
}

impl Features {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn check(&self) -> Result<(), String> {
        for range in [&self.minimum, &self.maximum, &self.mean] {
            range.iter().try_for_each(Range::check)?;
        }
        for range in [&self.peak_to_peak, &self.rms] {
            range.iter().try_for_each(Range::check)?;
        }
        self.frequency.iter().try_for_each(Range::check)
    }
}

/// When a capture starts.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Trigger {
    /// Name of a channel of this capture.
    pub channel: String,
    /// Voltage that the signal has to cross.
    pub level: SignedVolt,
    #[serde(default)]
    pub edge: Slope,
    /// Longest waiting time. After that, there is no capture. It is 2 s if it is
    /// not stated.
    #[serde(default = "default_timeout")]
    pub timeout: Second,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Slope {
    #[default]
    Rising,
    Falling,
}

fn default_timeout() -> Second {
    Second(capture::default_timeout())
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
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Model {
    /// A resistor.
    Load {
        /// The same terminals as those of a signal.
        hi: String,
        lo: String,
        resistance: Ohm,
    },
    /// Its output has the voltage of a signal, multiplied. In STD, that is an
    /// attenuator.
    Amplifier {
        /// Name of the signal of this step at its input.
        signal: String,
        /// Terminals of its output.
        hi: String,
        lo: String,
        /// Below 1, it attenuates. A negative one inverts, 0 is a dead output.
        gain: f64,
    },
}

impl Model {
    /// Its terminals `hi` and `lo`.
    fn terminals(&self) -> (&str, &str) {
        match self {
            Self::Load { hi, lo, .. } | Self::Amplifier { hi, lo, .. } => (hi, lo),
        }
    }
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
    /// Starts this signal together with another one. The times of its events then
    /// count from this start, and the first event switches its output on at 0 s.
    #[serde(
        default,
        deserialize_with = "stated",
        skip_serializing_if = "Option::is_none"
    )]
    #[schemars(with = "Sync")]
    pub sync: Option<Sync>,
    /// What changes, in the order of time.
    #[schemars(length(min = 1))]
    pub events: Vec<Event>,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// DC voltage with a current limit, from a power supply.
    DcSupply,
    /// Periodic voltage from a function generator.
    Waveform,
}

impl Kind {
    /// The class of instruments that provides it, and the terminals for `hi` and
    /// `lo`.
    fn provider(self) -> (Class, [&'static str; 2]) {
        match self {
            Self::DcSupply => (Class::PowerSupply, ["+", "-"]),
            Self::Waveform => (Class::FunctionGenerator, ["OUT", "GND"]),
        }
    }
}

/// New settings at a time. Settings that are not stated stay as they are.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Event {
    /// Time since the beginning of the step.
    pub at: Second,
    /// Of a `dc_supply`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voltage: Option<Volt>,
    /// Of a `dc_supply`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_limit: Option<Ampere>,
    /// Of a `waveform`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<Shape>,
    /// Of a `waveform`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frequency: Option<Hertz>,
    /// Peak value of a `waveform`, which is half of the peak-to-peak value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub amplitude: Option<Volt>,
    /// Direct voltage of a `waveform`. 0 V if it is never stated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<SignedVolt>,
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

impl Event {
    fn sets_dc(&self) -> bool {
        self.voltage.is_some() || self.current_limit.is_some()
    }

    fn sets_waveform(&self) -> bool {
        self.shape.is_some()
            || self.frequency.is_some()
            || self.amplitude.is_some()
            || self.offset.is_some()
    }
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
        for step in &self.timed()?.steps {
            step.check(setup)
                .map_err(|e| format!("step \"{}\": {e}", step.name))?;
        }
        Ok(())
    }

    /// The same test with the times in the step for everything that starts
    /// together with a signal. All other functions that need times expect this.
    ///
    /// @relation(SYN-006, SYN-011, scope=function)
    pub fn timed(&self) -> Result<Self, String> {
        let mut test = self.clone();
        for step in &mut test.steps {
            *step = step
                .timed()
                .map_err(|e| format!("step \"{}\": {e}", step.name))?;
        }
        Ok(test)
    }

    /// The signals of every function generator, with the place in the test.
    pub fn waveforms<'a>(
        &self,
        setup: &'a Setup,
    ) -> BTreeMap<&'a str, Vec<(String, signal::Signal)>> {
        let mut waveforms: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for step in &self.steps {
            for (name, signal) in &step.signals {
                let Ok(instrument) = signal.instrument(setup) else {
                    continue;
                };
                for Event { at, .. } in &signal.events {
                    if let Some(waveform) = signal.settings(at.0).signal {
                        let place = format!("step \"{}\": signal \"{name}\": at {at}", step.name);
                        let all = waveforms.entry(instrument).or_default();
                        all.push((place, waveform));
                    }
                }
            }
        }
        waveforms
    }

    /// The oscilloscopes that the test uses.
    pub fn oscilloscopes<'a>(&self, setup: &'a Setup) -> Result<Vec<&'a str>, String> {
        let mut names = Vec::new();
        for capture in self.steps.iter().flat_map(|step| step.captures.values()) {
            let (name, _) = capture.oscilloscope(setup)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        Ok(names)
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
                if signal.kind != Kind::DcSupply {
                    continue;
                }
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
    fn timed(&self) -> Result<Self, String> {
        let mut step = self.clone();
        for (name, signal) in &mut step.signals {
            if signal.sync.is_none() {
                continue;
            }
            let error = |e| format!("signal \"{name}\": {e}");
            let start = self.start(name, 0).map_err(error)?;
            for event in &mut signal.events {
                event.at.0 = time(start + event.at.0);
            }
        }
        for (name, capture) in &mut step.captures {
            let error = |e| format!("capture \"{name}\": {e}");
            let Some(sync) = &capture.sync else {
                capture.at.ok_or_else(|| error(NO_TIME.into()))?;
                continue;
            };
            if capture.at.is_some() || capture.trigger.is_some() {
                let reason = "with \"sync\", it has neither \"at\" nor \"trigger\"";
                return Err(error(reason.into()));
            }
            let start = self.start(&sync.signal, 0).map_err(error)?;
            capture.at = Some(Second(time(start + sync.delay.0)));
        }
        Ok(step)
    }

    /// Time in the step at which a signal starts, before `timed`. `followed`
    /// signals wait for it.
    fn start(&self, name: &str, followed: usize) -> Result<f64, String> {
        let signal = self.signals.get(name);
        let signal = signal.ok_or_else(|| format!("the step has no signal \"{name}\""))?;
        let Some(sync) = &signal.sync else {
            let start = signal.start();
            return start.ok_or_else(|| format!("the signal \"{name}\" is never switched on"));
        };
        if followed == self.signals.len() {
            return Err(format!("the signal \"{name}\" waits for itself"));
        }
        if !matches!(
            signal.events.first(),
            Some(Event {
                at: Second(0.0),
                output: Some(true),
                ..
            })
        ) {
            return Err(format!(
                "the first event of the signal \"{name}\" must switch its output on at 0 s, \
                 because the times count from its start"
            ));
        }
        Ok(time(self.start(&sync.signal, followed + 1)? + sync.delay.0))
    }

    /// The signal with which the start of this one is connected in the end.
    fn root<'a>(&'a self, mut name: &'a str) -> &'a str {
        while let Some(sync) = self.signals.get(name).and_then(|s| s.sync.as_ref()) {
            name = &sync.signal;
        }
        name
    }

    /// How much later than the middle of the screen a signal starts, if a trigger
    /// connects its start with the capture. After `timed`.
    ///
    /// @relation(SYN-010, scope=function)
    pub fn start_in(&self, capture: &Capture, signal: &str) -> Option<f64> {
        let sync = capture.sync.as_ref()?;
        let is_connected = self.root(&sync.signal) == self.root(signal);
        let start = is_connected.then(|| self.signals.get(signal)?.start())??;
        Some(start - capture.at?.0)
    }

    /// While the step waits, the time between an event and what it starts would
    /// not stand still.
    fn check_syncs(&self) -> Result<(), String> {
        let signals = self.signals.iter().filter_map(|(name, signal)| {
            let sync = signal.sync.as_ref()?;
            Some((format!("signal \"{name}\""), sync, signal.start()?))
        });
        let captures = self.captures.iter().filter_map(|(name, capture)| {
            let sync = capture.sync.as_ref()?;
            Some((format!("capture \"{name}\""), sync, capture.end()))
        });
        for (place, sync, end) in signals.chain(captures) {
            let start = self.signals[&sync.signal].start().unwrap_or_default();
            let mut waits = self.wait_until.iter().map(|wait| wait.at);
            if let Some(wait) = waits.find(|wait| start <= wait.0 && wait.0 < end) {
                return Err(format!(
                    "{place}: the step waits at {wait}, after the start of \"{}\"",
                    sync.signal
                ));
            }
        }
        Ok(())
    }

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
        self.check_syncs()?;
        self.check_captures(setup)?;
        self.model.iter().try_for_each(|m| self.check_models(m))?;
        for (name, variant) in &self.variants {
            let error = |e| format!("variant \"{name}\": {e}");
            if self.model.is_none() {
                return Err(error("the step itself has no model".into()));
            }
            if self.expected.is_empty() && self.wait_until.is_empty() && self.captures.is_empty() {
                return Err(error("the step has no expected values".into()));
            }
            self.check_models(&variant.model).map_err(error)?;
        }
        Ok(())
    }

    fn check_models(&self, models: &Models) -> Result<(), String> {
        let mut places = Vec::new();
        for (name, model) in models {
            let (hi, lo) = model.terminals();
            let error = |e: &str| Err(format!("model \"{name}\": {e}"));
            let at = |e| error(&format!("{e} {hi} and {lo}"));
            let is_at_signal = self.signal_at(hi, lo).is_some();
            match model {
                Model::Load { .. } if !is_at_signal => return at("the step has no signal at"),
                Model::Amplifier { .. } if is_at_signal => {
                    return at("the step already has a signal at");
                }
                Model::Amplifier { signal, .. } if !self.signals.contains_key(signal) => {
                    return error(&format!("the step has no signal \"{signal}\""));
                }
                Model::Amplifier { gain, .. } if !gain.is_finite() => {
                    return error("\"gain\" must be a number");
                }
                _ => {}
            }
            if places.contains(&(hi, lo)) {
                return at("there is already another one at");
            }
            places.push((hi, lo));
        }
        // Otherwise, nobody could say what the oscilloscope sees there.
        for (name, capture) in &self.captures {
            for (channel, Channel { hi, lo, .. }) in &capture.channels {
                let error = |e| Err(format!("capture \"{name}\": channel \"{channel}\": {e}"));
                let Some((source, signal, _)) = self.source(models, hi, lo) else {
                    return error(format!("the model does not say what is at {hi} and {lo}"));
                };
                if capture.sync.is_none() {
                    continue;
                }
                let end = capture.end();
                // With the same trigger, the capture shows the signal as it is now
                // from its start on. The other ones seem to have been there all the
                // time, also if the screen begins before the step.
                let start = self.start_in(capture, source).and(signal.start());
                let start = start.unwrap_or(capture.at() - capture.half());
                let mut times = signal.events.iter().map(|event| event.at);
                let change = times.find(|at| start < at.0 && at.0 <= end);
                if let Some(at) = change.or_else(|| signal.ramp_across(Second(end))) {
                    return error(format!(
                        "the signal \"{source}\" has a change at {at}. A simulation can only show \
                         a signal that starts by the same trigger and does not change until the end \
                         of the capture, or one that does not change during it"
                    ));
                }
            }
        }
        Ok(())
    }

    fn signal_at(&self, hi: &str, lo: &str) -> Option<&Signal> {
        let mut signals = self.signals.values();
        signals.find(|signal| signal.hi == hi && signal.lo == lo)
    }

    /// What determines the voltage between two terminals in a simulation: a
    /// signal with its name, and by how much it is multiplied.
    ///
    /// @relation(TST-011, scope=function)
    pub fn source<'a>(
        &'a self,
        models: &'a Models,
        hi: &str,
        lo: &str,
    ) -> Option<(&'a str, &'a Signal, f64)> {
        let mut signals = self.signals.iter();
        if let Some((name, signal)) = signals.find(|(_, s)| s.hi == hi && s.lo == lo) {
            return Some((name, signal, 1.0));
        }
        models.values().find_map(|model| match model {
            Model::Amplifier { signal, gain, .. } if model.terminals() == (hi, lo) => {
                let (name, signal) = self.signals.get_key_value(signal)?;
                Some((name.as_str(), signal, *gain))
            }
            _ => None,
        })
    }

    /// @relation(TST-041, scope=function)
    fn check_captures(&self, setup: &Setup) -> Result<(), String> {
        let mut periods: Vec<(&str, f64, f64, &str)> = Vec::new();
        for (name, capture) in &self.captures {
            let error = |e| format!("capture \"{name}\": {e}");
            let instrument = capture.check(self.duration, setup).map_err(error)?;
            let (start, end) = (capture.start(), capture.end());
            let mut others = periods.iter().filter(|other| other.0 == instrument);
            let overlaps = |other: &&(_, f64, f64, _)| {
                start < other.2 + ANSWERING && other.1 < end + ANSWERING
            };
            if let Some((.., other)) = others.find(overlaps) {
                return Err(error(format!(
                    "{instrument} may still be busy with the capture \"{other}\" then"
                )));
            }
            // The oscilloscope does not wait longer for its trigger meanwhile.
            let within = |wait: &&Wait| start < wait.at.0 && wait.at.0 < end;
            if let Some(wait) = self.wait_until.iter().find(within) {
                return Err(error(format!(
                    "it can last until {}, but the step waits at {}",
                    Second(end),
                    wait.at
                )));
            }
            periods.push((instrument, start, end, name));
        }
        Ok(())
    }
}

/// A calculated time as if it were written: 100 ms and 200 ms are 300 ms, not
/// 0.30000000000000004 s, which would be later. Rounded to 1 ps.
fn time(second: f64) -> f64 {
    (second * 1e12).round() / 1e12
}

const NO_TIME: &str = "either \"at\" or \"sync\" must be stated";

/// Time that an oscilloscope has to begin a capture and to answer, in seconds.
const ANSWERING: f64 = 0.5;

impl Capture {
    /// Returns the oscilloscope.
    fn check<'a>(&self, duration: Second, setup: &'a Setup) -> Result<&'a str, String> {
        if self.channels.is_empty() {
            return Err("there is no channel".into());
        }
        let (instrument, numbers) = self.oscilloscope(setup)?;
        if let Some(Trigger { channel, .. }) = &self.trigger {
            if !self.channels.contains_key(channel) {
                return Err(format!(
                    "the trigger uses the channel \"{channel}\", which is not captured"
                ));
            }
        }
        self.settings(&numbers).check()?;
        for (name, channel) in &self.channels {
            let error = |e| format!("channel \"{name}\": {e}");
            channel.expected.check().map_err(error)?;
        }
        if self.channels.values().all(|c| c.expected.is_empty()) {
            return Err("nothing is expected of it".into());
        }
        let end = time(self.end() + ANSWERING);
        if end > duration.0 {
            return Err(format!(
                "with the longest waiting time for the trigger and {} for the answer, it lasts \
                 until {}, but the step ends at {duration}",
                Second(ANSWERING),
                Second(end)
            ));
        }
        Ok(instrument)
    }

    fn at(&self) -> f64 {
        self.at.unwrap_or_default().0
    }

    /// What the screen shows to the left and to the right of a trigger.
    fn half(&self) -> f64 {
        capture::DIVISIONS / 2.0 * self.time_per_div.0
    }

    /// Time in the step at which it begins. After `timed`, as all of them.
    pub fn start(&self) -> f64 {
        match self.sync {
            Some(_) => (self.at() - self.half()).max(0.0),
            None => self.at(),
        }
    }

    /// Time in the step at which it is over at the latest.
    pub fn end(&self) -> f64 {
        if self.sync.is_some() {
            return time(self.at() + self.half());
        }
        let timeout = self.trigger.as_ref().map_or(0.0, |t| t.timeout.0);
        time(self.at() + timeout + 2.0 * self.half())
    }

    /// Time in the step at which DenLab starts it in a simulation. Then, all
    /// signals that it shows have started.
    pub fn due(&self) -> f64 {
        match self.sync {
            Some(_) => self.end(),
            None => self.at(),
        }
    }

    /// The oscilloscope that is connected to all channels, and the numbers that
    /// they have there, in the order of their names.
    ///
    /// @relation(TST-002, scope=function)
    pub fn oscilloscope<'a>(&self, setup: &'a Setup) -> Result<(&'a str, Vec<u32>), String> {
        let number = |name: &str, channel: &Channel| {
            let is_at = |own: &str| joined(setup, &channel.hi, name, own);
            let mut own = Class::Oscilloscope.terminals().iter();
            let own = own.find(|own| own.starts_with("CH") && is_at(own))?;
            joined(setup, &channel.lo, name, "GND").then(|| own[2..].parse().ok())?
        };
        let scopes = setup.outputs.iter();
        let scopes = scopes.filter(|(_, output)| output.class == Class::Oscilloscope);
        let mut connected = scopes.filter_map(|(name, _)| {
            let channels = self.channels.values();
            let numbers: Option<Vec<u32>> = channels.map(|c| number(name, c)).collect();
            Some((name.as_str(), numbers?))
        });
        if let Some(wanted) = &self.instrument {
            return connected.find(|(name, _)| name == wanted).ok_or_else(|| {
                format!("{wanted} is not an oscilloscope that is connected to all channels")
            });
        }
        let mut connected = Vec::from_iter(connected);
        match connected.len() {
            0 => Err("no oscilloscope is connected to all channels".into()),
            1 => Ok(connected.remove(0)),
            _ => Err(format!(
                "\"instrument\" must say which one is used: {}",
                Vec::from_iter(connected.iter().map(|(name, _)| *name)).join(", ")
            )),
        }
    }

    /// The settings for channels with these numbers.
    pub fn settings(&self, numbers: &[u32]) -> capture::Capture {
        let channels = self.channels.iter().zip(numbers);
        let number = |name: &str| channels.clone().find(|((own, _), _)| *own == name);
        capture::Capture {
            trigger: self.trigger.as_ref().map(|trigger| capture::Trigger {
                channel: number(&trigger.channel).map_or(0, |(_, number)| *number),
                volt: trigger.level.0,
                falling: trigger.edge == Slope::Falling,
                timeout_second: trigger.timeout.0,
            }),
            channels: channels
                .map(|((_, channel), number)| capture::Channel {
                    number: *number,
                    volt_per_div: channel.volt_per_div.0,
                })
                .collect(),
            second_per_div: self.time_per_div.0,
        }
    }
}

/// Whether a terminal in a test is the terminal `own` of an instrument, or in the
/// same net.
fn joined(setup: &Setup, terminal: &str, name: &str, own: &str) -> bool {
    let own = format!("{name}.{own}");
    let both = |net: &&Vec<String>| net.contains(&own) && net.iter().any(|t| t == terminal);
    match terminal.split_once('.') {
        Some((owner, _)) if setup.instruments.contains_key(owner) => own == terminal,
        _ => setup.connections.values().any(|net| both(&net)),
    }
}

/// The resistance that a model has at a signal.
pub fn load(models: &Models, signal: &Signal) -> Option<f64> {
    models.values().find_map(|model| match model {
        Model::Load { hi, lo, resistance } if *hi == signal.hi && *lo == signal.lo => {
            Some(resistance.0)
        }
        _ => None,
    })
}

/// One year. The time of an event must stay a valid time of the computer.
const LONGEST: Second = Second(365.0 * 86400.0);

/// Into so many parts, the time between two events is divided to find the values
/// of a ramp.
const PARTS: usize = 20;

impl Expected {
    fn check(&self, step: &Step) -> Result<(), String> {
        let Some(signal) = step.signals.get(&self.signal) else {
            return Err("the step has no such signal".into());
        };
        signal.is_measured()?;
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
        let Some(signal) = step.signals.get(&self.signal) else {
            return Err(format!("the step has no signal \"{}\"", self.signal));
        };
        signal.is_measured()?;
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
        let (class, [hi, lo]) = self.kind.provider();
        let connected: Vec<&str> = setup
            .outputs
            .iter()
            .filter(|(_, output)| output.class.is_a(class))
            .map(|(name, _)| name.as_str())
            .filter(|name| joined(setup, &self.hi, name, hi) && joined(setup, &self.lo, name, lo))
            .collect();
        let place = format!("{} and {}", self.hi, self.lo);
        match (&self.instrument, &connected[..]) {
            (Some(wanted), _) => connected
                .into_iter()
                .find(|name| name == wanted)
                .ok_or_else(|| format!("{wanted} is not connected with {hi} and {lo} to {place}")),
            (None, [one]) => Ok(one),
            (None, []) => {
                let what = match self.kind {
                    Kind::DcSupply => "power supply",
                    Kind::Waveform => "function generator",
                };
                Err(format!(
                    "no {what} is connected with {hi} and {lo} to {place}"
                ))
            }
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
            match self.kind {
                Kind::DcSupply if event.sets_waveform() => {
                    return Err(error("a dc_supply only has a voltage and a current limit"));
                }
                Kind::Waveform if event.sets_dc() => {
                    return Err(error(
                        "a waveform has no voltage and no current limit, but an amplitude and an \
                         offset",
                    ));
                }
                Kind::Waveform => {
                    self.check_waveform(event, limits).map_err(|e| error(&e))?;
                    before = Some(event.at);
                    continue;
                }
                Kind::DcSupply => {}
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

    /// Time at which its output is switched on for the first time.
    pub fn start(&self) -> Option<f64> {
        let mut events = self.events.iter();
        let start = events.find(|event| event.output == Some(true))?;
        Some(start.at.0)
    }

    /// An error if the instrument for this signal does not measure it.
    fn is_measured(&self) -> Result<(), String> {
        match self.kind {
            Kind::DcSupply => Ok(()),
            Kind::Waveform => {
                let reason = "a function generator measures nothing";
                Err(format!("{reason}, use \"captures\" with an oscilloscope"))
            }
        }
    }

    /// Checks what applies from an event of a waveform on.
    ///
    /// @relation(SAF-001, INS-029, TST-003, scope=function)
    fn check_waveform(&self, event: &Event, limits: &Limits) -> Result<(), String> {
        if event.transition == Transition::Linear {
            return Err("a waveform cannot change linearly".into());
        }
        if !event.sets_waveform() && event.output.is_none() {
            return Err("it changes nothing".into());
        }
        let settings = self.settings(event.at.0);
        match settings.signal {
            Some(signal::Signal {
                shape: Shape::Samples | Shape::Other,
                ..
            }) => Err("a test can only have sine, square, triangle and ramp".into()),
            Some(signal) => {
                generate(&signal).check()?;
                signal.check(limits)
            }
            None if settings.output_on => {
                Err("shape, frequency and amplitude must be stated before the output is on".into())
            }
            None => Ok(()),
        }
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
        let last = || self.events.iter().rev().filter(|e| reached(e));
        let waveform = || {
            Some(signal::Signal {
                shape: last().find_map(|e| e.shape)?,
                hertz: last().find_map(|e| e.frequency)?.0,
                peak_volt: last().find_map(|e| e.amplitude)?.0,
                offset_volt: last().find_map(|e| e.offset).map_or(0.0, |v| v.0),
                periods: None,
                sample_count: 0,
            })
        };
        Settings {
            signal: waveform(),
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
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    /// `None` before the first event that states it.
    pub volt: Option<f64>,
    pub ampere: Option<f64>,
    pub output_on: bool,
    /// Of a waveform. `None` before all of it is stated.
    pub signal: Option<signal::Signal>,
}

/// What a function generator is asked for.
pub fn generate(signal: &signal::Signal) -> signal::Generate {
    signal::Generate {
        shape: signal.shape,
        hertz: signal.hertz,
        peak_volt: signal.peak_volt,
        offset_volt: signal.offset_volt,
        periods: signal.periods,
        samples: Vec::new(),
        based_on: None,
    }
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
                captures: BTreeMap::new(),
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
                ..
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
                captures: BTreeMap::new(),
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

    const AMPLIFIER: &str = "
instruments:
  gen: {class: FunctionGenerator, driver: simulated, limits: {voltage: 5 V}}
  scope: {class: Oscilloscope, driver: simulated}
  other: {class: Oscilloscope, driver: simulated}
connections:
  in: [gen.OUT, scope.CH2, other.CH1, dut.IN]
  out: [scope.CH4, dut.OUT]
  ground: [gen.GND, scope.GND, other.GND, dut.GND]
";
    const WAVEFORM: &str = "name: T
steps:
- name: One
  duration: 3 s
  signals:
    in: {type: waveform, hi: dut.IN, lo: dut.GND, events: [EVENTS]}
  captures:
    a: {at: 0 s, time_per_div: 200 ns, trigger: {channel: x, level: -1 V}, channels: {x: CHANNEL}}
  model: {}
";
    const EVENTS: &str = "{at: 0 s, shape: sine, frequency: 1 kHz, amplitude: 1 V, output: true}";
    const CHANNEL: &str =
        "{hi: dut.IN, lo: dut.GND, volt_per_div: 1 V, expected: {rms: {max: 1 V}}}";

    fn amplifier(changes: &[(&str, &str)]) -> Result<Test, String> {
        let mut text = WAVEFORM.to_string();
        for (from, to) in changes {
            assert!(text.contains(from), "{from}");
            text = text.replacen(from, to, 1);
        }
        let text = text.replace("EVENTS", EVENTS).replace("CHANNEL", CHANNEL);
        let test = Test::parse(&text)?;
        test.check(&Setup::parse(AMPLIFIER).unwrap())?;
        Ok(test)
    }

    /// @relation(TST-002, TST-041, scope=function)
    #[test]
    fn capture_finds_the_channels_of_its_oscilloscope() {
        let output = (
            "x: CHANNEL",
            "x: CHANNEL, y: {hi: dut.OUT, lo: dut.GND, volt_per_div: 2 V}",
        );
        let model = (
            "model: {}",
            "model: {amp: {type: amplifier, signal: in, hi: dut.OUT, lo: dut.GND, gain: -2}}",
        );
        let test = amplifier(&[output, model]).unwrap();
        let step = &test.steps[0];
        let capture = &step.captures["a"];
        // Only one of them is connected to both places.
        let setup = Setup::parse(AMPLIFIER).unwrap();
        let (name, numbers) = capture.oscilloscope(&setup).unwrap();
        assert_eq!((name, &numbers[..]), ("scope", &[2, 4][..]));
        let settings = capture.settings(&numbers);
        assert_eq!(settings.second_per_div, 2e-7);
        let trigger = settings.trigger.unwrap();
        assert_eq!((trigger.channel, trigger.volt), (2, -1.0));
        assert_eq!((trigger.falling, trigger.timeout_second), (false, 2.0));
        let models = step.model.as_ref().unwrap();
        let gain = |hi| step.source(models, hi, "dut.GND").map(|(.., gain)| gain);
        assert_eq!([gain("dut.IN"), gain("dut.OUT")], [Some(1.0), Some(-2.0)]);
        // The web UI writes what it has read, also a very short time.
        assert_eq!(Test::parse(&test.yaml(&[])).unwrap(), test);
    }

    const SYNCED: &str = "name: T
steps:
- name: One
  duration: 3 s
  signals:
    out: {type: waveform, hi: dut.OUT, lo: dut.GND, sync: {signal: in, delay: 2 us}, events: [LATER]}
    in: {type: waveform, hi: dut.IN, lo: dut.GND, events: [EVENTS]}
  captures:
    a: {instrument: scope, sync: {signal: out, delay: 1 us}, time_per_div: 1 us, channels: {x: CHANNEL}}
  model: {}
";

    fn synced(changes: &[(&str, &str)]) -> Result<Test, String> {
        let mut text = SYNCED.to_string();
        for (from, to) in changes {
            assert!(text.contains(from), "{from}");
            text = text.replacen(from, to, 1);
        }
        let events = EVENTS.replace("at: 0 s", "at: 1 s");
        let text = text.replace("EVENTS", &events).replace("LATER", EVENTS);
        let test = Test::parse(&text.replace("CHANNEL", CHANNEL))?;
        let setup = AMPLIFIER.replace(
            "  scope:",
            "  gen2: {class: FunctionGenerator, driver: simulated}\n  scope:",
        );
        let setup = setup
            .replace("out: [", "out: [gen2.OUT, ")
            .replace("ground: [", "ground: [gen2.GND, ");
        test.check(&Setup::parse(&setup).unwrap())?;
        Ok(test)
    }

    /// @relation(SYN-006, SYN-010, SYN-011, scope=function)
    #[test]
    fn synced_times_count_from_the_start_of_the_other_signal() {
        let test = synced(&[("LATER", "LATER, {at: 500 ms, output: false}")]).unwrap();
        assert_eq!(Test::parse(&test.yaml(&[])).unwrap(), test);
        let timed = test.timed().unwrap();
        let step = &timed.steps[0];
        let near = |value: f64, wanted: f64| assert!((value - wanted).abs() < 1e-12, "{value}");
        let events = &step.signals["out"].events;
        near(events[0].at.0, 1.000_002);
        near(events[1].at.0, 1.500_002);
        let capture = &step.captures["a"];
        near(capture.start(), 0.999_998);
        near(capture.end(), 1.000_008);
        assert_eq!(capture.due(), capture.end());
        near(step.start_in(capture, "in").unwrap(), -3e-6);
        near(step.start_in(capture, "out").unwrap(), -1e-6);
        // It moves with the other one.
        let test = synced(&[("signal: in, delay: 2 us", "signal: in, delay: 1 s")]).unwrap();
        near(
            test.timed().unwrap().steps[0].signals["out"].events[0].at.0,
            2.0,
        );
        // Without a trigger between them, nobody knows the time.
        let test = synced(&[("sync: {signal: in, delay: 2 us}, ", "")]).unwrap();
        let step = &test.timed().unwrap().steps[0];
        assert_eq!(step.start_in(&step.captures["a"], "in"), None);
    }

    /// @relation(SYN-006, SYN-011, scope=function)
    #[test]
    fn synced_times_are_those_that_one_would_write() {
        let mut test = synced(&[
            ("signal: in, delay: 2 us", "signal: in, delay: 200 ms"),
            ("LATER", "LATER, {at: 400 ms, output: false}"),
        ])
        .unwrap();
        let signals = &mut test.steps[0].signals;
        signals.get_mut("in").unwrap().events[0].at = Second(0.1);
        // As binary numbers, 0.1 + 0.2 is more than 0.3.
        let mut step = test.timed().unwrap().steps.remove(0);
        let events = &step.signals["out"].events;
        assert_eq!([events[0].at.0, events[1].at.0], [0.3, 0.7]);
        step.captures.clear();
        step.wait_until = vec![Wait {
            at: Second(0.3),
            signal: "out".into(),
            voltage: None,
            current: None,
            hold: None,
            timeout: Second(1.0),
        }];
        step.check_syncs().unwrap();
    }

    /// @relation(SYN-006, SYN-007, scope=function)
    #[test]
    fn wrong_sync_is_an_error() {
        for (from, to, expected) in [
            ("signal: in,", "signal: x,", "no signal \"x\""),
            ("signal: in,", "signal: out,", "\"out\" waits for itself"),
            ("signal: in,", "delay: 1 us, signal: in,", "duplicate"),
            ("delay: 2 us", "max_time_error: null", "unit value"),
            (
                "delay: 1 us}",
                "delay: 1 us}, at: 1 s",
                "neither \"at\" nor",
            ),
            (
                "sync: {signal: out, delay: 1 us}, ",
                "",
                "either \"at\" or \"sync\"",
            ),
            ("LATER", "{at: 1 s, output: true}", "output on at 0 s"),
            (
                "EVENTS",
                "{at: 1 s, shape: sine, frequency: 1 kHz, amplitude: 1 V}",
                "\"in\" is never switched on",
            ),
            (
                "EVENTS",
                "EVENTS, {at: 1.000003 s, offset: 1 V}",
                "\"in\" has a change at 1.000003 s",
            ),
            (
                "duration: 3 s",
                "duration: 1.4 s",
                "capture \"a\": with the longest",
            ),
        ] {
            let error = synced(&[(from, to)]).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        // The other one could not be shown as it is before the step.
        let not_connected = |at| {
            synced(&[
                ("signal: in, delay: 2 us", "signal: in"),
                ("sync: {signal: in}, ", ""),
                (
                    "events: [EVENTS]",
                    &format!("events: [{}]", EVENTS.replace("at: 0 s", at)),
                ),
                (
                    "delay: 1 us}, time_per_div: 1 us",
                    "delay: 1 us}, time_per_div: 1 ms",
                ),
            ])
        };
        not_connected("at: 1 s").unwrap();
        let error = not_connected("at: 0 s").unwrap_err();
        assert!(error.contains("\"in\" has a change at 0 s"), "{error}");
        // On again, or with another frequency, its phase would be wrong.
        let later = ("delay: 1 us}", "delay: 1 s}");
        synced(&[later]).unwrap();
        let change = ("EVENTS", "EVENTS, {at: 1.5 s, frequency: 2 kHz}");
        let error = synced(&[later, change]).unwrap_err();
        assert!(error.contains("\"in\" has a change at 1.5 s"), "{error}");
        // The start and what it starts must not be torn apart.
        let mut test = synced(&[]).unwrap().timed().unwrap();
        let wait = |at| Wait {
            at: Second(at),
            signal: "in".into(),
            voltage: None,
            current: None,
            hold: None,
            timeout: Second(1.0),
        };
        for (at, is_good) in [(0.5, true), (1.0, false), (1.000_005, false), (2.0, true)] {
            test.steps[0].wait_until = vec![wait(at)];
            assert_eq!(test.steps[0].check_syncs().is_ok(), is_good, "{at}");
        }
    }

    /// @relation(TST-003, TST-041, INS-029, scope=function)
    #[test]
    fn wrong_waveform_or_capture_is_an_error() {
        let one = ("a: {at", "a: {instrument: other, at");
        amplifier(&[one]).unwrap();
        for (from, to, expected) in [
            ("a: {at", "a: {at", "which one is used: other, scope"),
            (
                "a: {at",
                "a: {instrument: gen, at",
                "gen is not an oscilloscope",
            ),
            (
                "x: CHANNEL",
                "x: CHANNEL, y: {hi: dut.X, lo: dut.GND, volt_per_div: 1 V}",
                "no oscilloscope",
            ),
        ] {
            let error = amplifier(&[(from, to)]).unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        for (from, to, expected) in [
            ("channel: x", "channel: z", "\"z\", which is not captured"),
            ("at: 0 s", "at: 1.5 s", "it lasts until 4.000002 s"),
            ("200 ns", "0 s", "above 0 s"),
            ("level: -1 V", "level: 0 V, timeout: 11 s", "at most 10 s"),
            ("EVENTS", "{at: 0 s, voltage: 1 V}", "no voltage"),
            ("EVENTS", "{at: 0 s}", "changes nothing"),
            (
                "EVENTS",
                "{at: 0 s, shape: sine, output: true}",
                "must be stated before",
            ),
            (
                "EVENTS",
                "EVENTS, {at: 1 s, offset: -4.1 V}",
                "reaches -5.1 V",
            ),
            ("EVENTS", "EVENTS, {at: 1 s, frequency: 0 Hz}", "above 0 Hz"),
            (
                "EVENTS",
                "EVENTS, {at: 1 s, shape: samples}",
                "can only have sine",
            ),
            (
                "EVENTS",
                "EVENTS, {at: 1 s, offset: 1 V, transition: linear}",
                "cannot change linearly",
            ),
            (
                "  model: {}",
                "  expected: [{signal: in, from: 0 s, to: 1 s, voltage: {min: 1 V}}]",
                "measures nothing",
            ),
            (
                "  model: {}",
                "  wait_until: [{at: 0 s, signal: in, voltage: {min: 1 V}, timeout: 1 s}]",
                "measures nothing",
            ),
            (
                "model: {}",
                "model: {a: {type: amplifier, signal: in, hi: dut.IN, lo: dut.GND, gain: 1}}",
                "already has a signal at",
            ),
            (
                "model: {}",
                "model: {a: {type: amplifier, signal: x, hi: dut.OUT, lo: dut.GND, gain: 1}}",
                "no signal \"x\"",
            ),
            (
                "model: {}",
                "model: {a: {type: amplifier, signal: in, hi: dut.OUT, lo: dut.GND, gain: .nan}}",
                "must be a number",
            ),
        ] {
            let error = amplifier(&[(from, to), one]).unwrap_err();
            assert!(error.contains(expected), "{expected}: {error}");
        }
        let output = (
            "x: CHANNEL",
            "x: CHANNEL, y: {hi: dut.OUT, lo: dut.GND, volt_per_div: 2 V}",
        );
        let error = amplifier(&[output]).unwrap_err();
        assert!(error.contains("does not say what is at dut.OUT"), "{error}");
        let nothing = ("CHANNEL", "{hi: dut.IN, lo: dut.GND, volt_per_div: 1 V}");
        let error = amplifier(&[nothing, one]).unwrap_err();
        assert!(error.contains("nothing is expected"), "{error}");
        // Another one must not begin before this one is over at the latest.
        let two = |at: &str| {
            let second = format!("    b: {{at: {at}, instrument: other, time_per_div: 1 ms, channels: {{x: CHANNEL}}}}\n  model: {{}}");
            let long = ("duration: 3 s", "duration: 4 s");
            amplifier(&[one, ("  model: {}", &second), long])
        };
        let error = two("2.4 s").unwrap_err();
        assert!(error.contains("busy with the capture \"a\""), "{error}");
        let mut test = two("2.6 s").unwrap();
        // While the step waits, the time of the trigger goes on.
        let wait = "[{at: 1 s, signal: in, voltage: {min: 1 V}, timeout: 1 s}]";
        test.steps[0].wait_until = serde_yaml_ng::from_str(wait).unwrap();
        let setup = Setup::parse(AMPLIFIER).unwrap();
        let error = test.steps[0].check_captures(&setup).unwrap_err();
        assert!(error.contains("but the step waits at 1 s"), "{error}");
        test.steps[0].wait_until[0].at = Second(2.6);
        test.steps[0].check_captures(&setup).unwrap();
    }
}
