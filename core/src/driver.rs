//! What every driver in Rust has in common: the driver protocol, the sign of
//! life and the switch-off function. A driver only implements [`PowerSupply`],
//! [`PowerSupplies`], [`Oscilloscope`] or [`Combined`].
//! `docs/driver-protocol.md` describes the same for other languages.
//!
//! @relation(ARCH-008, ARCH-009, SAF-009, scope=file)

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use prost::Message;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use zeromq::util::PeerIdentity;
use zeromq::{DealerSocket, Socket, SocketOptions, SocketRecv, SocketSend};

use crate::protocol::{self as pb, to_driver::Body as Request, to_service::Body as Answer};
use crate::service::AROUND_ZERO;
use crate::setup::{Class, Connection, Simulation};
use crate::signal::Signal;

/// Address of the service, for the driver.
pub const ENDPOINT: &str = "DENLAB_DRIVER_ENDPOINT";
/// Secret by which the service recognises the driver, used as ZeroMQ identity.
pub const TOKEN: &str = "DENLAB_DRIVER_TOKEN";
/// [`Config`] as JSON.
pub const CONFIG: &str = "DENLAB_DRIVER_CONFIG";

/// Exit code of a driver that the service has rejected.
pub const EXIT_REJECTED: u8 = 3;

/// Time until the service has answered the greeting.
const WELCOME_TIMEOUT: Duration = Duration::from_secs(10);
/// After that, the driver starts its switch-off function instead of waiting
/// any longer for its instrument.
const OFF_TIMEOUT: Duration = Duration::from_millis(500);
/// The switch-off function is the last resort, so it tries again for this time.
const RETRY: Duration = Duration::from_secs(2);

/// Time until a driver looks again whether a capture is ready.
const POLLING: Duration = Duration::from_millis(5);

/// What a driver needs to know about its instrument.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub name: String,
    /// Missing if the setup names functions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class: Option<Class>,
    /// The functions that the setup uses.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub functions: Vec<Function>,
    /// Folder for files of the driver.
    pub state_dir: PathBuf,
    pub simulation: Simulation,
    /// Names of the outputs that the setup uses, as in the messages. Empty if it
    /// names none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<String>,
    /// Where the instrument is connected. Empty if the setup does not say it.
    #[serde(default)]
    pub connection: Option<Connection>,
}

/// One of several functions of an instrument.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Function {
    pub name: String,
    pub class: Class,
}

/// Set values that are checked together.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Values {
    /// Empty if the outputs have no names.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub output: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ampere: Option<f64>,
}

const NO_LOWEST_VOLTAGE: &str = "the driver does not set the protection for the lowest voltage";
const NO_SET_CURRENT: &str = "the driver cannot hold a set current";
const NOT_SIMULATED: &str = "the instrument is not simulated";
const NO_NEGATIVE_PROTECTION: &str =
    "the driver does not set the protections for negative voltages and the current into +";

/// Why a driver could not carry out a request.
#[derive(Debug)]
pub enum Failure {
    /// The instrument answers, but the request was not carried out.
    Refused(String),
    /// The instrument does not answer any more.
    Lost(String),
}

type Outcome<T> = Result<T, Failure>;

/// Driver for a power supply with one output.
///
/// @relation(INS-001, scope=class)
pub trait PowerSupply: Sized + Send + 'static {
    /// Resolution of the set values in volts and amperes. Values read back may
    /// differ by half of it.
    const RESOLUTION: (f64, f64);
    /// Whether `check` is implemented. That is recommended (INS-013).
    const CHECKS_VALUES: bool = false;
    /// Whether `hold` is implemented. Then the ratings can state `holds_current`.
    const HOLDS_CURRENT: bool = false;

    /// Says why the instrument would not accept set values. This works without
    /// the instrument, so it has no access to one.
    fn check(_config: &Config, _values: Values) -> Result<(), String> {
        Ok(())
    }

    /// Ratings of the model, as far as they are known without the instrument.
    /// `connect` can state others for the actual instrument.
    ///
    /// @relation(INS-019, scope=function)
    fn ratings(_config: &Config) -> Option<pb::Ratings> {
        None
    }

    /// Opens the connection. This must not change anything on the instrument.
    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)>;
    fn read(&mut self) -> Outcome<pb::PowerSupplyState>;
    fn set(&mut self, volt: Option<f64>, ampere: Option<f64>) -> Outcome<()>;
    fn set_protection(
        &mut self,
        volt: Option<f64>,
        ampere: Option<f64>,
        watt: Option<f64>,
    ) -> Outcome<()>;
    /// The thresholds of a `SourceMeasureUnit` for negative voltages, without the
    /// sign, and for the current into `+`, as far as the instrument has them. With
    /// 0 V, no negative voltage may appear. The service only asks for this if the
    /// class is `SourceMeasureUnit`, whose drivers must implement it.
    ///
    /// @relation(SAF-025, scope=function)
    fn set_negative_protection(&mut self, _volt: f64, _ampere: Option<f64>) -> Outcome<()> {
        Err(Failure::Refused(NO_NEGATIVE_PROTECTION.into()))
    }
    /// Below this voltage, without the sign, the instrument must switch off by itself
    /// while the output absorbs power. The service only asks for this if the ratings
    /// state `has_uvp`.
    ///
    /// @relation(SAF-028, scope=function)
    fn set_lowest_voltage(&mut self, _volt: f64) -> Outcome<()> {
        Err(Failure::Refused(NO_LOWEST_VOLTAGE.into()))
    }
    /// From now on, the output holds a current. `set` ends that. The service only asks
    /// for this if the ratings state `holds_current`.
    ///
    /// @relation(INS-023, SAF-027, scope=function)
    fn hold(&mut self, _held: &pb::HeldCurrent) -> Outcome<()> {
        Err(Failure::Refused(NO_SET_CURRENT.into()))
    }
    fn switch(&mut self, on: bool) -> Outcome<()>;
    fn release(&mut self) -> Outcome<()>;
    /// Resistance at the output from now on, only for simulated instruments.
    fn simulate(&mut self, _load_ohm: Option<f64>) -> Outcome<()> {
        Err(Failure::Refused(NOT_SIMULATED.into()))
    }
}

