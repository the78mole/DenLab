//! Driver "simulated": a simulated power supply with an ohmic load at every output,
//! or a function generator.
//! [`crate::mock_scope`] is the one for an oscilloscope. An instrument with
//! several functions has both in one driver.
//!
//! Every simulated output is a file. It keeps its state when the driver
//! ends, like a real power supply keeps its output on. A second file makes the
//! instrument fail, see [`fault`].
//!
//! @relation(INS-011, scope=file)

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::driver::{self, Combined, Config, Failure, Function, PowerSupplies};
use crate::held::Held;
use crate::mock_scope;
use crate::protocol as pb;
use crate::ratings::{above, WhenOff};
use crate::setup::{address, Class, SimulatedOutput, SimulatedRatings};
use crate::signal::{Shape, Signal};
use crate::units::Ohm;

/// Runs the driver for the class of the instrument.
pub fn main(mode: &str) -> ExitCode {
    match driver::config() {
        Ok(config) if !Simulated::functions(&config).is_empty() => {
            driver::combined::<Simulated>(mode)
        }
        Ok(config) if config.class == Some(Class::Oscilloscope) => {
            driver::oscilloscope::<mock_scope::Simulated>(mode)
        }
        Ok(Config {
            class: Some(class), ..
        }) => driver::main_outputs::<Simulated>(class, mode),
        // It also says what is wrong with the configuration.
        _ => driver::main_outputs::<Simulated>(Class::PowerSupply, mode),
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Output {
    pub output_on: bool,
    pub set_volt: f64,
    pub set_ampere: f64,
    pub ovp_volt: Option<f64>,
    pub ocp_ampere: Option<f64>,
    pub opp_watt: Option<f64>,
    /// Of a source measure unit, without the sign.
    pub ovp_negative_volt: Option<f64>,
    pub ocp_in_ampere: Option<f64>,
    pub uvp_volt: Option<f64>,
    pub tripped: Option<Trip>,
    pub controls_locked: bool,
    /// Somebody has coupled it with these outputs on the instrument (INS-021).
    pub coupled_with: Vec<String>,
    /// Of a function generator. It was never set if it is missing.
    pub signal: Option<Signal>,
    /// The current that a source measure unit is set to hold.
    pub held: Option<Held>,
    /// One period of its own waveform.
    pub samples: Vec<f32>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum Trip {
    Ovp,
    Ocp,
    Opp,
    Uvp,
}

/// File of the simulated output with the address `name`, such as `supply` or
/// `supply.ch1`.
pub fn file(state_dir: &Path, name: &str) -> PathBuf {
    state_dir.join("simulated").join(format!("{name}.json"))
}

/// File that makes the instrument `name` fail while it exists. It contains
/// `hang` (does not answer), `lost` (connection lost), `ignore-set` (accepts
/// set values, but does not apply them), `lost-capture` or `crash-capture` (an
/// oscilloscope only fails when it captures), `crash` (the driver crashes) or
/// `trip` (OCP trips at once in those outputs that switch together with another
/// one) or `refuse-read` (it cannot be read, but the connection is not lost).
pub fn fault(state_dir: &Path, name: &str) -> PathBuf {
    file(state_dir, name).with_extension("fault")
}

/// Fails as the file says, see [`fault`].
pub(crate) fn fail(fault: &Path) -> Result<(), Failure> {
    match std::fs::read_to_string(fault).as_deref().map(str::trim) {
        Ok("hang") => loop {
            std::thread::sleep(Duration::from_secs(60));
        },
        Ok("crash") => std::process::abort(),
        Ok("lost") => Err(Failure::Lost("the instrument does not answer".into())),
        _ => Ok(()),
    }
}

impl Output {
    /// State of the output. One that was never used is switched off.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(json) => serde_json::from_slice(&json).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn store(&self, path: &Path) -> Result<(), String> {
        std::fs::create_dir_all(path.parent().expect("the file is in a folder"))
            .map_err(|e| e.to_string())?;
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, serde_json::to_vec(self).unwrap()).map_err(|e| e.to_string())?;
        // On Windows, this fails while another process reads the file.
        for _ in 0..100 {
            if std::fs::rename(&temporary, path).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Err(format!("cannot write {}", path.display()))
    }

    /// What a set voltage leads to, before a protection trips.
    fn set_at(&self, ohm: Option<f64>, source: f64) -> (f64, f64, bool) {
        let wanted = ohm.map_or(0.0, |ohm| (self.set_volt - source) / ohm);
        // A set voltage of 0 V at 0 Ohm would be NaN.
        let limited = wanted.abs() > self.set_ampere;
        match ohm {
            Some(ohm) if limited => {
                let ampere = self.set_ampere.copysign(wanted);
                (source + ampere * ohm, ampere, true)
            }
            _ => {
                let ampere = if wanted.is_finite() { wanted } else { 0.0 };
                (self.set_volt, ampere, false)
            }
        }
    }

    /// Voltage and current at the output with a load of `ohm`, and whether the
    /// value that is not held has reached its limit. Behind the load, there can be a source with the voltage
    /// `source`. Trips OVP, OCP, OPP and UVP.
    fn measure(&mut self, ohm: Option<f64>, source: f64) -> (f64, f64, bool) {
        if !self.output_on {
            // What it measures then depends on the instrument.
            return (0.0, 0.0, false);
        }
        let (volt, ampere, limited) = match &self.held {
            Some(held) => held_at(held, ohm, source),
            None => self.set_at(ohm, source),
        };
        let (ovp, ocp) = (
            if volt < 0.0 {
                self.ovp_negative_volt
            } else {
                self.ovp_volt
            },
            if ampere < 0.0 {
                self.ocp_in_ampere
            } else {
                self.ocp_ampere
            },
        );
        if ovp.is_some_and(|limit| volt.abs() > limit) {
            self.tripped = Some(Trip::Ovp);
        } else if ocp.is_some_and(|limit| ampere.abs() > limit) {
            self.tripped = Some(Trip::Ocp);
        } else if self
            .opp_watt
            .is_some_and(|limit| (volt * ampere).abs() > limit)
        {
            self.tripped = Some(Trip::Opp);
        } else if volt * ampere < 0.0 && self.uvp_volt.is_some_and(|limit| volt.abs() < limit) {
            self.tripped = Some(Trip::Uvp);
        } else {
            return (volt, ampere, limited);
        }
        self.output_on = false;
        (0.0, 0.0, false)
    }
}

/// The same as [`Output::set_at`] for a set current. In reality, a source outside of
/// the voltage limits can also drive a current in the other direction.
///
/// @relation(INS-023, SAF-027, scope=function)
fn held_at(held: &Held, ohm: Option<f64>, source: f64) -> (f64, f64, bool) {
    let Some(ohm) = ohm else {
        let volt = match held.ampere {
            0.0 => 0.0,
            ampere if ampere > 0.0 => held.highest_volt,
            _ => held.lowest_volt,
        };
        return (volt, 0.0, held.ampere != 0.0);
    };
    let wanted = source + held.ampere * ohm;
    let volt = wanted.clamp(held.lowest_volt.min(0.0), held.highest_volt.max(0.0));
    if volt == wanted || ohm == 0.0 {
        return (wanted, held.ampere, false);
    }
    let most = held.ampere.abs();
    let ampere = ((volt - source) / ohm).clamp(-most, most);
    (source + ampere * ohm, ampere, true)
}

/// What a function generator is set to before anybody has used it. It has no
/// voltage, so it is within every limit.
const FIRST_SIGNAL: Signal = Signal {
    shape: Shape::Sine,
    hertz: 1000.0,
    peak_volt: 0.0,
    offset_volt: 0.0,
    periods: None,
    sample_count: 0,
};

impl Output {
    /// Trips OVP if a signal is above the threshold.
    fn trip(&mut self, signal: Signal) {
        let is_above = |limit| signal.extreme().is_none_or(|volt| above(volt.abs(), limit));
        if self.output_on && self.ovp_volt.is_some_and(is_above) {
            self.output_on = false;
            self.tripped = Some(Trip::Ovp);
        }
    }
}

/// An output with its file and its load.
struct Channel {
    name: String,
    class: Class,
    ratings: SimulatedRatings,
    path: PathBuf,
    load: Option<f64>,
    /// Voltage of a source behind the load.
    source: f64,
}

pub struct Simulated {
    channels: Vec<Channel>,
    fault: PathBuf,
    /// Only an instrument with an oscilloscope as one of its functions has one.
    capture: Option<mock_scope::Running>,
    inputs: mock_scope::Inputs,
}

impl Simulated {
    /// Fails like a broken instrument, if a test wants that.
    fn access(&self) -> Result<(), Failure> {
        fail(&self.fault)
    }

    fn channel(&mut self, name: &str) -> Result<&mut Channel, Failure> {
        self.access()?;
        let mut channels = self.channels.iter_mut();
        channels
            .find(|channel| channel.name == name)
            .ok_or_else(|| Failure::Refused(format!("there is no output {name}")))
    }

    fn change(&mut self, name: &str, change: impl FnOnce(&mut Output)) -> Result<(), Failure> {
        self.channel(name)?.change(change)
    }
}

impl Channel {
    /// The state of the output, with what only the instrument determines.
    ///
    /// @relation(INS-018, scope=function)
    fn load(&self) -> Result<Output, Failure> {
        let mut output = Output::load(&self.path).map_err(Failure::Lost)?;
        let ratings = &self.ratings;
        if ratings.fixed_voltage {
            let highest = ratings.voltages.iter().map(|volt| volt.0).reduce(f64::max);
            let highest = highest.or(ratings.voltage.map(|volt| volt.0));
            output.set_volt = highest.unwrap_or_default();
        }
        if ratings.fixed_current {
            output.set_ampere = ratings.current.map_or(f64::MAX, |ampere| ampere.0);
        }
        output.output_on |= ratings.not_switchable;
        if self.class == Class::FunctionGenerator {
            output.signal.get_or_insert(FIRST_SIGNAL);
        }
        Ok(output)
    }

    /// What the instrument says about its set values.
    fn set_values(&self, output: &Output) -> (f64, f64) {
        let ratings = &self.ratings;
        let selected = ratings.fixed_voltage && ratings.voltages.len() > 1;
        let unlimited = ratings.fixed_current && ratings.current.is_none();
        let known = |value, unknown| if unknown { f64::NAN } else { value };
        (
            known(output.set_volt, selected),
            known(output.set_ampere, unlimited),
        )
    }

    fn change(&self, change: impl FnOnce(&mut Output)) -> Result<(), Failure> {
        let mut output = self.load()?;
        output.controls_locked = true;
        change(&mut output);
        output.store(&self.path).map_err(Failure::Lost)
    }

    /// Voltage and current at an output that is switched off.
    ///
    /// @relation(SAF-026, scope=function)
    fn measure_off(&self) -> (f64, f64, bool) {
        match (when_off(&self.ratings), self.load) {
            (WhenOff::ZeroVolt, Some(ohm)) if ohm > 0.0 => (0.0, 0.0 - self.source / ohm, false),
            (WhenOff::ZeroVolt, _) | (_, None) => (0.0, 0.0, false),
            _ => (self.source, 0.0, false),
        }
    }

    fn read(&self) -> Result<pb::PowerSupplyState, Failure> {
        let mut output = self.load()?;
        let before = output.clone();
        let (volt, ampere, limited) = match output.signal {
            Some(signal) => {
                output.trip(signal);
                (f64::NAN, f64::NAN, false)
            }
            None => {
                // A protection may switch it off now.
                let on = output.measure(self.load, self.source);
                match output.output_on {
                    true => on,
                    false => self.measure_off(),
                }
            }
        };
        if output != before {
            output.store(&self.path).map_err(Failure::Lost)?;
        }
        let regulation = match (output.output_on, limited) {
            (false, _) => pb::Regulation::Unspecified,
            (true, limited) if limited == output.held.is_some() => pb::Regulation::ConstantVoltage,
            (true, _) => pb::Regulation::ConstantCurrent,
        };
        let tripped = match output.tripped {
            None => pb::Protection::Unspecified,
            Some(Trip::Ovp) => pb::Protection::OverVoltage,
            Some(Trip::Ocp) => pb::Protection::OverCurrent,
            Some(Trip::Opp) => pb::Protection::OverPower,
            Some(Trip::Uvp) => pb::Protection::UnderVoltage,
        };
        let (set_volt, set_ampere) = match output.signal {
            _ if output.held.is_some() => (f64::NAN, f64::NAN),
            Some(_) => (f64::NAN, f64::NAN),
            None => self.set_values(&output),
        };
        let measured = |value| match self.ratings.not_measured {
            true => f64::NAN,
            false => value,
        };
        Ok(pb::PowerSupplyState {
            output_on: output.output_on,
            set_volt,
            set_ampere,
            volt: measured(volt),
            ampere: measured(ampere),
            regulation: regulation.into(),
            tripped: tripped.into(),
            controls_locked: output.controls_locked,
            output: self.name.clone(),
            coupled_with: output.coupled_with,
            signal: output.signal.map(Into::into),
            held: output.held.map(Into::into),
        })
    }
}

/// The outputs of the instrument by name. One without a name if neither the
/// simulation nor the setup names any.
fn simulated(config: &Config) -> Vec<(String, SimulatedOutput)> {
    let simulation = &config.simulation;
    if !simulation.functions.is_empty() {
        let functions = simulation.functions.iter();
        let functions = functions.filter(|(_, function)| function.class.has_output());
        let outputs = functions.flat_map(|(name, function)| {
            let mut outputs = function.outputs.clone();
            if outputs.is_empty() {
                let is_own = |output: &&String| output.starts_with(&format!("{name}."));
                let own = config.outputs.iter().filter(is_own);
                outputs.extend(own.map(|own| {
                    let output = own[name.len() + 1..].to_string();
                    (output, SimulatedOutput::default())
                }));
            }
            if outputs.is_empty() {
                let output = SimulatedOutput {
                    load: function.load,
                    source: function.source,
                    ratings: function.ratings.clone(),
                };
                outputs.insert(String::new(), output);
            }
            let outputs = outputs.into_iter();
            outputs.map(move |(output, simulated)| (address(&[name, &output]), simulated))
        });
        return outputs.collect();
    }
    if !simulation.outputs.is_empty() {
        return simulation.outputs.clone().into_iter().collect();
    }
    if !config.outputs.is_empty() || !config.functions.is_empty() {
        let names = config.outputs.iter();
        return names
            .map(|name| (name.clone(), SimulatedOutput::default()))
            .collect();
    }
    let output = SimulatedOutput {
        load: simulation.load,
        source: simulation.source,
        ratings: simulation.ratings.clone(),
    };
    vec![(String::new(), output)]
}

/// Class of the function that an output belongs to.
fn class_of(config: &Config, output: &str) -> Class {
    let functions = Simulated::functions(config);
    let name = output.split_once('.').map_or(output, |(name, _)| name);
    let function = functions.iter().find(|function| function.name == name);
    let class = function.map(|function| function.class).or(config.class);
    class.unwrap_or(Class::PowerSupply)
}

/// Impedance of the output of most function generators.
const OUTPUT_OHM: f64 = 50.0;

/// A function generator always states its ratings, because a load in the setup
/// needs the impedance.
///
/// @relation(INS-019, INS-031, scope=function)
fn signal_ratings(ratings: &SimulatedRatings) -> pb::Ratings {
    let shapes = [
        pb::Shape::Sine,
        pb::Shape::Square,
        pb::Shape::Triangle,
        pb::Shape::Ramp,
        pb::Shape::Samples,
    ];
    pb::Ratings {
        unswitchable: ratings.not_switchable,
        switched_with: ratings.switched_with.clone(),
        signals: Some(pb::SignalRatings {
            shapes: shapes.map(Into::into).to_vec(),
            max_hertz: ratings.frequency.map(|frequency| frequency.0),
            max_volt: ratings.voltage.map(|volt| volt.0),
            output_ohm: Some(ratings.output_impedance.map_or(OUTPUT_OHM, |ohm| ohm.0)),
            ..Default::default()
        }),
        ..Default::default()
    }
}

fn when_off(ratings: &SimulatedRatings) -> WhenOff {
    ratings.when_off.unwrap_or(WhenOff::Disconnected)
}

fn ratings(class: Class, ratings: &SimulatedRatings) -> pb::Ratings {
    pb::Ratings {
        min_volt: Some(ratings.negative_voltage.map_or(0.0, |v| -v.0)),
        max_volt: ratings.voltage.map(|v| v.0),
        max_ampere: ratings.current.map(|a| a.0),
        max_watt: ratings.power.map(|w| w.0),
        max_ampere_in: ratings.current_in.map(|a| a.0),
        max_watt_in: ratings.power_in.map(|w| w.0),
        limits_power: false,
        volts: ratings.voltages.iter().map(|v| v.0).collect(),
        fixed_volt: ratings.fixed_voltage,
        fixed_ampere: ratings.fixed_current,
        unmeasured_volt: ratings.not_measured,
        unmeasured_ampere: ratings.not_measured,
        has_ocp: !ratings.without_thresholds,
        has_opp: !ratings.without_thresholds,
        unswitchable: ratings.not_switchable,
        switched_with: ratings.switched_with.clone(),
        signals: None,
        when_off: pb::WhenOff::from(when_off(ratings)) as i32,
        no_external_voltage: ratings.no_external_voltage,
        unmeasured_when_off: false,
        has_uvp: ratings.undervoltage_protection,
        holds_current: class == Class::SourceMeasureUnit && !ratings.without_set_current,
    }
}

/// @relation(INS-017, scope=class)
impl PowerSupplies for Simulated {
    /// It accepts every value. The service checks the ratings.
    const CHECKS_VALUES: bool = true;
    const HOLDS_CURRENT: bool = true;
    const COUPLING: pb::Coupling = pb::Coupling::Detected;

    /// @relation(INS-019, scope=function)
    fn outputs(config: &Config) -> Vec<pb::Output> {
        let outputs = simulated(config).into_iter();
        outputs
            .map(|(name, output)| pb::Output {
                ratings: match class_of(config, &name) {
                    Class::FunctionGenerator => {
                        Some(signal_ratings(&output.ratings.unwrap_or_default()))
                    }
                    // It still says what a simulated output always does.
                    class => Some(output.ratings.as_ref().map_or_else(
                        || pb::Ratings {
                            min_volt: None,
                            ..ratings(class, &SimulatedRatings::default())
                        },
                        |stated| ratings(class, stated),
                    )),
                },
                name,
            })
            .collect()
    }

    /// @relation(INS-019, scope=function)
    fn instrument(config: &Config) -> pb::InstrumentRatings {
        let connected = config.simulation.connected_terminals.iter();
        pb::InstrumentRatings {
            max_watt: config.simulation.total_power.map(|watt| watt.0),
            limits_power: false,
            connected: connected
                .map(|terminals| pb::ConnectedTerminals {
                    terminals: terminals.clone(),
                })
                .collect(),
        }
    }

    fn resolution(&self, _output: &str) -> (f64, f64) {
        (0.001, 0.0001)
    }

    fn connect(config: &Config) -> Result<(Self, pb::Connected), Failure> {
        let simulated = Self {
            channels: simulated(config)
                .into_iter()
                .map(|(name, output)| {
                    let address = address(&[&config.name, &name]);
                    Channel {
                        class: class_of(config, &name),
                        path: file(&config.state_dir, &address),
                        load: output.load.map(|Ohm(load)| load),
                        source: output.source.map_or(0.0, |volt| volt.0),
                        ratings: output.ratings.unwrap_or_default(),
                        name,
                    }
                })
                .collect(),
            fault: fault(&config.state_dir, &config.name),
            capture: None,
            inputs: mock_scope::Inputs::default(),
        };
        let info = || info(config);
        // The switch-off function opens a connection of its own, which works
        // although the driver hangs or has crashed.
        let fault = std::fs::read_to_string(&simulated.fault).unwrap_or_default();
        if matches!(fault.trim(), "hang" | "crash") {
            return Ok((
                Self {
                    fault: PathBuf::new(),
                    ..simulated
                },
                info(),
            ));
        }
        simulated.access()?;
        Ok((simulated, info()))
    }

    fn read(&mut self) -> Result<Vec<pb::PowerSupplyState>, Failure> {
        self.access()?;
        if std::fs::read_to_string(&self.fault).is_ok_and(|f| f.trim() == "refuse-read") {
            return Err(Failure::Refused("the instrument is busy".into()));
        }
        self.channels.iter().map(Channel::read).collect()
    }

    fn set(&mut self, output: &str, volt: Option<f64>, ampere: Option<f64>) -> Result<(), Failure> {
        if std::fs::read_to_string(&self.fault).is_ok_and(|f| f.trim() == "ignore-set") {
            return Ok(());
        }
        let ratings = &self.channel(output)?.ratings;
        if volt.is_some() && ratings.fixed_voltage || ampere.is_some() && ratings.fixed_current {
            return Err(Failure::Refused("this value cannot be set".into()));
        }
        self.change(output, |output| {
            output.held = None;
            output.set_volt = volt.unwrap_or(output.set_volt);
            output.set_ampere = ampere.unwrap_or(output.set_ampere);
        })
    }

    fn generate(
        &mut self,
        output: &str,
        signal: &pb::Signal,
        samples: &[f32],
    ) -> Result<(), Failure> {
        if std::fs::read_to_string(&self.fault).is_ok_and(|f| f.trim() == "ignore-set") {
            return Ok(());
        }
        if self.channel(output)?.class != Class::FunctionGenerator {
            return Err(Failure::Refused("the output has no signals".into()));
        }
        self.change(output, |output| {
            output.signal = Some(signal.into());
            output.samples = samples.to_vec();
        })
    }

    fn set_protection(
        &mut self,
        output: &str,
        volt: Option<f64>,
        ampere: Option<f64>,
        watt: Option<f64>,
    ) -> Result<(), Failure> {
        let without = self.channel(output)?.ratings.without_thresholds;
        let (ampere, watt) = (ampere.filter(|_| !without), watt.filter(|_| !without));
        self.change(output, |output| {
            output.ovp_volt = volt.or(output.ovp_volt);
            output.ocp_ampere = ampere.or(output.ocp_ampere);
            output.opp_watt = watt.or(output.opp_watt);
        })
    }

    fn set_negative_protection(
        &mut self,
        output: &str,
        volt: f64,
        ampere: Option<f64>,
    ) -> Result<(), Failure> {
        let without = self.channel(output)?.ratings.without_thresholds;
        self.change(output, |output| {
            output.ovp_negative_volt = Some(volt);
            output.ocp_in_ampere = ampere.filter(|_| !without).or(output.ocp_in_ampere);
        })
    }

    fn set_lowest_voltage(&mut self, output: &str, volt: f64) -> Result<(), Failure> {
        self.change(output, |output| output.uvp_volt = Some(volt))
    }

    fn hold(&mut self, output: &str, held: &pb::HeldCurrent) -> Result<(), Failure> {
        if std::fs::read_to_string(&self.fault).is_ok_and(|f| f.trim() == "ignore-set") {
            return Ok(());
        }
        self.change(output, |output| output.held = Some(held.into()))
    }

    fn switch(&mut self, output: &str, on: bool) -> Result<(), Failure> {
        let ratings = &self.channel(output)?.ratings;
        if ratings.not_switchable {
            return Err(Failure::Refused("this output cannot be switched".into()));
        }
        // @relation(SAF-017, scope=line)
        let others = ratings.switched_with.clone();
        let trips = std::fs::read_to_string(&self.fault).is_ok_and(|f| f.trim() == "trip");
        for (i, output) in [vec![output.to_string()], others]
            .concat()
            .iter()
            .enumerate()
        {
            let trips = on && trips && i > 0;
            self.change(output, |output| {
                output.output_on = on && !trips;
                if on {
                    output.tripped = trips.then_some(Trip::Ocp);
                }
            })?;
        }
        Ok(())
    }

    /// @relation(SAF-016, scope=function)
    fn switch_all_off(&mut self) -> Result<(), Failure> {
        self.access()?;
        let off = |channel: &Channel| channel.change(|output| output.output_on = false);
        // Every one, also if another one fails.
        let switchable = |channel: &&Channel| !channel.ratings.not_switchable;
        let channels = self.channels.iter().filter(switchable);
        let results: Vec<_> = channels.map(off).collect();
        results.into_iter().collect()
    }

    fn release(&mut self) -> Result<(), Failure> {
        self.access()?;
        let release = |channel: &Channel| channel.change(|output| output.controls_locked = false);
        self.channels.iter().try_for_each(release)
    }

    /// @relation(TST-016, scope=function)
    fn simulate(&mut self, output: &str, load_ohm: Option<f64>) -> Result<(), Failure> {
        self.channel(output)?.load = load_ohm;
        Ok(())
    }
}

/// The power supply and an oscilloscope in one instrument.
///
/// @relation(INS-011, INS-028, INS-030, scope=class)
impl Combined for Simulated {
    fn functions(config: &Config) -> Vec<Function> {
        let simulated = config.simulation.functions.iter();
        let simulated: Vec<_> = simulated
            .map(|(name, function)| Function {
                name: name.clone(),
                class: function.class,
            })
            .collect();
        match simulated.is_empty() {
            true => config.functions.clone(),
            false => simulated,
        }
    }

    /// A function generator can start the other functions.
    ///
    /// @relation(SYN-001, scope=function)
    fn triggers(config: &Config) -> Vec<pb::TriggerConnection> {
        let is = |name: &str, class| class_of(config, name) == class;
        let outputs = Simulated::outputs(config).into_iter();
        let outputs = Vec::from_iter(outputs.map(|output| output.name));
        let functions = Simulated::functions(config).into_iter();
        let scopes = functions.filter(|function| function.class == Class::Oscilloscope);
        let targets = scopes.map(|function| function.name).chain(outputs.clone());
        let targets = Vec::from_iter(targets);
        let generators = outputs.iter();
        let generators = generators.filter(|name| is(name, Class::FunctionGenerator));
        let from = |from: &String| {
            let others = targets.iter().filter(|to| *to != from);
            Vec::from_iter(others.map(|to| pb::TriggerConnection {
                from: from.clone(),
                to: to.clone(),
                delay_second: Some(50e-9),
                jitter_second: Some(5e-9),
            }))
        };
        generators.flat_map(from).collect()
    }

    fn start_capture(&mut self, settings: &pb::Capture) -> Result<(), Failure> {
        self.access()?;
        self.capture = Some(mock_scope::start(settings, &self.inputs, &self.fault)?);
        Ok(())
    }

    fn captured(&mut self) -> Result<Option<pb::Waveforms>, Failure> {
        let ready = |running: &mut mock_scope::Running| running.remaining().is_zero();
        let Some(running) = self.capture.take_if(ready) else {
            return Ok(None);
        };
        running.result().map(Some)
    }

    fn simulate_inputs(&mut self, inputs: &pb::SimulatedInputs) -> Result<(), Failure> {
        self.inputs = mock_scope::Inputs::new(inputs);
        Ok(())
    }
}

fn info(config: &Config) -> pb::Connected {
    let model = match config.class {
        _ if !Simulated::functions(config).is_empty() => "Simulated combined instrument",
        Some(Class::FunctionGenerator) => "Simulated function generator",
        Some(Class::SourceMeasureUnit) => "Simulated source measure unit",
        _ => "Simulated power supply",
    };
    pb::Connected {
        manufacturer: "DenLab".into(),
        model: model.into(),
        serial_number: String::new(),
        output_stays_on: true,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(set_volt: f64, set_ampere: f64) -> Output {
        Output {
            output_on: true,
            set_volt,
            set_ampere,
            ..Default::default()
        }
    }

    #[test]
    fn load_determines_the_current() {
        assert_eq!(on(5.0, 1.0).measure(Some(10.0), 0.0), (5.0, 0.5, false));
        assert_eq!(on(5.0, 0.1).measure(Some(10.0), 0.0), (1.0, 0.1, true));
        assert_eq!(on(5.0, 1.0).measure(None, 0.0), (5.0, 0.0, false));
        assert_eq!(on(0.0, 1.0).measure(Some(0.0), 0.0), (0.0, 0.0, false));
        assert_eq!(
            Output::default().measure(Some(10.0), 0.0),
            (0.0, 0.0, false)
        );
    }

    /// @relation(INS-022, scope=function)
    #[test]
    fn source_measure_unit_absorbs_the_power_of_a_source() {
        // A battery with 12 V and 1 Ohm.
        assert_eq!(on(11.0, 2.0).measure(Some(1.0), 12.0), (11.0, -1.0, false));
        assert_eq!(on(5.0, 2.0).measure(Some(1.0), 12.0), (10.0, -2.0, true));
        assert_eq!(on(-5.0, 1.0).measure(Some(10.0), 0.0), (-5.0, -0.5, false));
        let mut output = on(-5.0, 1.0);
        output.ovp_negative_volt = Some(0.0);
        assert_eq!(output.measure(None, 0.0), (0.0, 0.0, false));
        assert_eq!(output.tripped, Some(Trip::Ovp));
    }

    #[test]
    fn protection_switches_off() {
        let mut output = on(5.0, 1.0);
        output.ovp_volt = Some(4.0);
        assert_eq!(output.measure(None, 0.0), (0.0, 0.0, false));
        assert_eq!(output.tripped, Some(Trip::Ovp));
        assert!(!output.output_on);
    }
}