/// Driver for a power supply with several outputs. Every output has a name.
///
/// @relation(INS-017, scope=class)
pub trait PowerSupplies: Sized + Send + 'static {
    /// Whether `check` is implemented. That is recommended (INS-013).
    const CHECKS_VALUES: bool = false;
    /// Whether `hold` is implemented. Then the ratings can state `holds_current`.
    const HOLDS_CURRENT: bool = false;
    /// Whether the driver notices that outputs are coupled in series, in parallel
    /// or by tracking. If it does, `read` states them in `coupled_with`. If it
    /// does not, DenLab shows a warning.
    ///
    /// @relation(INS-021, scope=line)
    const COUPLING: pb::Coupling = pb::Coupling::Unspecified;

    /// Says why the instrument would not accept set values for `values.output`.
    /// This works without the instrument, so it has no access to one.
    fn check(_config: &Config, _values: Values) -> Result<(), String> {
        Ok(())
    }

    /// All outputs of the model, also those that the setup does not use, with
    /// their ratings as far as they are known without the instrument.
    ///
    /// @relation(INS-019, scope=function)
    fn outputs(config: &Config) -> Vec<pb::Output>;

    /// What applies to all outputs of the model together: the highest power and
    /// the terminals that are connected inside the instrument.
    ///
    /// @relation(INS-019, scope=function)
    fn instrument(_config: &Config) -> pb::InstrumentRatings {
        pb::InstrumentRatings::default()
    }

    /// Resolution of the set values of an output in volts and amperes. Values
    /// read back may differ by half of it. For a function generator, the first
    /// one applies to amplitude and offset.
    fn resolution(&self, output: &str) -> (f64, f64);

    /// Opens the connection. This must not change anything on the instrument.
    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)>;
    /// Reads all outputs, also those that the setup does not use.
    fn read(&mut self) -> Outcome<Vec<pb::PowerSupplyState>>;
    fn set(&mut self, output: &str, volt: Option<f64>, ampere: Option<f64>) -> Outcome<()>;
    fn set_protection(
        &mut self,
        output: &str,
        volt: Option<f64>,
        ampere: Option<f64>,
        watt: Option<f64>,
    ) -> Outcome<()>;
    /// The thresholds of a `SourceMeasureUnit` for negative voltages, without the
    /// sign, and for the current into `+`, as far as the instrument has them. With
    /// 0 V, no negative voltage may appear. The service only asks for this if the
    /// class is `SourceMeasureUnit`, whose drivers must implement it.
    ///
    /// @relation(SAF-025, scope=function)
    fn set_negative_protection(
        &mut self,
        _output: &str,
        _volt: f64,
        _ampere: Option<f64>,
    ) -> Outcome<()> {
        Err(Failure::Refused(NO_NEGATIVE_PROTECTION.into()))
    }
    /// Below this voltage, without the sign, the instrument must switch off by itself
    /// while the output absorbs power. The service only asks for this if the ratings
    /// state `has_uvp`.
    ///
    /// @relation(SAF-028, scope=function)
    fn set_lowest_voltage(&mut self, _output: &str, _volt: f64) -> Outcome<()> {
        Err(Failure::Refused(NO_LOWEST_VOLTAGE.into()))
    }
    /// From now on, the output holds a current. `set` ends that. The service only asks
    /// for this if the ratings state `holds_current`.
    ///
    /// @relation(INS-023, SAF-027, scope=function)
    fn hold(&mut self, _output: &str, _held: &pb::HeldCurrent) -> Outcome<()> {
        Err(Failure::Refused(NO_SET_CURRENT.into()))
    }
    /// Switches an output, and with it those that only switch together with it.
    fn switch(&mut self, output: &str, on: bool) -> Outcome<()>;
    /// Switches off all outputs that can be switched, also those that the setup
    /// does not use. If one fails, it must still try the others.
    ///
    /// @relation(SAF-016, scope=function)
    fn switch_all_off(&mut self) -> Outcome<()>;
    /// Sets the signal of an output of the class `FunctionGenerator`. `samples` is
    /// one period of an own waveform. While the output is on, no value on the way
    /// may be outside of the old and the new signal.
    ///
    /// @relation(INS-031, scope=function)
    fn generate(&mut self, _output: &str, _signal: &pb::Signal, _samples: &[f32]) -> Outcome<()> {
        Err(Failure::Refused(
            "the output cannot generate signals".into(),
        ))
    }
    fn release(&mut self) -> Outcome<()>;
    /// Resistance at an output from now on, only for simulated instruments.
    fn simulate(&mut self, _output: &str, _load_ohm: Option<f64>) -> Outcome<()> {
        Err(Failure::Refused(NOT_SIMULATED.into()))
    }
}

/// An instrument with one output, which has no name.
struct Single<T> {
    device: T,
    unswitchable: bool,
}

impl<T: PowerSupply> PowerSupplies for Single<T> {
    const CHECKS_VALUES: bool = T::CHECKS_VALUES;
    const HOLDS_CURRENT: bool = T::HOLDS_CURRENT;

    fn check(config: &Config, values: Values) -> Result<(), String> {
        T::check(config, values)
    }
    fn outputs(config: &Config) -> Vec<pb::Output> {
        vec![pb::Output {
            name: String::new(),
            ratings: T::ratings(config),
        }]
    }
    fn resolution(&self, _output: &str) -> (f64, f64) {
        T::RESOLUTION
    }
    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)> {
        let unswitchable = T::ratings(config).is_some_and(|ratings| ratings.unswitchable);
        let single = |device| Self {
            device,
            unswitchable,
        };
        T::connect(config).map(|(device, info)| (single(device), info))
    }
    fn read(&mut self) -> Outcome<Vec<pb::PowerSupplyState>> {
        Ok(vec![self.device.read()?])
    }
    fn set(&mut self, _output: &str, volt: Option<f64>, ampere: Option<f64>) -> Outcome<()> {
        self.device.set(volt, ampere)
    }
    fn set_protection(
        &mut self,
        _output: &str,
        volt: Option<f64>,
        ampere: Option<f64>,
        watt: Option<f64>,
    ) -> Outcome<()> {
        self.device.set_protection(volt, ampere, watt)
    }
    fn set_negative_protection(
        &mut self,
        _output: &str,
        volt: f64,
        ampere: Option<f64>,
    ) -> Outcome<()> {
        self.device.set_negative_protection(volt, ampere)
    }
    fn set_lowest_voltage(&mut self, _output: &str, volt: f64) -> Outcome<()> {
        self.device.set_lowest_voltage(volt)
    }
    fn hold(&mut self, _output: &str, held: &pb::HeldCurrent) -> Outcome<()> {
        self.device.hold(held)
    }
    fn switch(&mut self, _output: &str, on: bool) -> Outcome<()> {
        self.device.switch(on)
    }
    fn switch_all_off(&mut self) -> Outcome<()> {
        match self.unswitchable {
            true => Ok(()),
            false => self.device.switch(false),
        }
    }
    fn release(&mut self) -> Outcome<()> {
        self.device.release()
    }
    fn simulate(&mut self, _output: &str, load_ohm: Option<f64>) -> Outcome<()> {
        self.device.simulate(load_ohm)
    }
}

/// Driver for an oscilloscope. It has no output that could be switched off.
///
/// @relation(INS-025, scope=class)
pub trait Oscilloscope: Sized + Send + 'static {
    /// Opens the connection.
    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)>;
    /// Only succeeds if the instrument still answers.
    fn read(&mut self) -> Outcome<()>;
    /// Refuses settings that the instrument does not have.
    fn capture(&mut self, settings: &pb::Capture) -> Outcome<pb::Waveforms>;
    /// What a simulated instrument sees from now on.
    fn simulate(&mut self, _inputs: &pb::SimulatedInputs) -> Outcome<()> {
        Err(Failure::Refused(NOT_SIMULATED.into()))
    }
}

/// Driver for an instrument with several functions, such as a power supply and
/// an oscilloscope in one case. The names of its outputs begin with the name of
/// their function, such as "supply.ch1", or are this name if the function has
/// only one output.
///
/// All methods run one after the other. So none of them may wait for a trigger,
/// otherwise nobody could switch off meanwhile.
///
/// @relation(INS-028, INS-030, scope=class)
pub trait Combined: PowerSupplies {
    /// All functions of the model, also those that the setup does not use.
    fn functions(config: &Config) -> Vec<Function>;
    /// Starts a capture with the function `settings.function` and returns at
    /// once. Refuses settings that the instrument does not have, or not while
    /// another function is used as now.
    fn start_capture(&mut self, _settings: &pb::Capture) -> Outcome<()> {
        Err(Failure::Refused("the instrument cannot capture".into()))
    }
    /// The samples of the capture that was started, `None` while it still waits.
    /// An error ends the capture, also if switching off had to abort it.
    fn captured(&mut self) -> Outcome<Option<pb::Waveforms>> {
        Ok(None)
    }
    /// What a simulated oscilloscope sees from now on.
    fn simulate_inputs(&mut self, _inputs: &pb::SimulatedInputs) -> Outcome<()> {
        Err(Failure::Refused(NOT_SIMULATED.into()))
    }
}

/// What the program of a driver needs, for every class of instruments.
trait Device: Sized + Send + 'static {
    const CHECKS_VALUES: bool = false;
    const COUPLING: pb::Coupling = pb::Coupling::Unspecified;
    /// The driver has to switch off by itself when the service is gone.
    const HAS_OUTPUT: bool;

    fn check(_config: &Config, _values: Values) -> Result<(), String> {
        Ok(())
    }
    /// All functions, if the instrument has several ones.
    fn functions(_config: &Config) -> Vec<Function> {
        Vec::new()
    }
    /// All outputs of the model, see [`PowerSupplies::outputs`].
    fn outputs(config: &Config) -> Vec<pb::Output>;
    fn instrument(_config: &Config) -> pb::InstrumentRatings {
        pb::InstrumentRatings::default()
    }
    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)>;
    /// `None` if the answer comes later from `waiting`.
    fn carry_out(&mut self, request: Request) -> Outcome<Option<Answer>>;
    /// The answer to the request that `carry_out` has not answered.
    fn waiting(&mut self) -> Outcome<Option<Answer>> {
        Ok(None)
    }
    /// The switch-off function, with a connection of its own.
    fn switch_off(config: &Config) -> Outcome<()>;
}

struct Supplies<T>(T);

impl<T: PowerSupplies> Device for Supplies<T> {
    const CHECKS_VALUES: bool = T::CHECKS_VALUES;
    const COUPLING: pb::Coupling = T::COUPLING;
    const HAS_OUTPUT: bool = true;

    fn check(config: &Config, values: Values) -> Result<(), String> {
        T::check(config, values)
    }

    fn outputs(config: &Config) -> Vec<pb::Output> {
        T::outputs(config)
    }

    fn instrument(config: &Config) -> pb::InstrumentRatings {
        T::instrument(config)
    }

    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)> {
        T::connect(config).map(|(device, info)| (Self(device), info))
    }

    fn carry_out(&mut self, request: Request) -> Outcome<Option<Answer>> {
        carry_out(&mut self.0, request).map(|all| Some(states(all)))
    }

    fn switch_off(config: &Config) -> Outcome<()> {
        let (mut device, _) = T::connect(config)?;
        device.switch_all_off()?;
        let mut outputs = T::outputs(config);
        outputs.retain(is_unswitchable);
        let can_be_off = |state: &&pb::PowerSupplyState| {
            let mut unswitchable = outputs.iter();
            !unswitchable.any(|output| output.name == state.output)
        };
        let states = device.read()?;
        let mut states = states.iter().filter(can_be_off);
        match states.find(|state| state.output_on) {
            Some(state) if state.output.is_empty() => {
                Err(Failure::Refused("the output is still on".into()))
            }
            Some(state) => {
                let reason = format!("the output {} is still on", state.output);
                Err(Failure::Refused(reason))
            }
            None => Ok(()),
        }
    }
}

struct Functions<T>(Supplies<T>);

impl<T: Combined> Device for Functions<T> {
    const CHECKS_VALUES: bool = T::CHECKS_VALUES;
    const COUPLING: pb::Coupling = T::COUPLING;
    const HAS_OUTPUT: bool = true;

    fn check(config: &Config, values: Values) -> Result<(), String> {
        T::check(config, values)
    }

    fn functions(config: &Config) -> Vec<Function> {
        T::functions(config)
    }

    fn outputs(config: &Config) -> Vec<pb::Output> {
        T::outputs(config)
    }

    fn instrument(config: &Config) -> pb::InstrumentRatings {
        T::instrument(config)
    }

    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)> {
        Supplies::connect(config).map(|(device, info)| (Self(device), info))
    }

    fn carry_out(&mut self, request: Request) -> Outcome<Option<Answer>> {
        match request {
            Request::Capture(settings) => {
                let device = &mut self.0 .0;
                device.start_capture(&settings).map(|()| None)
            }
            Request::Simulate(pb::Simulate {
                inputs: Some(inputs),
                ..
            }) => {
                self.0 .0.simulate_inputs(&inputs)?;
                self.0.carry_out(Request::Read(pb::Read {}))
            }
            request => self.0.carry_out(request),
        }
    }

    fn waiting(&mut self) -> Outcome<Option<Answer>> {
        let captured = self.0 .0.captured()?;
        Ok(captured.map(Answer::Waveforms))
    }

    fn switch_off(config: &Config) -> Outcome<()> {
        Supplies::<T>::switch_off(config)
    }
}

struct Scope<T>(T);

impl<T: Oscilloscope> Device for Scope<T> {
    const HAS_OUTPUT: bool = false;

    /// It has none, which counts as one without a name and without ratings.
    fn outputs(_config: &Config) -> Vec<pb::Output> {
        vec![pb::Output::default()]
    }

    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)> {
        T::connect(config).map(|(device, info)| (Self(device), info))
    }

    fn carry_out(&mut self, request: Request) -> Outcome<Option<Answer>> {
        match request {
            Request::Read(_) => self.0.read()?,
            Request::Capture(settings) => {
                let waveforms = self.0.capture(&settings)?;
                return Ok(Some(Answer::Waveforms(waveforms)));
            }
            Request::Simulate(pb::Simulate {
                inputs: Some(inputs),
                ..
            }) => self.0.simulate(&inputs)?,
            Request::Stop(_) => {}
            _ => return Err(Failure::Refused("an oscilloscope cannot do that".into())),
        }
        Ok(Some(Answer::Oscilloscope(pb::OscilloscopeState {})))
    }

    fn switch_off(_config: &Config) -> Outcome<()> {
        Ok(())
    }
}

/// Compares set values with the ones read back from the instrument.
///
/// @relation(INS-016, scope=function)
fn compare<T: PowerSupplies>(
    device: &T,
    states: &[pb::PowerSupplyState],
    output: &str,
    volt: Option<f64>,
    ampere: Option<f64>,
) -> Outcome<()> {
    let state = states.iter().find(|state| state.output == output);
    let state = state.ok_or_else(|| Failure::Refused(format!("there is no output {output}")))?;
    let resolution = device.resolution(output);
    for (wanted, actual, resolution, unit) in [
        (volt, state.set_volt, resolution.0, "V"),
        (ampere, state.set_ampere, resolution.1, "A"),
    ] {
        // Not a number: DenLab cannot set it.
        let Some(wanted) = wanted.filter(|wanted| !wanted.is_nan()) else {
            continue;
        };
        // Instruments often calculate with 32 bit, so a little more than half.
        if actual.is_nan() || (wanted - actual).abs() > resolution * 0.51 {
            return Err(Failure::Refused(format!(
                "the instrument is set to {actual} {unit} instead of {wanted} {unit}"
            )));
        }
    }
    Ok(())
}

/// Compares a set current with the one read back from the instrument.
///
/// @relation(INS-016, SAF-027, scope=function)
fn compare_held<T: PowerSupplies>(
    device: &T,
    states: &[pb::PowerSupplyState],
    output: &str,
    wanted: &pb::HeldCurrent,
) -> Outcome<()> {
    let state = states.iter().find(|state| state.output == output);
    let actual = state.and_then(|state| state.held.as_ref());
    let actual =
        actual.ok_or_else(|| Failure::Refused("the output is not set to hold a current".into()))?;
    let (volt, ampere) = device.resolution(output);
    // Some instruments cannot set exactly 0 V. The service checks what they report.
    let is_near = wanted.lowest_volt == 0.0 && (-AROUND_ZERO..=0.0).contains(&actual.lowest_volt);
    let lowest = if is_near { 0.0 } else { actual.lowest_volt };
    for (wanted, actual, resolution, unit) in [
        (wanted.ampere, actual.ampere, ampere, "A"),
        (wanted.highest_volt, actual.highest_volt, volt, "V"),
        (wanted.lowest_volt, lowest, volt, "V"),
    ] {
        if actual.is_nan() || (wanted - actual).abs() > resolution * 0.51 {
            return Err(Failure::Refused(format!(
                "the instrument is set to {actual} {unit} instead of {wanted} {unit}"
            )));
        }
    }
    Ok(())
}

fn holds_current(states: &[pb::PowerSupplyState], output: &str) -> bool {
    let state = states.iter().find(|state| state.output == output);
    state.is_some_and(|state| state.held.is_some())
}

/// Refuses to change between a set voltage and a set current while the output is on.
///
/// @relation(INS-023, scope=function)
fn same_mode_or_off(
    states: &[pb::PowerSupplyState],
    output: &str,
    holds_current: bool,
) -> Outcome<()> {
    let state = states.iter().find(|state| state.output == output);
    match state {
        Some(state) if state.output_on && state.held.is_some() != holds_current => {
            Err(Failure::Refused(
                "the output must be off to change between a set voltage and a set current".into(),
            ))
        }
        _ => Ok(()),
    }
}

/// Compares a signal with the one read back from the instrument.
///
/// @relation(INS-016, INS-031, scope=function)
fn compare_signal<T: PowerSupplies>(
    device: &T,
    states: &[pb::PowerSupplyState],
    output: &str,
    wanted: &pb::Signal,
) -> Outcome<()> {
    let state = states.iter().find(|state| state.output == output);
    let actual = state.and_then(|state| state.signal.as_ref());
    let actual = actual.ok_or_else(|| Failure::Refused("the signal cannot be read back".into()))?;
    let (volt, _) = device.resolution(output);
    let near = |a: f64, b: f64, tolerance: f64| (a - b).abs() <= tolerance;
    let same = actual.shape == wanted.shape
        && (actual.periods, actual.sample_count) == (wanted.periods, wanted.sample_count)
        && near(actual.hertz, wanted.hertz, wanted.hertz * 1e-4)
        && near(actual.peak_volt, wanted.peak_volt, volt * 0.51)
        && near(actual.offset_volt, wanted.offset_volt, volt * 0.51);
    match same {
        true => Ok(()),
        false => Err(Failure::Refused(format!(
            "the instrument is set to another signal: {} instead of {}",
            Signal::from(actual),
            Signal::from(wanted)
        ))),
    }
}

/// Refuses an output that is coupled with another one: a set value would change
/// both, and nobody has checked the limits of the other one.
///
/// @relation(INS-021, scope=function)
fn uncoupled(states: &[pb::PowerSupplyState], output: &str) -> Outcome<()> {
    let Some((one, other)) = states.iter().find_map(|state| {
        let mut others = state.coupled_with.iter();
        let other = others.find(|other| state.output == output || *other == output)?;
        Some((&state.output, other))
    }) else {
        return Ok(());
    };
    Err(Failure::Refused(format!(
        "the outputs {one} and {other} are coupled on the instrument. DenLab only sets and \
         switches on outputs that are not coupled"
    )))
}

fn carry_out<T: PowerSupplies>(
    device: &mut T,
    request: Request,
) -> Outcome<Vec<pb::PowerSupplyState>> {
    match request {
        Request::Read(_) => {}
        Request::Set(set) => {
            if T::COUPLING == pb::Coupling::Detected {
                uncoupled(&device.read()?, &set.output)?;
            }
            if let Some(held) = &set.held {
                same_mode_or_off(&device.read()?, &set.output, true)?;
                device.hold(&set.output, held)?;
                let states = device.read()?;
                compare_held(device, &states, &set.output, held)?;
                return Ok(states);
            }
            if T::HOLDS_CURRENT {
                same_mode_or_off(&device.read()?, &set.output, false)?;
            }
            device.set(&set.output, set.volt, set.ampere)?;
            let states = device.read()?;
            if holds_current(&states, &set.output) {
                return Err(Failure::Refused("the output still holds a current".into()));
            }
            compare(device, &states, &set.output, set.volt, set.ampere)?;
            return Ok(states);
        }
        Request::Generate(generate) => {
            let output = &generate.output;
            let signal = generate.signal.unwrap_or_default();
            if T::COUPLING == pb::Coupling::Detected {
                uncoupled(&device.read()?, output)?;
            }
            device.generate(output, &signal, &generate.samples)?;
            let states = device.read()?;
            compare_signal(device, &states, output, &signal)?;
            return Ok(states);
        }
        // @relation(SAF-003, SAF-017, INS-016, scope=line)
        Request::SwitchOn(on) => {
            let all = || std::iter::once(&on).chain(&on.together);
            if T::COUPLING == pb::Coupling::Detected {
                // The thresholds could change those of the other output too.
                let states = device.read()?;
                all().try_for_each(|on| uncoupled(&states, &on.output))?;
            }
            for on in all() {
                device.set_protection(&on.output, on.ovp_volt, on.ocp_ampere, on.opp_watt)?;
                if let Some(volt) = on.ovp_negative_volt {
                    device.set_negative_protection(&on.output, volt, on.ocp_in_ampere)?;
                }
                // @relation(SAF-028, scope=line)
                if let Some(volt) = on.uvp_volt {
                    device.set_lowest_voltage(&on.output, volt)?;
                }
            }
            let states = device.read()?;
            for on in all() {
                uncoupled(&states, &on.output)?;
                let (volt, ampere) = (Some(on.set_volt), Some(on.set_ampere));
                compare(device, &states, &on.output, volt, ampere)?;
                match &on.held {
                    Some(held) => compare_held(device, &states, &on.output, held)?,
                    // Whatever the driver says about its set values.
                    None if holds_current(&states, &on.output) => {
                        return Err(Failure::Refused(
                            "the output is set to hold a current".into(),
                        ))
                    }
                    None => {}
                }
                if let Some(signal) = &on.signal {
                    compare_signal(device, &states, &on.output, signal)?;
                }
            }
            device.switch(&on.output, true)?;
        }
        // @relation(SAF-016, scope=line)
        Request::SwitchOff(off) if off.output.is_empty() => device.switch_all_off()?,
        Request::SwitchOff(off) => device.switch(&off.output, false)?,
        Request::Release(_) | Request::Stop(_) => device.release()?,
        Request::Simulate(simulate) => device.simulate(&simulate.output, simulate.load_ohm)?,
        _ => return Err(Failure::Refused("unknown request".into())),
    }
    device.read()
}

/// The answer with the state of the outputs.
fn states(mut states: Vec<pb::PowerSupplyState>) -> Answer {
    match &states[..] {
        [state] if state.output.is_empty() => Answer::PowerSupply(states.remove(0)),
        _ => Answer::PowerSupplies(pb::PowerSupplyStates { outputs: states }),
    }
}

/// The first message, with the outputs of the instrument.
///
/// @relation(ARCH-012, INS-019, scope=function)
fn hello<T: Device>(class: Option<Class>, config: &Config) -> pb::Hello {
    let mut outputs = T::outputs(config);
    let functions = T::functions(config).into_iter();
    let functions = functions.map(|function| pb::Function {
        name: function.name,
        instrument_class: function.class.to_string(),
    });
    let hello = pb::Hello {
        protocol_version: pb::VERSION,
        instrument_class: class.map_or(String::new(), |class| class.to_string()),
        functions: functions.collect(),
        checks_values: T::CHECKS_VALUES,
        coupling: T::COUPLING.into(),
        instrument: Some(T::instrument(config)),
        ..Default::default()
    };
    let all_switchable = !outputs.iter().any(is_unswitchable);
    let mut hello = match &outputs[..] {
        [output] if output.name.is_empty() => pb::Hello {
            ratings: outputs.remove(0).ratings,
            ..hello
        },
        _ => pb::Hello {
            protocol_version: pb::VERSION_OUTPUTS,
            outputs,
            ..hello
        },
    };
    if !all_switchable {
        hello.protocol_version = pb::VERSION_SWITCHING;
    }
    // @relation(SAF-017, scope=line)
    let mut ratings = hello.outputs.iter().flat_map(|output| &output.ratings);
    if ratings.any(|ratings| !ratings.switched_with.is_empty()) {
        hello.protocol_version = pb::VERSION_TOGETHER;
    }
    // @relation(INS-028, scope=line)
    if !hello.functions.is_empty() {
        hello.protocol_version = pb::VERSION_FUNCTIONS;
    }
    hello
}

/// @relation(SAF-018, scope=function)
fn is_unswitchable(output: &pb::Output) -> bool {
    let ratings = output.ratings.as_ref();
    ratings.is_some_and(|ratings| ratings.unswitchable)
}

/// What the thread of the instrument has to do.
enum Job {
    Request(u64, Request),
    /// The driver itself waits for this one.
    Internal(Request, oneshot::Sender<bool>),
}

impl Job {
    fn request(&self) -> &Request {
        match self {
            Self::Request(_, request) | Self::Internal(request, _) => request,
        }
    }

    /// Whether switching off `output` replaces this job. An empty name stands
    /// for all outputs.
    fn is_replaced(&self, output: &str) -> bool {
        match self.request() {
            // What a simulation is connected to has nothing to do with the output.
            Request::Simulate(_) => false,
            _ if output.is_empty() => true,
            // It would switch on this output again.
            Request::SwitchOn(on) if on.together.iter().any(|on| on.output == output) => true,
            Request::Set(pb::Set { output: own, .. })
            | Request::Generate(pb::Generate { output: own, .. })
            | Request::SwitchOn(pb::SwitchOn { output: own, .. })
            | Request::SwitchOff(pb::SwitchOff { output: own }) => own == output,
            _ => false,
        }
    }
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    added: Condvar,
}

impl Queue {
    fn next(&self) -> Job {
        let mut jobs = self.jobs.lock().unwrap();
        loop {
            match jobs.pop_front() {
                Some(job) => return job,
                None => jobs = self.added.wait(jobs).unwrap(),
            }
        }
    }

    /// Like `next`, but only waits for this time.
    fn next_within(&self, limit: Duration) -> Option<Job> {
        let jobs = self.jobs.lock().unwrap();
        let is_empty = |jobs: &mut VecDeque<Job>| jobs.is_empty();
        let waited = self.added.wait_timeout_while(jobs, limit, is_empty);
        waited.unwrap().0.pop_front()
    }

    /// Adds a job. Switching off goes before everything that still waits, and
    /// returns the numbers of the requests that it replaces.
    fn add(&self, job: Job) -> Vec<u64> {
        let mut jobs = self.jobs.lock().unwrap();
        let mut replaced = Vec::new();
        if let Request::SwitchOff(off) = job.request() {
            let (go, stay): (Vec<Job>, Vec<Job>) =
                jobs.drain(..).partition(|job| job.is_replaced(&off.output));
            replaced.extend(go.into_iter().filter_map(|job| match job {
                Job::Request(id, _) => Some(id),
                Job::Internal(..) => None,
            }));
            jobs.push_back(job);
            jobs.extend(stay);
        } else {
            jobs.push_back(job);
        }
        self.added.notify_one();
        replaced
    }
}

/// Clock of the service, derived from the time in its messages (ARCH-011).
///
/// A message is always late, sometimes more than the one before. So the message
/// that says the latest time is the most exact one. Otherwise the clock would
/// jump back, and a new state would look older than the one before.
struct Clock {
    started: Instant,
    /// Own time of the most exact message, and by how much the service is ahead.
    best: Mutex<(i64, i64)>,
}

/// By this part of the time, a message loses exactness. It is more than two
/// clocks can differ, and still the clock never goes back.
const DRIFT: i64 = 1000;

impl Clock {
    fn set(&self, service_time_ns: u64) {
        let mut best = self.best.lock().unwrap();
        let own = self.started.elapsed().as_nanos() as i64;
        let service = service_time_ns as i64;
        if service > Self::at(*best, own) {
            *best = (own, service - own);
        }
    }
    fn at((set, offset): (i64, i64), own: i64) -> i64 {
        own + offset - (own - set) / DRIFT
    }
    fn now(&self) -> u64 {
        let best = self.best.lock().unwrap();
        Self::at(*best, self.started.elapsed().as_nanos() as i64) as u64
    }
}

fn failed(failure: Failure) -> Answer {
    let (reason, connection_lost) = match failure {
        Failure::Refused(reason) => (reason, false),
        Failure::Lost(reason) => (reason, true),
    };
    Answer::Failed(pb::Failed {
        reason,
        connection_lost,
    })
}

/// What the service has told this driver about its instrument.
pub fn config() -> Result<Config, String> {
    std::env::var(CONFIG)
        .map_err(|_| format!("{CONFIG} is not set. The service starts the drivers."))
        .and_then(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
}

/// Runs a driver as a program: `run` connects to the service, `switch-off` is
/// the switch-off function, which needs neither the service nor the driver, and
/// `check` checks set values without the instrument.
///
/// @relation(SAF-010, scope=function)
pub fn main<T: PowerSupply>(class: Class, mode: &str) -> ExitCode {
    main_outputs::<Single<T>>(class, mode)
}

/// Like [`main`], for an instrument whose outputs have names, and for every
/// function generator. The latter implements [`PowerSupplies::generate`] instead of
/// `set`. If it has only one output, its name can be empty.
pub fn main_outputs<T: PowerSupplies>(class: Class, mode: &str) -> ExitCode {
    program::<Supplies<T>>(Some(class), mode)
}

/// Like [`main`], for an oscilloscope.
pub fn oscilloscope<T: Oscilloscope>(mode: &str) -> ExitCode {
    program::<Scope<T>>(Some(Class::Oscilloscope), mode)
}

/// Like [`main`], for an instrument with several functions.
pub fn combined<T: Combined>(mode: &str) -> ExitCode {
    program::<Functions<T>>(None, mode)
}

fn program<T: Device>(class: Option<Class>, mode: &str) -> ExitCode {
    let config = match config() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    if mode == "check" {
        return check_all::<T>(&config);
    }
    if mode == "switch-off" {
        let started = Instant::now();
        loop {
            match T::switch_off(&config) {
                Ok(()) => return ExitCode::SUCCESS,
                Err(_) if started.elapsed() < RETRY => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(Failure::Refused(reason) | Failure::Lost(reason)) => {
                    eprintln!("{}: switching off failed: {reason}", config.name);
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime starts");
    match runtime.block_on(run::<T>(class, config.clone())) {
        Ok(code) => {
            // Without waiting for an instrument that hangs.
            runtime.shutdown_background();
            code
        }
        Err(error) => {
            eprintln!("{}: {error}", config.name);
            ExitCode::FAILURE
        }
    }
}

/// Reads a list of set values and writes for each why it is not valid, or null.
///
/// @relation(INS-013, scope=function)
fn check_all<T: Device>(config: &Config) -> ExitCode {
    let values: Vec<Values> = match serde_json::from_reader(std::io::stdin()) {
        Ok(values) if T::CHECKS_VALUES => values,
        Ok(_) => return ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{}: {error}", config.name);
            return ExitCode::FAILURE;
        }
    };
    let reasons: Vec<_> = values
        .into_iter()
        .map(|values| T::check(config, values).err())
        .collect();
    println!("{}", serde_json::json!(reasons));
    ExitCode::SUCCESS
}

async fn run<T: Device>(
    class: Option<Class>,
    config: Config,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut options = SocketOptions::default();
    options.peer_identity(PeerIdentity::try_from(std::env::var(TOKEN)?.into_bytes())?);
    let mut socket = DealerSocket::with_options(options);
    socket.connect(&std::env::var(ENDPOINT)?).await?;
    let hello = pb::ToService {
        reply_to: 0,
        service_time_ns: 0,
        body: Some(Answer::Hello(hello::<T>(class, &config))),
    };
    socket.send(hello.encode_to_vec().into()).await?;
    let (mut sender, mut receiver) = socket.split();

    let clock = Arc::new(Clock {
        started: Instant::now(),
        best: Mutex::default(),
    });
    let queue = Arc::new(Queue::default());
    let connected = Arc::new(AtomicBool::new(false));
    let (answers, mut answered) = mpsc::unbounded_channel::<pb::ToService>();
    let answer = {
        let clock = clock.clone();
        move |reply_to, body| {
            // An error only means that the driver is ending.
            let _ = answers.send(pb::ToService {
                reply_to,
                service_time_ns: clock.now(),
                body: Some(body),
            });
        }
    };
    tokio::spawn(async move {
        while let Some(message) = answered.recv().await {
            if sender.send(message.encode_to_vec().into()).await.is_err() {
                break;
            }
        }
    });

    let mut limit = WELCOME_TIMEOUT;
    let mut last_message = Instant::now();
    loop {
        // Everything except the sign of life waits in the thread of the
        // instrument, so an instrument that hangs does not delay this.
        let remaining = limit.saturating_sub(last_message.elapsed());
        let frames = match timeout(remaining, receiver.recv()).await {
            Ok(Ok(frames)) => frames,
            // A connection that was reset, as on Windows when the service is
            // gone. The time without a sign of life counts all the same.
            Ok(Err(_)) if last_message.elapsed() < limit => {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            Ok(Err(_)) | Err(_) => {
                eprintln!("{}: the service does not respond", config.name);
                if T::HAS_OUTPUT && connected.load(Ordering::Acquire) {
                    switch_off_alone(&queue).await?;
                }
                return Ok(ExitCode::FAILURE);
            }
        };
        let Some(message) = frames
            .get(0)
            .and_then(|frame| pb::ToDriver::decode(&frame[..]).ok())
        else {
            continue;
        };
        last_message = Instant::now();
        clock.set(message.service_time_ns);
        match message.body {
            Some(Request::Welcome(welcome)) => {
                limit = Duration::from_millis(welcome.heartbeat_timeout_ms.into());
                let (queue, config) = (queue.clone(), config.clone());
                let (answer, connected) = (answer.clone(), connected.clone());
                std::thread::spawn(move || {
                    let mut device = match T::connect(&config) {
                        Ok((device, info)) => {
                            connected.store(true, Ordering::Release);
                            answer(message.id, Answer::Connected(info));
                            device
                        }
                        Err(failure) => return answer(message.id, failed(failure)),
                    };
                    operate(&mut device, &queue, answer)
                });
            }
            Some(Request::Reject(reject)) => {
                eprintln!("{}: {}", config.name, reject.reason);
                return Ok(ExitCode::from(EXIT_REJECTED));
            }
            Some(Request::Stop(stop)) => {
                internal(&queue, Request::Stop(stop)).await;
                return Ok(ExitCode::SUCCESS);
            }
            Some(Request::Heartbeat(_)) | None => {}
            Some(request) => {
                for id in queue.add(Job::Request(message.id, request)) {
                    let reason = "replaced by switching off".to_string();
                    answer(id, failed(Failure::Refused(reason)));
                }
            }
        }
    }
}

/// Carries out the jobs, one after the other. While a request waits for its
/// answer, it goes on with the others.
///
/// @relation(INS-030, scope=function)
fn operate<T: Device>(device: &mut T, queue: &Queue, answer: impl Fn(u64, Answer)) {
    let mut waiting = None;
    loop {
        let job = match waiting {
            None => Some(queue.next()),
            Some(_) => queue.next_within(POLLING),
        };
        match job {
            Some(Job::Request(id, Request::Capture(_))) if waiting.is_some() => {
                let reason = "another capture is still running".to_string();
                answer(id, failed(Failure::Refused(reason)));
            }
            Some(Job::Request(id, request)) => match device.carry_out(request) {
                Ok(Some(body)) => answer(id, body),
                Ok(None) => waiting = Some(id),
                Err(failure) => answer(id, failed(failure)),
            },
            Some(Job::Internal(request, done)) => {
                let _ = done.send(device.carry_out(request).is_ok());
            }
            None => {}
        }
        if let Some(id) = waiting {
            let result = device.waiting().unwrap_or_else(|e| Some(failed(e)));
            if let Some(body) = result {
                answer(id, body);
                waiting = None;
            }
        }
    }
}

async fn internal(queue: &Queue, request: Request) -> bool {
    let (done, wait) = oneshot::channel();
    queue.add(Job::Internal(request, done));
    matches!(timeout(OFF_TIMEOUT, wait).await, Ok(Ok(true)))
}

/// The service is gone (SAF-009).
async fn switch_off_alone(queue: &Queue) -> std::io::Result<()> {
    if internal(queue, Request::SwitchOff(pb::SwitchOff::default())).await {
        internal(queue, Request::Stop(pb::Stop {})).await;
        return Ok(());
    }
    // This process still holds the connection, so it ends without waiting for
    // the function.
    let mut arguments: Vec<_> = std::env::args_os().skip(1).collect();
    arguments.pop();
    std::process::Command::new(std::env::current_exe()?)
        .args(arguments)
        .arg("switch-off")
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @relation(INS-017, SAF-016, scope=function)
    #[test]
    fn switching_off_one_output_does_not_replace_requests_for_others() {
        let set = |output: &str| {
            Request::Set(pb::Set {
                output: output.into(),
                ..Default::default()
            })
        };
        let off = |output: &str| {
            Request::SwitchOff(pb::SwitchOff {
                output: output.into(),
            })
        };
        let queue = Queue::default();
        for (id, output) in [(1, "ch1"), (2, "ch2")] {
            queue.add(Job::Request(id, set(output)));
        }
        queue.add(Job::Request(3, Request::Read(pb::Read {})));
        assert_eq!(queue.add(Job::Request(4, off("ch1"))), [1]);
        let first = queue.next();
        assert!(
            matches!(first, Job::Request(4, _)),
            "switching off is first"
        );
        assert_eq!(queue.add(Job::Request(5, off(""))), [2, 3]);
        assert!(matches!(queue.next(), Job::Request(5, _)));
        // @relation(SAF-017, scope=line)
        let on = |output: &str, together: &[&str]| pb::SwitchOn {
            output: output.into(),
            together: together
                .iter()
                .map(|output| pb::SwitchOn {
                    output: output.to_string(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        for (id, on) in [(6, on("ch1", &["ch2"])), (7, on("ch3", &[]))] {
            queue.add(Job::Request(id, Request::SwitchOn(on)));
        }
        assert_eq!(queue.add(Job::Request(8, off("ch2"))), [6]);
    }

    /// @relation(SAF-017, INS-016, scope=function)
    #[test]
    fn values_of_all_outputs_that_switch_together_are_compared() {
        let directory = tempfile::tempdir().unwrap();
        let ratings = |other| serde_json::json!({"ratings": {"switched_with": [other]}});
        let config = serde_json::json!({
            "name": "supply",
            "class": "PowerSupply",
            "state_dir": directory.path(),
            "simulation": {"outputs": {"a": ratings("b"), "b": ratings("a")}},
        });
        let config: Config = serde_json::from_value(config).unwrap();
        let (mut device, _) = crate::mock::Simulated::connect(&config).unwrap();
        device.set("b", Some(5.0), Some(1.0)).unwrap();
        let mut on = |volt| {
            let on = |output: &str, set_volt, set_ampere| pb::SwitchOn {
                output: output.into(),
                set_volt,
                set_ampere,
                ..Default::default()
            };
            let together = vec![on("b", volt, 1.0)];
            let a = on("a", 0.0, 0.0);
            carry_out(
                &mut device,
                Request::SwitchOn(pb::SwitchOn { together, ..a }),
            )
        };
        assert!(on(4.0).is_err());
        let states = on(5.0).unwrap();
        assert!(states.iter().all(|state| state.output_on));
    }

    /// @relation(INS-023, SAF-027, scope=function)
    #[test]
    fn mode_does_not_change_while_the_output_is_on() {
        let directory = tempfile::tempdir().unwrap();
        let config = serde_json::json!({
            "name": "smu",
            "class": "SourceMeasureUnit",
            "state_dir": directory.path(),
            "simulation": {},
        });
        let config: Config = serde_json::from_value(config).unwrap();
        let (mut device, _) = crate::mock::Simulated::connect(&config).unwrap();
        let held = pb::HeldCurrent {
            ampere: 1.0,
            highest_volt: 5.0,
            lowest_volt: 0.0,
        };
        let voltage = pb::Set {
            volt: Some(1.0),
            ampere: Some(1.0),
            ..Default::default()
        };
        let current = pb::Set {
            held: Some(held),
            ..Default::default()
        };
        for (first, second) in [(voltage.clone(), current.clone()), (current, voltage)] {
            carry_out(&mut device, Request::Set(first.clone())).unwrap();
            let on = pb::SwitchOn {
                set_volt: first.volt.unwrap_or(f64::NAN),
                set_ampere: first.ampere.unwrap_or(f64::NAN),
                held: first.held,
                ..Default::default()
            };
            // The service has checked another mode.
            let mut other = pb::SwitchOn {
                held: second.held,
                ..on.clone()
            };
            (other.set_volt, other.set_ampere) = (f64::NAN, f64::NAN);
            assert!(carry_out(&mut device, Request::SwitchOn(other)).is_err());
            let states = carry_out(&mut device, Request::SwitchOn(on)).unwrap();
            assert!(states[0].output_on);
            let failure = carry_out(&mut device, Request::Set(second.clone())).unwrap_err();
            assert!(
                format!("{failure:?}").contains("must be off"),
                "{failure:?}"
            );
            let off = pb::SwitchOff::default();
            carry_out(&mut device, Request::SwitchOff(off)).unwrap();
            carry_out(&mut device, Request::Set(second)).unwrap();
        }
    }

    /// Instrument that goes on holding a current whatever is set.
    struct Stuck;

    impl PowerSupply for Stuck {
        const RESOLUTION: (f64, f64) = (0.0, 0.0);
        const HOLDS_CURRENT: bool = true;

        fn connect(_config: &Config) -> Outcome<(Self, pb::Connected)> {
            Ok((Self, pb::Connected::default()))
        }
        fn read(&mut self) -> Outcome<pb::PowerSupplyState> {
            Ok(pb::PowerSupplyState {
                set_volt: 1.0,
                set_ampere: 1.0,
                held: Some(pb::HeldCurrent::default()),
                ..Default::default()
            })
        }
        fn set(&mut self, _volt: Option<f64>, _ampere: Option<f64>) -> Outcome<()> {
            Ok(())
        }
        fn set_protection(
            &mut self,
            _volt: Option<f64>,
            _ampere: Option<f64>,
            _watt: Option<f64>,
        ) -> Outcome<()> {
            Ok(())
        }
        fn switch(&mut self, _on: bool) -> Outcome<()> {
            Ok(())
        }
        fn release(&mut self) -> Outcome<()> {
            Ok(())
        }
    }

    /// @relation(INS-016, INS-023, scope=function)
    #[test]
    fn set_voltage_fails_if_the_output_still_holds_a_current() {
        let mut device = Single {
            device: Stuck,
            unswitchable: false,
        };
        let voltage = pb::Set {
            volt: Some(1.0),
            ampere: Some(1.0),
            ..Default::default()
        };
        let failure = carry_out(&mut device, Request::Set(voltage)).unwrap_err();
        assert!(
            format!("{failure:?}").contains("still holds a current"),
            "{failure:?}"
        );
    }

    /// Some instruments cannot set exactly 0 V.
    ///
    /// @relation(SAF-027, scope=function)
    #[test]
    fn lowest_voltage_may_differ_a_little_from_zero() {
        let directory = tempfile::tempdir().unwrap();
        let config =
            serde_json::json!({"name": "smu", "state_dir": directory.path(), "simulation": {}});
        let config: Config = serde_json::from_value(config).unwrap();
        let (device, _) = crate::mock::Simulated::connect(&config).unwrap();
        let held = |lowest_volt| pb::HeldCurrent {
            ampere: 1.0,
            highest_volt: 5.0,
            lowest_volt,
        };
        let check = |actual, wanted| {
            let state = pb::PowerSupplyState {
                held: Some(held(actual)),
                ..Default::default()
            };
            compare_held(&device, &[state], "", &held(wanted)).is_ok()
        };
        assert!(check(-0.05, 0.0));
        assert!(!check(-0.2, 0.0));
        assert!(!check(f64::NAN, 0.0));
        assert!(!check(-1.05, -1.0));
    }

    /// @relation(ARCH-011, scope=function)
    #[test]
    fn clock_does_not_go_back_after_a_late_message() {
        let clock = Clock {
            started: Instant::now(),
            best: Mutex::default(),
        };
        const SENT: u64 = 1_800_000_000_000_000_000;
        clock.set(SENT);
        let before = clock.now();
        // It was sent 50 ms ago.
        clock.set(SENT - 50_000_000);
        assert!(clock.now() >= before);
        clock.set(SENT + 50_000_000);
        assert!(clock.now() >= SENT + 50_000_000);
    }
}
