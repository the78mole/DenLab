//! The service: starts the drivers, watches them, checks limits and switches
//! off. [`crate::api`] makes it available to the command line.
//!
//! @relation(INS-002, INS-003, ARCH-009, SAF-010, scope=file)

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use prost::Message;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use zeromq::ZmqMessage;

use crate::capture::{Capture, Waveforms};
use crate::driver;
use crate::held::{self, Held, Hold};
use crate::messages::{Messages, Sent};
use crate::player::Player;
use crate::protocol::{self as pb, to_driver::Body as Request, to_service::Body as Answer};
use crate::ratings::{above, same, InstrumentRatings, Ratings, WhenOff};
use crate::recording::{Action, Clock, Recorder, Running, Values};
use crate::setup::{self, BuiltIn, Class, Driver, Limits, SetupFile};
use crate::signal::{self, Generate, Signal};
use crate::test_file::Settings;
use crate::units::{Ampere, Ohm, Volt, Watt};

/// Time between two measurements, 10 per second (OPS-007).
///
/// @relation(OPS-007, scope=line)
const MEASURING: Duration = Duration::from_millis(100);
/// An output that can discharge a source is switched off if the instrument cannot be
/// read for this time.
const UNREAD_TIMEOUT: Duration = Duration::from_secs(1);
const HEARTBEAT: Duration = Duration::from_millis(250);
/// @relation(SAF-009, scope=line)
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(1);
/// A driver that has not confirmed by then is ended, so that its switch-off
/// function is done within 500 ms.
///
/// @relation(SAF-012, scope=line)
const OFF_TIMEOUT: Duration = Duration::from_millis(200);
/// A driver without an answer for this time counts as failed.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(1);
/// Starting a driver and connecting to the instrument.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Capturing and sending the samples, in addition to the wait for the trigger.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(6);

/// How much later than wanted a capture of a test may begin.
const CAPTURE_DELAY: Duration = Duration::from_millis(200);
/// Time until a lost instrument is tried again.
const RECONNECT: Duration = Duration::from_secs(2);
const SWITCH_OFF_FUNCTION_TIMEOUT: Duration = Duration::from_secs(5);
/// A driver that stops reading fills its queue. Sending must not wait for it.
const SEND_TIMEOUT: Duration = Duration::from_millis(50);
/// Checking values needs no instrument, only the start of the driver.
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// A test reads its measurements about as often as they are taken.
const MEASUREMENTS_WAITING: usize = 1000;

/// Kind of an error. It determines the exit code of the command (OPS-002).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    UnknownInstrument,
    /// DenLab has rejected the request, for example because of a limit.
    Rejected,
    /// The instrument has not carried out the request, or it is unknown.
    NotCarriedOut,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}

type Result<T> = std::result::Result<T, Error>;

pub(crate) fn rejected(message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Rejected,
        message: message.into(),
    }
}

pub(crate) fn not_carried_out(message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::NotCarriedOut,
        message: message.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    Connecting,
    Connected,
    /// The state of the instrument is unknown.
    Lost,
    /// The driver does not fit to this service.
    Rejected,
}

/// Everything that is known about an output and its instrument, as all clients
/// see it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstrumentView {
    /// Address of the output: the name of the instrument, or for one with
    /// several outputs a name such as `supply.ch1`. With several functions, it
    /// is a name such as `combo.scope` or `combo.supply.ch1`.
    ///
    /// @relation(INS-017, MOD-015, scope=line)
    pub name: String,
    /// The instrument that the output belongs to.
    #[serde(default)]
    pub instrument: String,
    /// The function that the output belongs to. Empty if the setup names none.
    ///
    /// @relation(INS-028, scope=line)
    #[serde(default)]
    pub function: String,
    pub class: Class,
    /// Whether DenLab simulates it. Tests with other ones need `real=true`.
    #[serde(default)]
    pub simulated: bool,
    pub connection: Connection,
    /// Why the instrument is not connected.
    pub error: Option<String>,
    pub info: Option<Info>,
    pub limits: LimitsView,
    /// Of the model while the instrument is not connected. `null` if unknown.
    ///
    /// @relation(INS-019, scope=line)
    #[serde(default)]
    pub ratings: Option<Ratings>,
    /// Highest power of all outputs of the instrument together. `null` if it is
    /// unknown.
    #[serde(default)]
    pub total_watt: Option<f64>,
    /// `null` if the state is unknown, and for an oscilloscope.
    pub state: Option<State>,
    pub warnings: Vec<String>,
    /// What the user must know, but which is always so. For the command line and
    /// the web UI, so that both say the same.
    ///
    /// @relation(SAF-015, SAF-026, scope=line)
    #[serde(default)]
    pub notes: Vec<String>,
}

/// One output, or a list if the instrument has several ones.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Views {
    One(Box<InstrumentView>),
    Several(Vec<InstrumentView>),
}

impl From<Vec<InstrumentView>> for Views {
    fn from(mut views: Vec<InstrumentView>) -> Self {
        match views.len() {
            1 => Self::One(Box::new(views.remove(0))),
            _ => Self::Several(views),
        }
    }
}

impl Views {
    pub fn as_slice(&self) -> &[InstrumentView] {
        match self {
            Self::One(view) => std::slice::from_ref(view),
            Self::Several(views) => views,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Info {
    pub manufacturer: String,
    pub model: String,
    pub serial_number: String,
    /// The output stays on if the connection to the instrument is lost.
    ///
    /// @relation(SAF-015, scope=line)
    pub output_stays_on: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct LimitsView {
    pub volt: f64,
    /// For negative voltages, without the sign. `null`: none is allowed.
    ///
    /// @relation(SAF-025, scope=line)
    #[serde(default)]
    pub negative_volt: Option<f64>,
    pub ampere: Option<f64>,
    /// For the current into `+`.
    #[serde(default)]
    pub ampere_in: Option<f64>,
    /// Lowest voltage of a source while the output absorbs power, without the sign.
    ///
    /// @relation(SAF-028, scope=line)
    #[serde(default)]
    pub lowest_volt: Option<f64>,
    pub watt: Option<f64>,
    /// Load of a function generator that all its voltages apply to. `null`: they
    /// are those without a load.
    ///
    /// @relation(INS-031, scope=line)
    #[serde(default)]
    pub load_ohm: Option<f64>,
}

/// Measurement and status of a power supply or a function generator. A value that
/// the instrument does not state or measure is `null`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Time of the measurement on the clock of the service.
    ///
    /// @relation(ARCH-011, scope=line)
    pub time: String,
    pub output_on: bool,
    pub set_volt: Option<f64>,
    pub set_ampere: Option<f64>,
    pub volt: Option<f64>,
    pub ampere: Option<f64>,
    pub watt: Option<f64>,
    /// `CV` or `CC` while the output is on.
    pub regulation: Option<String>,
    /// Protection that has switched off the output, such as `OVP`.
    pub tripped: Option<String>,
    /// DenLab has locked the controls on the instrument.
    ///
    /// @relation(INS-012, scope=line)
    pub controls_locked: bool,
    /// Only for a function generator, which has no other values.
    ///
    /// @relation(INS-031, scope=line)
    #[serde(default)]
    pub signal: Option<Signal>,
    /// Only for a source measure unit that is set to hold a current. `set_volt` and
    /// `set_ampere` are then `null`.
    ///
    /// @relation(INS-023, scope=line)
    #[serde(default)]
    pub held: Option<Held>,
    /// Whether the value that the output does not hold has reached its limit
    /// (compliance). `null` if it is unknown or the output is off.
    ///
    /// @relation(INS-023, scope=line)
    #[serde(default)]
    pub at_limit: Option<bool>,
    #[serde(skip)]
    pub(crate) time_ns: u64,
}

fn time_text(time_ns: u64) -> String {
    let time = UNIX_EPOCH + Duration::from_nanos(time_ns);
    humantime::format_rfc3339_millis(time).to_string()
}

impl State {
    /// What the driver has reported, and what the ratings say about the rest.
    ///
    /// @relation(INS-018, scope=function)
    fn of(state: &pb::PowerSupplyState, time_ns: u64, ratings: Option<&Ratings>) -> Self {
        let mut state = Self::new(state, time_ns);
        let Some(ratings) = ratings else { return state };
        // It may always be on.
        state.output_on |= ratings.unswitchable;
        // A driver might send 0 for what it does not know.
        if ratings.fixed_volt && state.held.is_none() {
            let reported = state.set_volt.filter(|volt| *volt > 0.0);
            state.set_volt = match ratings.volts[..] {
                [volt] => reported.or(Some(volt)),
                _ => reported,
            };
        }
        if ratings.fixed_ampere && state.held.is_none() {
            let reported = state.set_ampere.filter(|ampere| *ampere > 0.0);
            let known = reported.into_iter().chain(ratings.max_ampere);
            state.set_ampere = known.reduce(f64::max);
        }
        state.volt = state.volt.filter(|_| !ratings.unmeasured_volt);
        state.ampere = state.ampere.filter(|_| !ratings.unmeasured_ampere);
        state.watt = state.volt.and(state.ampere).and(state.watt);
        state
    }

    fn new(state: &pb::PowerSupplyState, time_ns: u64) -> Self {
        let regulation = match state.regulation() {
            pb::Regulation::Unspecified => None,
            pb::Regulation::ConstantVoltage => Some("CV"),
            pb::Regulation::ConstantCurrent => Some("CC"),
        };
        let tripped = match state.tripped() {
            pb::Protection::Unspecified => None,
            pb::Protection::OverVoltage => Some("OVP"),
            pb::Protection::OverCurrent => Some("OCP"),
            pb::Protection::OverPower => Some("OPP"),
            pb::Protection::OverTemperature => Some("OTP"),
            pb::Protection::UnderVoltage => Some("UVP"),
            pb::Protection::Other => Some("other"),
        };
        // One without a number is as good as unknown.
        let is_number = |signal: &Signal| signal.hertz.is_finite() && signal.volts_are_numbers();
        let signal = state.signal.as_ref().map(Signal::from);
        let has_values = signal.is_none();
        let signal = signal.filter(is_number);
        // A driver might leave 0 in the fields that such an output does not have.
        let known = |value: f64| Some(value).filter(|value| !value.is_nan() && has_values);
        // Without a number, nothing is known about its set values.
        let held = state.held.as_ref().map(Held::from);
        let set = |value: f64| known(value).filter(|_| held.is_none());
        let at_limit = match state.regulation() {
            pb::Regulation::Unspecified => None,
            pb::Regulation::ConstantVoltage => Some(held.is_some()),
            pb::Regulation::ConstantCurrent => Some(held.is_none()),
        };
        Self {
            time: time_text(time_ns),
            output_on: state.output_on,
            set_volt: set(state.set_volt),
            set_ampere: set(state.set_ampere),
            volt: known(state.volt),
            ampere: known(state.ampere),
            // Otherwise, 0 V * -1 A would be shown as -0 W.
            watt: known(state.volt * state.ampere + 0.0),
            regulation: regulation.filter(|_| has_values).map(Into::into),
            tripped: tripped.map(Into::into),
            controls_locked: state.controls_locked,
            signal,
            held: held.filter(|held| held.is_finite() && has_values),
            at_limit: at_limit.filter(|_| has_values && state.output_on),
            time_ns,
        }
    }
}

#[cfg(test)]
impl State {
    /// An output that is on.
    pub(crate) fn on(set_volt: f64, set_ampere: f64, volt: f64, ampere: f64) -> Self {
        let state = pb::PowerSupplyState {
            output_on: true,
            set_volt,
            set_ampere,
            volt,
            ampere,
            ..Default::default()
        };
        Self::new(&state, 0)
    }
}

/// Around 0 V, a measured voltage may be a little negative.
pub(crate) const AROUND_ZERO: f64 = 0.1;

impl Limits {
    /// Checks set values. The current limit applies to both directions, and the
    /// power is the highest that the values allow.
    ///
    /// @relation(SAF-001, SAF-025, scope=function)
    pub fn check(&self, volt: Option<f64>, ampere: Option<f64>) -> std::result::Result<(), String> {
        if let Some(volt) = volt.filter(|v| above(*v, self.voltage.0)) {
            let (volt, limit) = (Volt(volt), self.voltage);
            return Err(format!("{volt} is above the limit of {limit}"));
        }
        if let Some(volt) = volt.filter(|v| *v < 0.0) {
            let Some(limit) = self.negative_voltage else {
                return Err(format!(
                    "{} is negative, but the setup states no limit \"negative_voltage\"",
                    Volt(volt)
                ));
            };
            if above(-volt, limit.0) {
                let (volt, limit) = (Volt(volt), Volt(-limit.0));
                return Err(format!("{volt} is below the limit of {limit}"));
            }
        }
        // It would pass every check for values above a limit.
        // @relation(INS-020, scope=line)
        if let Some(ampere) = ampere.filter(|a| *a < 0.0) {
            return Err(format!("the set current {} is negative", Ampere(ampere)));
        }
        for (limit, direction) in [(self.current, ""), (self.current_in, " into +")] {
            if let (Some(ampere), Some(limit)) = (ampere, limit) {
                if above(ampere, limit.0) {
                    return Err(format!(
                        "{} is above the limit of {limit}{direction}",
                        Ampere(ampere)
                    ));
                }
            }
        }
        if let (Some(volt), Some(ampere), Some(limit)) = (volt, ampere, self.power) {
            let volt = volt.abs();
            if above(volt * ampere, limit.0) {
                return Err(format!(
                    "{} and {} allow {}, which is above the limit of {limit}",
                    Volt(volt),
                    Ampere(ampere),
                    Watt(volt * ampere)
                ));
            }
        }
        Ok(())
    }

    /// Whether an output may be on with the set values in `state`. Where DenLab
    /// cannot set a value and does not know it, the highest possible one counts.
    ///
    /// @relation(SAF-001, SAF-019, scope=function)
    fn check_on(
        &self,
        state: &State,
        ratings: Option<&Ratings>,
    ) -> std::result::Result<(), String> {
        match &state.held {
            // @relation(SAF-027, scope=line)
            Some(held) => self.check_held(held)?,
            None => {
                self.check_voltage(state, ratings)?;
                self.check_current(state, ratings)?;
            }
        }
        let (volt, ampere) = highest(state, ratings);
        self.check_power(volt, ampere, ratings)
    }

    fn check_voltage(
        &self,
        state: &State,
        ratings: Option<&Ratings>,
    ) -> std::result::Result<(), String> {
        let (volt, _) = highest(state, ratings);
        let volt = volt.ok_or("the voltage is unknown, so it counts as above the limit")?;
        self.check(Some(volt), None)
            .map_err(|reason| match state.set_volt {
                Some(_) => reason,
                None => format!("the instrument does not state the selected voltage: {reason}"),
            })
    }

    fn check_current(
        &self,
        state: &State,
        ratings: Option<&Ratings>,
    ) -> std::result::Result<(), String> {
        let fixed = ratings.filter(|ratings| ratings.fixed_ampere);
        match (state.set_ampere, self.current.or(self.current_in)) {
            (_, Some(_)) if fixed.is_some_and(|ratings| ratings.has_ocp) => Ok(()),
            (None, None) if fixed.is_some() => Ok(()),
            (None, _) => Err("the current is unknown, so it counts as above the limit".into()),
            (ampere, _) => self.check(None, ampere),
        }
    }

    /// Checks the highest power that an output can have with these set values.
    /// `None` is a value that nobody knows.
    ///
    /// @relation(SAF-001, SAF-019, scope=function)
    fn check_power(
        &self,
        volt: Option<f64>,
        ampere: Option<f64>,
        ratings: Option<&Ratings>,
    ) -> std::result::Result<(), String> {
        let Some(limit) = self.power else {
            return Ok(());
        };
        let power = Self {
            voltage: Volt(f64::MAX),
            negative_voltage: Some(Volt(f64::MAX)),
            current: None,
            current_in: None,
            ..self.clone()
        };
        let unknown = || "the power is unknown, so it counts as above the limit".to_string();
        self.check_absorbed(ampere, limit, ratings)?;
        let Some(ratings) = ratings.filter(|ratings| ratings.fixed_ampere) else {
            let (volt, ampere) = volt.zip(ampere).ok_or_else(unknown)?;
            return power.check(Some(volt), Some(ampere));
        };
        if ratings.has_opp {
            return Ok(());
        }
        let watt = self.highest_power(volt, ampere, Some(ratings));
        let watt = watt.ok_or_else(unknown)?;
        match above(watt, limit.0) {
            true => Err(format!(
                "the output can deliver {}, which is above the limit of {limit}",
                Watt(watt)
            )),
            false => Ok(()),
        }
    }

    /// While an output absorbs power, a source determines its voltage, which can be
    /// higher than the set one. Without OPP, only OVP limits it then.
    ///
    /// @relation(SAF-025, scope=function)
    fn check_absorbed(
        &self,
        ampere: Option<f64>,
        limit: Watt,
        ratings: Option<&Ratings>,
    ) -> std::result::Result<(), String> {
        if !self.absorbs || ratings.is_some_and(|ratings| ratings.has_opp) {
            return Ok(());
        }
        let threshold = self
            .current_in
            .filter(|_| ratings.is_some_and(|r| r.has_ocp));
        let Some(ampere) = ampere.or(threshold.map(|limit| limit.0)) else {
            return Err("the power is unknown, so it counts as above the limit".into());
        };
        let volt = self.negative_voltage.map_or(0.0, |limit| limit.0);
        let volt = volt.max(self.voltage.0);
        match above(volt * ampere, limit.0) {
            true => Err(format!(
                "the output can absorb {} with {} and the voltage limit of {}, which is above \
                 the limit of {limit}. The driver does not state that the instrument has OPP",
                Watt(volt * ampere),
                Ampere(ampere),
                Volt(volt)
            )),
            false => Ok(()),
        }
    }

    /// The highest power that an output can have with these set values, as far
    /// as it is known. `ratings` must only have the thresholds that DenLab sets.
    ///
    /// @relation(INS-019, scope=function)
    fn highest_power(
        &self,
        volt: Option<f64>,
        ampere: Option<f64>,
        ratings: Option<&Ratings>,
    ) -> Option<f64> {
        let is = |what: fn(&Ratings) -> bool| ratings.is_some_and(what);
        let threshold = self.current.filter(|_| is(|r| r.fixed_ampere && r.has_ocp));
        let ampere = ampere.into_iter().chain(threshold.map(|l| l.0));
        let allowed = volt
            .zip(ampere.reduce(f64::min))
            .map(|(v, a)| (v * a).abs());
        // Otherwise, the output may deliver more than it is made for.
        let rated = ratings.and_then(|r| r.max_watt.filter(|_| r.limits_power));
        let threshold = self.power.filter(|_| is(|r| r.fixed_ampere && r.has_opp));
        let watts = [allowed, rated, threshold.map(|l| l.0)];
        watts.into_iter().flatten().reduce(f64::min)
    }

    /// Warnings for values that DenLab cannot lower.
    ///
    /// @relation(SAF-019, scope=function)
    fn fixed_warnings(&self, state: &State, ratings: Option<&Ratings>) -> Vec<String> {
        let is = |what: fn(&Ratings) -> bool| ratings.is_some_and(what);
        let (fixed_volt, fixed_ampere) = (is(|r| r.fixed_volt), is(|r| r.fixed_ampere));
        let is_on = match is(|r| r.unswitchable) {
            true => "DenLab cannot switch the output, which may be on",
            false => "The output is on",
        };
        let (volt, ampere) = highest(state, ratings);
        let mut warnings = Vec::new();
        for (is_fixed, check) in [
            (fixed_volt, self.check_voltage(state, ratings)),
            (fixed_ampere, self.check_current(state, ratings)),
            (
                fixed_volt || fixed_ampere,
                self.check_power(volt, ampere, ratings),
            ),
        ] {
            let reason = check.err().filter(|_| is_fixed);
            warnings.extend(reason.map(|reason| format!("{is_on}, but {reason}")));
        }
        warnings
    }

    /// Warnings for an output that is already on. Measurements are inaccurate,
    /// so they count from 1 % above the limit. `ratings` must only have the
    /// thresholds that DenLab has set.
    ///
    /// @relation(SAF-014, SAF-019, scope=function)
    fn warnings(&self, state: &State, ratings: Option<&Ratings>) -> Vec<String> {
        if !state.output_on {
            return Vec::new();
        }
        let mut warnings = Vec::new();
        let is = |what: fn(&Ratings) -> bool| ratings.is_some_and(what);
        let (fixed_volt, fixed_ampere) = (is(|r| r.fixed_volt), is(|r| r.fixed_ampere));
        let is_held = state.held.is_some();
        match &state.held {
            Some(_) => {
                let reason = self.check_on(state, ratings).err();
                warnings.extend(reason.map(|reason| format!("The output is on, but {reason}")));
            }
            None => warnings.extend(self.fixed_warnings(state, ratings)),
        }
        let (no_volt, no_ampere) = (is(|r| r.unmeasured_volt), is(|r| r.unmeasured_ampere));
        let of_sign = |value: Option<f64>, positive: Option<f64>, negative| match value {
            Some(value) if value < 0.0 => negative,
            _ => positive,
        };
        let (current, current_in) = (self.current.map(|l| l.0), self.current_in.map(|l| l.0));
        let volts = |value, inaccuracy: f64| {
            let negative = self.negative_voltage.map_or(inaccuracy, |limit| limit.0);
            of_sign(value, Some(self.voltage.0), Some(negative))
        };
        let amperes = |value| of_sign(value, current, current_in);
        for (what, value, scale, limit, left_out) in [
            (
                "set voltage",
                state.set_volt,
                1.0,
                volts(state.set_volt, 0.0),
                fixed_volt || is_held,
            ),
            (
                "set current",
                state.set_ampere,
                1.0,
                amperes(state.set_ampere),
                fixed_ampere || is_held,
            ),
            (
                "voltage",
                state.volt,
                1.01,
                volts(state.volt, AROUND_ZERO),
                no_volt,
            ),
            (
                "current",
                state.ampere,
                1.01,
                amperes(state.ampere),
                no_ampere,
            ),
            (
                "power",
                state.watt,
                1.01,
                self.power.map(|l| l.0),
                no_volt || no_ampere,
            ),
        ] {
            // A value that is missing although it should be there may be anything.
            let value = value.unwrap_or(f64::NAN).abs() / scale;
            if !left_out && limit.is_some_and(|limit| above(value, limit)) {
                warnings.push(format!(
                    "The output is on and its {what} is above the limit"
                ));
            }
        }
        warnings
    }
}

/// The ratings before DenLab has switched on. Nobody knows then what the
/// thresholds are set to.
fn without_thresholds(ratings: Option<&Ratings>) -> Option<Ratings> {
    ratings.cloned().map(|ratings| Ratings {
        has_ocp: false,
        has_opp: false,
        has_uvp: false,
        ..ratings
    })
}

/// The highest set values that an output can have now, as far as they are known.
fn highest(state: &State, ratings: Option<&Ratings>) -> (Option<f64>, Option<f64>) {
    if let Some(held) = &state.held {
        return (Some(held.extreme()), Some(held.ampere.abs()));
    }
    let fixed = ratings.filter(|ratings| ratings.fixed_volt);
    let volt = state
        .set_volt
        .or(fixed.and_then(|ratings| ratings.max_volt));
    (volt, state.set_ampere)
}

/// A set value that is to be sent to the instrument. A fixed one is not, but it
/// may be stated if it is the right one.
///
/// @relation(INS-018, scope=function)
fn settable<T: std::fmt::Display>(
    what: &str,
    value: Option<f64>,
    is_fixed: bool,
    now: Option<f64>,
    unit: impl Fn(f64) -> T,
) -> Result<Option<f64>> {
    match (value, now) {
        (Some(value), _) if !is_fixed => Ok(Some(value)),
        (None, _) => Ok(None),
        (Some(value), Some(now)) if same(value, now) => Ok(None),
        (_, now) => Err(rejected(format!(
            "DenLab cannot set the {what} of this output. It is {}",
            now.map_or("unknown".into(), |now| unit(now).to_string())
        ))),
    }
}

/// Result of switching off everything.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OffResults {
    pub outputs: Vec<OffResult>,
    /// Addresses of the outputs that DenLab cannot switch. They may still be on.
    ///
    /// @relation(SAF-018, scope=line)
    #[serde(default)]
    pub not_switchable: Vec<String>,
    /// Outputs that are perhaps not disconnected although they are off.
    ///
    /// @relation(SAF-026, scope=line)
    #[serde(default)]
    pub not_disconnected: Vec<NotDisconnected>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotDisconnected {
    pub name: String,
    /// Such as "holds 0 V while it is off".
    pub detail: String,
}

const CHANGE_WHILE_OFF: &str =
    "the output must be off to change between a set voltage and a set current";

/// What the user must know about an output of a power supply while it is off.
///
/// @relation(SAF-026, scope=function)
fn note_when_off(ratings: Option<&Ratings>) -> Option<&'static str> {
    if ratings.is_some_and(|ratings| ratings.unswitchable) {
        return None;
    }
    ratings.map_or(WhenOff::Unknown, |r| r.when_off).note()
}

impl InstrumentView {
    /// Whether the output stays on if the connection is lost. Yes if it is unknown.
    ///
    /// @relation(SAF-015, scope=function)
    fn stays_on(&self) -> bool {
        let info = self.info.as_ref();
        info.is_none_or(|info| info.output_stays_on)
    }

    fn all_notes(&self) -> Vec<String> {
        let ratings = self.ratings.as_ref();
        let mut notes = Vec::new();
        if self.info.as_ref().is_some_and(|info| info.output_stays_on) {
            notes.push("The output stays on if the connection is lost.".into());
        }
        if self.class.is_a(Class::PowerSupply) {
            let note = note_when_off(ratings);
            notes.extend(note.map(|note| format!("The output {note}.")));
        }
        // @relation(SAF-027, scope=line)
        if let Some(held) = self.state.as_ref().and_then(|state| state.held) {
            let volt = match held.ampere < 0.0 {
                // Otherwise, -0 V would be shown.
                true => held.lowest_volt + 0.0,
                false => held.highest_volt,
            };
            notes.push(format!(
                "The output holds a current. Its voltage reaches {} if nothing is connected.",
                Volt(volt)
            ));
        }
        if let Some(ratings) = ratings.filter(|ratings| ratings.no_external_voltage) {
            let measured = match ratings.always_sees_external_voltage() {
                true => "",
                false => " DenLab may not notice it, so check this yourself.",
            };
            notes.push(format!(
                "Do not switch on while a voltage from outside is applied to the output.{measured}"
            ));
        }
        notes
    }
}

/// Result of switching off one instrument.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OffResult {
    pub name: String,
    pub off: bool,
    /// Who switched off, or why the output may still be on.
    pub detail: String,
}

/// Why DenLab itself has switched off an output.
struct Stopped {
    message: String,
    /// The instrument has confirmed it. If the output is on later, somebody else has
    /// switched it on.
    was_off: bool,
}

/// An output of an instrument, as far as the setup uses it. A function without
/// one, such as an oscilloscope, counts as one too.
struct Output {
    /// Its address, such as `supply` or `supply.ch1`.
    name: String,
    /// Name of the output in the messages of the driver. Empty if it has none.
    output: String,
    /// Empty if the setup names none.
    function: String,
    class: Class,
    limits: Limits,
    /// Load of a function generator that its voltages apply to.
    load: Option<Ohm>,
    view: Mutex<InstrumentView>,
    /// Warnings of the last measurement that come from the rest of the instrument.
    others: Mutex<Vec<String>>,
    /// Why DenLab itself has switched off the output, until it is switched on again.
    ///
    /// @relation(SAF-028, scope=line)
    stopped: Mutex<Option<Stopped>>,
    /// Counts how often the output was switched off, so that a command that
    /// has started before does not switch it on again.
    switched_off: AtomicU64,
    /// DenLab has set the thresholds since it was connected.
    has_thresholds: AtomicBool,
    /// For a test that evaluates the measurements.
    measured: broadcast::Sender<State>,
}

impl Output {
    fn view(&self) -> InstrumentView {
        let mut view = self.view.lock().unwrap().clone();
        view.notes = view.all_notes();
        view
    }

    /// Whether the output stays on if the connection is lost. Yes if it is unknown.
    ///
    /// @relation(SAF-015, scope=function)
    fn stays_on(&self) -> bool {
        self.view().stays_on()
    }

    /// The ratings, but only with the thresholds that DenLab has set.
    fn with_set_thresholds(&self, ratings: Option<&Ratings>) -> Option<Ratings> {
        match self.has_thresholds.load(Ordering::SeqCst) {
            true => ratings.cloned(),
            false => without_thresholds(ratings),
        }
    }

    /// Why DenLab has switched off the output, if it is still off.
    ///
    /// @relation(SAF-028, scope=function)
    fn why_stopped(&self, output_on: bool) -> Option<String> {
        let mut stopped = self.stopped.lock().unwrap();
        if output_on {
            stopped.take_if(|stopped| stopped.was_off);
            return None;
        }
        let stopped = stopped.as_mut()?;
        stopped.was_off = true;
        Some(stopped.message.clone())
    }

    /// Whether DenLab has switched off the output, but has not seen since then that
    /// it is off.
    fn waits_for_off(&self) -> bool {
        let stopped = self.stopped.lock().unwrap();
        stopped.as_ref().is_some_and(|stopped| !stopped.was_off)
    }

    /// Keeps a measurement and its warnings, and says whether it is a new one.
    fn keep(&self, view: &mut InstrumentView, state: &State, others: &[String]) -> bool {
        if view.connection != Connection::Connected {
            return false;
        }
        // Answers may overtake each other between here and the receiver.
        let newer = |kept: &State| kept.time_ns > state.time_ns;
        let is_new = !view.state.as_ref().is_some_and(newer);
        if is_new {
            view.state = Some(state.clone());
            *self.others.lock().unwrap() = others.to_vec();
        }
        // Also if it is an old one: the newer one may have come before it was
        // known that the thresholds are set.
        let ratings = self.with_set_thresholds(view.ratings.as_ref());
        let kept = view.state.as_ref().unwrap_or(state);
        let mut warnings = self.warnings(kept, ratings.as_ref());
        warnings.extend(self.contradiction(view.ratings.as_ref()));
        warnings.extend_from_slice(&self.others.lock().unwrap());
        // @relation(SAF-028, scope=line)
        let check = self
            .limits
            .check_discharge(kept, ratings.as_ref(), view.stays_on());
        let reason = check.err().filter(|_| kept.output_on);
        warnings.extend(reason.map(|reason| format!("The output is on, but {reason}")));
        warnings.extend(self.why_stopped(kept.output_on));
        match self.limits.check_absorbing(kept) {
            Err(reason) if view.ratings.as_ref().is_some_and(|r| r.unswitchable) => {
                warnings.push(format!("DenLab cannot switch the output, but {reason}"));
            }
            _ => {}
        }
        view.warnings = warnings;
        is_new
    }

    fn contradiction(&self, ratings: Option<&Ratings>) -> Option<String> {
        // Otherwise, there is a clearer warning.
        let ratings = ratings.filter(|ratings| !(ratings.unswitchable && ratings.fixed_volt))?;
        ratings.contradiction(&self.limits)
    }

    /// The request to switch on this output, if the set values on the instrument
    /// are within the limits and the ratings.
    ///
    /// @relation(SAF-001, SAF-003, INS-016, INS-019, scope=function)
    fn checked_on(&self, state: &State) -> std::result::Result<pb::SwitchOn, String> {
        let ratings = self.view().ratings;
        let limits = &self.limits;
        if self.class == Class::FunctionGenerator {
            return self.checked_signal_on(state, ratings.as_ref());
        }
        let is_bipolar = self.class.is_a(Class::SourceMeasureUnit);
        limits.check_on(state, ratings.as_ref())?;
        let fixed = |what: fn(&Ratings) -> bool| ratings.as_ref().is_some_and(what);
        let (fixed_volt, fixed_ampere) = (fixed(|r| r.fixed_volt), fixed(|r| r.fixed_ampere));
        // @relation(SAF-026, scope=line)
        let is_checked = fixed(|r| r.no_external_voltage && r.sees_external_voltage());
        if is_checked && !state.output_on {
            let volt = state.volt.unwrap_or(f64::NAN);
            if above(volt.abs(), AROUND_ZERO) {
                return Err(format!(
                    "the output must not be switched on while a voltage from outside is \
                     applied to it, and it measures {}",
                    state.volt.map_or("nothing".into(), |v| Volt(v).to_string())
                ));
            }
        }
        // @relation(SAF-028, scope=line)
        limits.check_disconnects(ratings.as_ref())?;
        limits.check_discharge(state, ratings.as_ref(), self.stays_on())?;
        if let Some(ratings) = &ratings {
            let settable = state.set_ampere.filter(|_| !fixed_ampere);
            ratings.check(state.set_volt, None)?;
            ratings.check(None, settable)?;
            if let (Some(volt), Some(ampere)) = (state.set_volt, state.set_ampere) {
                ratings.check_power(volt, ampere)?;
            }
        }
        // @relation(SAF-027, scope=line)
        if let Some(held) = &state.held {
            held::check_possible(ratings.as_ref())?;
            ratings.iter().try_for_each(|r| r.check_held(held))?;
        }
        // The driver cannot compare what only the ratings say.
        let volts = ratings.as_ref().map_or(0, |ratings| ratings.volts.len());
        let checked = |value: Option<f64>, is_reported: bool| match value {
            Some(value) if is_reported => value,
            _ => f64::NAN,
        };
        Ok(pb::SwitchOn {
            set_volt: checked(state.set_volt, !fixed_volt || volts != 1),
            set_ampere: checked(state.set_ampere, !fixed_ampere),
            ovp_volt: Some(limits.voltage.0),
            ocp_ampere: limits.current.map(|limit| limit.0),
            opp_watt: limits.power.map(|limit| limit.0),
            // Without a limit, no negative voltage may appear.
            ovp_negative_volt: is_bipolar
                .then(|| limits.negative_voltage.map_or(0.0, |limit| limit.0)),
            ocp_in_ampere: limits.current_in.filter(|_| is_bipolar).map(|l| l.0),
            uvp_volt: limits
                .lowest_voltage
                .filter(|_| fixed(|r| r.has_uvp))
                .map(|lowest| lowest.0),
            output: self.output.clone(),
            together: Vec::new(),
            signal: None,
            held: state.held.map(Into::into),
        })
    }

    /// The same for a function generator.
    ///
    /// @relation(SAF-001, INS-016, INS-029, INS-031, scope=function)
    fn checked_signal_on(
        &self,
        state: &State,
        ratings: Option<&Ratings>,
    ) -> std::result::Result<pb::SwitchOn, String> {
        let signal = state.signal.ok_or(signal::UNKNOWN)?;
        signal.check(&self.limits)?;
        let share = self.share(ratings)?;
        let signal = signal.scaled(1.0 / share);
        if let Some(ratings) = ratings.and_then(|ratings| ratings.signals.as_ref()) {
            ratings.check(&signal)?;
        }
        Ok(pb::SwitchOn {
            set_volt: f64::NAN,
            set_ampere: f64::NAN,
            ovp_volt: Some(self.limits.voltage.0 / share),
            output: self.output.clone(),
            signal: Some(signal.into()),
            ..Default::default()
        })
    }

    /// The part of the voltage without a load that is left with the load in the
    /// setup. The instrument only knows the first one.
    ///
    /// @relation(INS-031, scope=function)
    fn share(&self, ratings: Option<&Ratings>) -> std::result::Result<f64, String> {
        let signals = ratings.and_then(|ratings| ratings.signals.clone());
        let share = signals.unwrap_or_default().share(self.load);
        share.ok_or_else(|| {
            format!(
                "the setup states a load for {}, but the driver does not state the impedance of \
                 this output",
                self.name
            )
        })
    }

    /// Warnings for the state of the output, see [`Limits::warnings`].
    ///
    /// @relation(SAF-014, SAF-018, INS-029, scope=function)
    fn warnings(&self, state: &State, ratings: Option<&Ratings>) -> Vec<String> {
        if self.class != Class::FunctionGenerator {
            return self.limits.warnings(state, ratings);
        }
        let is_on = match ratings.is_some_and(|ratings| ratings.unswitchable) {
            true => "DenLab cannot switch the output, which may be on",
            false => "The output is on",
        };
        let checked = match &state.signal {
            _ if !state.output_on => return Vec::new(),
            Some(signal) => signal.check(&self.limits),
            None => Err(signal::UNKNOWN.into()),
        };
        let reason = checked.err();
        Vec::from_iter(reason.map(|reason| format!("{is_on}, but {reason}")))
    }

    /// Warnings that do not need the state of the output.
    ///
    /// @relation(SAF-019, scope=function)
    fn lasting_warnings(&self, ratings: Option<&Ratings>) -> Vec<String> {
        let mut warnings = Vec::from_iter(self.contradiction(ratings));
        if ratings.is_some_and(|ratings| ratings.unswitchable) {
            let unknown = pb::PowerSupplyState {
                set_volt: f64::NAN,
                set_ampere: f64::NAN,
                ..Default::default()
            };
            let ratings = without_thresholds(ratings);
            let state = State::of(&unknown, 0, ratings.as_ref());
            warnings.extend(match self.class {
                Class::FunctionGenerator => self.warnings(&state, ratings.as_ref()),
                _ => self.limits.fixed_warnings(&state, ratings.as_ref()),
            });
        }
        warnings
    }
}

/// An output and the instrument it belongs to.
#[derive(Clone, Copy)]
struct Target<'a> {
    instrument: &'a Arc<Instrument>,
    output: &'a Output,
}

struct Instrument {
    name: String,
    config: setup::Instrument,
    /// The outputs that the setup uses. There is always one.
    outputs: Vec<Output>,
    /// Token of the connected driver.
    token: Mutex<Option<String>>,
    process: tokio::sync::Mutex<Process>,
    /// One command after the other. Switching off does not wait for it.
    commands: tokio::sync::Mutex<()>,
    /// Held while a message is sent that switches, and until switching off is
    /// confirmed.
    switching: tokio::sync::Mutex<()>,
    recorder: Arc<Recorder>,
    /// `None` until the driver has introduced itself.
    greeting: Mutex<Option<Greeting>>,
    /// Held during a capture. Others wait for it only if the driver does nothing
    /// else meanwhile.
    ///
    /// @relation(INS-030, scope=line)
    capturing: tokio::sync::Mutex<()>,
    /// What applies to all outputs together. Of the model while the instrument is
    /// not connected.
    rated: Mutex<InstrumentRatings>,
    /// The same for each output, also for those that the setup does not name.
    ratings: Mutex<OutputRatings>,
    /// The nets of the setup by the terminals of this instrument, such as `ch1.-`.
    nets: BTreeMap<String, String>,
    /// Held while it does, so that there is only one more process.
    checking: tokio::sync::Mutex<()>,
    /// Token of a driver that failed during a capture, and why.
    failed: watch::Sender<Option<(String, String)>>,
}

/// What a driver says about itself. It needs no instrument for this.
#[derive(Clone)]
struct Greeting {
    checks_values: bool,
    /// The driver has named functions, perhaps other than the setup.
    has_functions: bool,
    /// All outputs of the model with their ratings.
    outputs: OutputRatings,
    /// The driver neither notices coupled outputs nor excludes them.
    may_be_coupled: bool,
    /// Ratings of the model for all outputs together.
    rated: InstrumentRatings,
    triggers: Vec<pb::TriggerConnection>,
}

type Functions = BTreeMap<String, Class>;

/// What a simulated oscilloscope sees.
#[derive(Default)]
pub(crate) struct ScopeInputs {
    pub channels: Vec<ScopeInput>,
    /// An event triggers the capture. It is in the middle of the screen.
    pub triggered: bool,
}

pub(crate) struct ScopeInput {
    pub channel: u32,
    pub signal: Signal,
    /// How much later than the event it starts, in seconds.
    pub start: Option<f64>,
}

/// Ratings by the name of the output. It is empty for the only output of an
/// instrument whose outputs have no names.
type OutputRatings = BTreeMap<String, Option<Ratings>>;

/// Reads the outputs in a message. Their names are unique.
fn output_ratings(outputs: Vec<pb::Output>) -> std::result::Result<OutputRatings, String> {
    let mut all = OutputRatings::new();
    for pb::Output { name, ratings } in outputs {
        let ratings = ratings.map(Ratings::try_from).transpose()?;
        if all.contains_key(&name) {
            return Err(format!("the driver states the output \"{name}\" twice"));
        }
        all.insert(name, ratings);
    }
    Ok(all)
}

/// The functions that a driver states in its first message. Its outputs belong
/// to them.
///
/// @relation(ARCH-012, INS-028, scope=function)
fn stated_functions(hello: &pb::Hello) -> std::result::Result<Functions, String> {
    let mut functions = Functions::new();
    match (hello.protocol_version, hello.functions.is_empty()) {
        (pb::VERSION_FUNCTIONS, true) => {
            return Err("the driver does not state any function".into())
        }
        (version, false) if version < pb::VERSION_FUNCTIONS => {
            return Err(format!(
                "an instrument with several functions needs version {} of the driver protocol",
                pb::VERSION_FUNCTIONS
            ))
        }
        _ => {}
    }
    for pb::Function {
        name,
        instrument_class: class,
    } in &hello.functions
    {
        if !setup::is_name(name) {
            return Err(format!(
                "the driver states a function \"{name}\", which is not valid"
            ));
        }
        // Nobody would know how to switch it off.
        let class = Class::named(class).ok_or_else(|| {
            format!("the service does not know the class \"{class}\" of the function \"{name}\"")
        })?;
        if functions.insert(name.clone(), class).is_some() {
            return Err(format!("the driver states the function \"{name}\" twice"));
        }
    }
    for (name, class) in &functions {
        let of_function = |output: &&pb::Output| function_of(&output.name) == name;
        let outputs = Vec::from_iter(hello.outputs.iter().filter(of_function));
        let fits = match class.has_output() {
            // Either one without a name of its own or several with one.
            true => outputs.len() == 1 || outputs.iter().all(|output| output.name != *name),
            false => outputs.is_empty(),
        };
        if !fits || (class.has_output() && outputs.is_empty()) {
            return Err(format!(
                "the outputs that the driver states do not fit to the class {class} of the \
                 function \"{name}\""
            ));
        }
    }
    Ok(functions)
}

/// Checks the triggers that a driver states in its first message.
///
/// @relation(ARCH-012, SYN-001, scope=function)
fn check_triggers(hello: &pb::Hello) -> std::result::Result<(), String> {
    for trigger in &hello.trigger_connections {
        let is_time = |time: Option<f64>| time.is_none_or(|t| t.is_finite() && t >= 0.0);
        let is_output = hello
            .outputs
            .iter()
            .any(|output| output.name == trigger.from);
        if !is_output
            || !has_terminals(hello, &trigger.to)
            || trigger.from == trigger.to
            || !is_time(trigger.delay_second)
            || !is_time(trigger.jitter_second)
        {
            return Err(format!(
                "the driver states a trigger from \"{}\" to \"{}\", which is not valid",
                trigger.from, trigger.to
            ));
        }
    }
    Ok(())
}

/// Name of the function that an output belongs to.
fn function_of(output: &str) -> &str {
    output
        .split_once('.')
        .map_or(output, |(function, _)| function)
}

/// Whether an output or an oscilloscope of the instrument has this name.
fn has_terminals(hello: &pb::Hello, name: &str) -> bool {
    let is_oscilloscope = |function: &pb::Function| {
        function.name == name && function.instrument_class == Class::Oscilloscope.to_string()
    };
    hello.outputs.iter().any(|output| output.name == name)
        || hello.functions.iter().any(is_oscilloscope)
}

/// The outputs that a driver states in its first message.
///
/// @relation(ARCH-012, INS-017, scope=function)
fn stated_outputs(hello: &pb::Hello) -> std::result::Result<OutputRatings, String> {
    let outputs = match hello.protocol_version {
        pb::VERSION_SWITCHING if hello.outputs.is_empty() => output_ratings(vec![pb::Output {
            name: String::new(),
            ratings: hello.ratings.clone(),
        }]),
        pb::VERSION => output_ratings(vec![pb::Output {
            name: String::new(),
            ratings: hello.ratings.clone(),
        }]),
        pb::VERSION_OUTPUTS | pb::VERSION_TOGETHER if hello.outputs.is_empty() => {
            Err("the driver does not state any output".into())
        }
        pb::VERSION_OUTPUTS | pb::VERSION_SWITCHING | pb::VERSION_TOGETHER => {
            let mut names = hello.outputs.iter().map(|output| &output.name);
            // The setup could not name such an output.
            if let Some(name) = names.find(|name| !setup::is_name(name)) {
                return Err(format!(
                    "the driver states an output \"{name}\", which is not valid"
                ));
            }
            output_ratings(hello.outputs.clone())
        }
        pb::VERSION_FUNCTIONS => {
            let functions = stated_functions(hello)?;
            // The first name is that of its function, so a setup could not name
            // an output with more or other ones.
            let is_valid = |name: &str| match name.split_once('.') {
                Some((function, output)) => {
                    functions.contains_key(function) && setup::is_name(output)
                }
                None => functions.contains_key(name),
            };
            let mut names = hello.outputs.iter().map(|output| &output.name);
            if let Some(name) = names.find(|name| !is_valid(name)) {
                return Err(format!(
                    "the driver states an output \"{name}\", which belongs to none of its functions"
                ));
            }
            output_ratings(hello.outputs.clone())
        }
        version => Err(format!(
            "the service has version {} of the driver protocol, the driver has version {version}",
            pb::VERSION_FUNCTIONS
        )),
    }?;
    // Otherwise, an older service would accept the driver too.
    if hello.protocol_version < pb::VERSION_SWITCHING && !unswitchable(&outputs).is_empty() {
        let version = pb::VERSION_SWITCHING;
        return Err(format!(
            "an output that cannot be switched needs version {version} of the driver protocol"
        ));
    }
    check_groups(hello.protocol_version, &outputs)?;
    check_directions(hello, &outputs)?;
    Ok(outputs)
}

/// Only an output of a source measure unit can have a negative voltage or absorb
/// power. For another class, the service would not protect against it.
///
/// @relation(ARCH-012, INS-022, scope=function)
fn check_directions(hello: &pb::Hello, outputs: &OutputRatings) -> std::result::Result<(), String> {
    let class = |output: &str| {
        let mut functions = hello.functions.iter();
        let function = functions.find(|function| function.name == function_of(output));
        let class = function.map_or(&hello.instrument_class, |own| &own.instrument_class);
        Class::named(class)
    };
    for (name, ratings) in outputs {
        let Some(ratings) = ratings else { continue };
        let is_bipolar = ratings.min_volt.is_some_and(|volt| volt < 0.0)
            || ratings.max_ampere_in.is_some()
            || ratings.max_watt_in.is_some();
        if is_bipolar && !class(name).is_some_and(|class| class.is_a(Class::SourceMeasureUnit)) {
            return Err(format!(
                "the driver states a negative voltage or a current into + for the output \
                 \"{name}\", which only a SourceMeasureUnit can have"
            ));
        }
    }
    Ok(())
}

/// Checks what a driver says about outputs that only switch together. Each of
/// them must state all others, so that none is forgotten.
///
/// @relation(ARCH-012, SAF-017, scope=function)
fn check_groups(version: u32, outputs: &OutputRatings) -> std::result::Result<(), String> {
    let group = |name: &String| -> BTreeSet<String> {
        let ratings = outputs.get(name).and_then(Option::as_ref);
        let others = ratings.map_or(Vec::new(), |ratings| ratings.switched_with.clone());
        others.into_iter().chain([name.clone()]).collect()
    };
    let unswitchable = unswitchable(outputs);
    for (name, ratings) in outputs {
        let others = ratings.iter().flat_map(|ratings| &ratings.switched_with);
        for other in others {
            if version < pb::VERSION_TOGETHER {
                return Err(format!(
                    "outputs that only switch together need version {} of the driver protocol",
                    pb::VERSION_TOGETHER
                ));
            }
            if other == name || !outputs.contains_key(other) || group(other) != group(name) {
                return Err(format!(
                    "the driver states that the output \"{name}\" switches together with \
                     \"{other}\", but each output of such a group must state all others"
                ));
            }
            if unswitchable.contains(&&name[..]) {
                return Err(format!(
                    "the driver states that the output \"{name}\" cannot be switched and that \
                     it switches together with \"{other}\""
                ));
            }
        }
    }
    Ok(())
}

/// Names of the outputs that DenLab cannot switch.
///
/// @relation(SAF-018, scope=function)
fn unswitchable(outputs: &OutputRatings) -> Vec<&str> {
    let is_one = |ratings: &Option<Ratings>| ratings.as_ref().is_some_and(|r| r.unswitchable);
    let names = outputs.iter().filter(|(_, ratings)| is_one(ratings));
    names.map(|(name, _)| &name[..]).collect()
}

#[derive(Default)]
struct Process {
    child: Option<Child>,
    /// Token of a driver that was ended, and whether the switch-off function
    /// has succeeded for it.
    forced: Option<(String, std::result::Result<(), String>)>,
}

impl Instrument {
    /// Whether something may have to be switched off, also in a function that the
    /// setup does not name.
    fn has_output(&self) -> bool {
        match self.greeting() {
            // Also if the setup names no functions, so that the driver was rejected.
            Some(greeting) if greeting.has_functions => !greeting.outputs.is_empty(),
            _ => self.has_functions() || self.outputs[0].class.has_output(),
        }
    }

    /// Whether the setup names functions of this instrument.
    fn has_functions(&self) -> bool {
        !self.config.functions.is_empty()
    }

    /// Whether its only output has no name.
    fn is_single(&self) -> bool {
        !self.has_functions() && self.config.outputs.is_empty()
    }

    /// The outputs that can be measured and switched.
    fn supplies(&self) -> impl Iterator<Item = &Output> {
        let outputs = self.outputs.iter();
        outputs.filter(|output| output.class.has_output())
    }

    fn token(&self) -> Option<String> {
        self.token.lock().unwrap().clone()
    }

    /// Whether a driver has the functions and classes that the setup says.
    ///
    /// @relation(INS-028, MOD-015, scope=function)
    fn fits_functions(&self, hello: &pb::Hello) -> std::result::Result<Functions, String> {
        let functions = stated_functions(hello)?;
        if functions.is_empty() {
            return match self.config.class {
                Some(class) if hello.instrument_class == class.to_string() => Ok(functions),
                Some(class) => Err(format!(
                    "the driver is for the class {}, the setup says {class}",
                    hello.instrument_class
                )),
                None => Err(format!(
                    "the instrument has only one function, so the setup must have \"class: {}\" \
                     and no \"functions\"",
                    hello.instrument_class
                )),
            };
        }
        let all = functions.iter();
        let names = Vec::from_iter(all.map(|(name, class)| format!("{name} ({class})")));
        let names = names.join(", ");
        if !self.has_functions() {
            return Err(format!(
                "the instrument has several functions. The setup must name those it uses in \
                 \"functions\": {names}"
            ));
        }
        for (name, own) in &self.config.functions {
            match functions.get(name) {
                None => {
                    return Err(format!(
                        "the instrument has no function \"{name}\", only: {names}"
                    ))
                }
                Some(class) if *class != own.class => {
                    return Err(format!(
                        "the function \"{name}\" has the class {class}, the setup says {}",
                        own.class
                    ))
                }
                Some(_) => {}
            }
        }
        Ok(functions)
    }

    /// Whether a driver has these outputs. The setup must name those it uses.
    ///
    /// @relation(MOD-014, scope=function)
    fn fits(&self, outputs: &OutputRatings) -> std::result::Result<(), String> {
        let missing = |own: &&Output| !outputs.contains_key(&own.output);
        // A class without outputs has one without a name if it is the only function.
        let own = self.outputs.iter();
        let mut own = own.filter(|own| own.class.has_output() || own.function.is_empty());
        let Some(missing) = own.find(missing) else {
            let ratings = |own: &Output| outputs.get(&own.output).cloned().flatten();
            let mut own = self.outputs.iter();
            return own.try_for_each(|own| own.share(ratings(own).as_ref()).map(drop));
        };
        let function = &missing.function;
        if !function.is_empty() {
            let all = outputs.keys().filter(|name| function_of(name) == function);
            let names = Vec::from_iter(all.filter_map(|name| name.split_once('.')));
            let names = Vec::from_iter(names.into_iter().map(|(_, name)| name)).join(", ");
            return Err(match missing.output.split_once('.') {
                None => format!(
                    "the outputs of the function \"{function}\" have names. The setup must name \
                     those it uses in \"outputs\": {names}"
                ),
                Some(_) if names.is_empty() => format!(
                    "the function \"{function}\" has one output without a name, so the setup must \
                     not have \"outputs\" for it"
                ),
                Some((_, output)) => {
                    format!("the function \"{function}\" has no output \"{output}\", only: {names}")
                }
            });
        }
        let names = Vec::from_iter(outputs.keys().map(String::as_str)).join(", ");
        Err(match (&missing.output[..], &names[..]) {
            ("", _) => format!(
                "the outputs of the instrument have names. The setup must name those it uses \
                 in \"outputs\": {names}"
            ),
            (_, "") => "the instrument has one output without a name, so the setup must not \
                 have \"outputs\""
                .into(),
            (output, _) => format!("the instrument has no output \"{output}\", only: {names}"),
        })
    }

    /// The outputs in an answer of the driver. Every output of the setup must
    /// be there, otherwise it would never be measured.
    fn states(&self, answer: pb::ToService) -> std::result::Result<Vec<Measured>, Failed> {
        let wrong = || Failed {
            reason: "the driver gave a wrong answer".into(),
            lost: true,
        };
        let functions = self.has_functions();
        let supplies = !functions && self.has_output();
        let states = match answer.body {
            Some(Answer::Oscilloscope(_)) if !functions && !supplies => return Ok(Vec::new()),
            Some(Answer::PowerSupply(state)) if supplies => vec![state],
            Some(Answer::PowerSupplies(states)) if supplies || functions => states.outputs,
            Some(Answer::Failed(failed)) => {
                return Err(Failed {
                    reason: failed.reason,
                    lost: failed.connection_lost,
                })
            }
            _ => return Err(wrong()),
        };
        let ratings = self.ratings.lock().unwrap().clone();
        let states: Vec<Measured> = states
            .into_iter()
            .map(|state| {
                let ratings = ratings.get(&state.output).cloned().flatten();
                let mut now = State::of(&state, answer.service_time_ns, ratings.as_ref());
                let own = self.outputs.iter().find(|own| own.output == state.output);
                let share = own.map_or(Ok(1.0), |own| own.share(ratings.as_ref()));
                now.signal = now.signal.zip(share.ok()).map(|(s, share)| s.scaled(share));
                Measured {
                    state: now,
                    output: state.output,
                    coupled_with: state.coupled_with,
                }
            })
            .collect();
        let mut names: Vec<_> = states.iter().map(|state| &state.output).collect();
        names.sort();
        let unique = names.windows(2).all(|pair| pair[0] != pair[1]);
        let complete = |own: &Output| names.contains(&&own.output);
        match unique && self.supplies().all(complete) {
            true => Ok(states),
            false => Err(wrong()),
        }
    }

    fn store(&self, states: &[Measured]) {
        let unswitchable = self.unswitchable();
        let on = states
            .iter()
            .filter(|other| other.state.output_on && !unswitchable.contains(&other.output))
            .filter(|other| self.outputs.iter().all(|own| own.output != other.output))
            .map(|other| {
                let output = &other.output;
                format!("The output {output} is on, but the setup does not name it")
            });
        let others: Vec<String> = on.chain(self.general_warnings()).collect();
        for output in &self.outputs {
            if let Some(measured) = states.iter().find(|state| state.output == output.output) {
                let coupled = coupled_warning(states, &output.output);
                let warnings = Vec::from_iter(coupled.into_iter().chain(others.clone()));
                self.store_one(output, measured.state.clone(), &warnings);
            } else if self.has_functions() {
                // Perhaps the setup only names the oscilloscope.
                let mut view = output.view.lock().unwrap();
                if view.connection == Connection::Connected {
                    view.warnings.clone_from(&others);
                }
            }
        }
    }

    fn store_one(&self, output: &Output, state: State, others: &[String]) {
        let mut view = output.view.lock().unwrap();
        if output.keep(&mut view, &state, others) {
            let recorder = &self.recorder;
            recorder.measurement(&output.name, state.time_ns, &state);
            // An error only means that nobody needs it.
            let _ = output.measured.send(state);
        }
    }

    fn disconnected(&self, connection: Connection, error: String) {
        *self.token.lock().unwrap() = None;
        let greeting = self.greeting();
        *self.rated.lock().unwrap() = greeting.clone().map(|g| g.rated).unwrap_or_default();
        *self.ratings.lock().unwrap() = greeting.clone().map(|g| g.outputs).unwrap_or_default();
        let general = self.general_warnings();
        let total_watt = self.rated.lock().unwrap().max_watt;
        for (i, output) in self.outputs.iter().enumerate() {
            let mut view = output.view.lock().unwrap();
            if view.error.as_ref() != Some(&error) {
                if i == 0 {
                    log(&self.name, &error);
                }
                self.recorder.connection(&output.name, Err(error.clone()));
            }
            output.has_thresholds.store(false, Ordering::SeqCst);
            view.connection = connection;
            view.error = Some(error.clone());
            view.state = None;
            // The next instrument may be another one of the same model.
            let model = greeting.as_ref().map(|greeting| &greeting.outputs);
            view.ratings = model.and_then(|model| model.get(&output.output)?.clone());
            view.total_watt = total_watt.filter(|_| output.class.has_output());
            view.warnings = output.lasting_warnings(view.ratings.as_ref());
            view.warnings.extend(general.clone());
        }
    }

    /// Waits until this driver fails during a capture. The next measurement
    /// would notice that too, but captures may be waiting before it.
    ///
    /// @relation(SAF-008, scope=function)
    async fn capture_failed(&self, token: &str) -> String {
        let mut failed = self.failed.subscribe();
        let own = |f: &Option<(String, String)>| f.as_ref().is_some_and(|f| f.0 == token);
        let reason = match failed.wait_for(own).await {
            Ok(failed) => failed.as_ref().map(|(_, reason)| reason.clone()),
            Err(_) => None,
        };
        match reason {
            Some(reason) => reason,
            None => std::future::pending().await,
        }
    }

    /// Outputs of power supplies that are perhaps not disconnected while they are
    /// off, also those that the setup does not name: they are switched off too.
    ///
    /// @relation(SAF-026, scope=function)
    fn not_disconnected(&self) -> Vec<NotDisconnected> {
        let supplies = self.outputs.iter();
        let supplies = supplies.filter(|own| own.class.is_a(Class::PowerSupply));
        let mut all: BTreeMap<_, _> = supplies
            .map(|own| (own.output.clone(), own.view().ratings))
            .collect();
        let is_named = |name: &String| self.outputs.iter().any(|own| own.output == *name);
        let is_generator = |ratings: &Option<Ratings>| {
            let mut classes = self.outputs.iter().map(|own| own.class);
            ratings.as_ref().is_some_and(|r| r.signals.is_some())
                || (!self.has_functions() && classes.all(|c| c == Class::FunctionGenerator))
        };
        let ratings = self.ratings.lock().unwrap().clone().into_iter();
        all.extend(ratings.filter(|(name, own)| !is_named(name) && !is_generator(own)));
        let note = |(name, ratings): (String, Option<Ratings>)| {
            Some(NotDisconnected {
                detail: note_when_off(ratings.as_ref())?.into(),
                name: self.address(&name),
            })
        };
        all.into_iter().filter_map(note).collect()
    }

    fn greeting(&self) -> Option<Greeting> {
        self.greeting.lock().unwrap().clone()
    }

    /// Names of the outputs that DenLab cannot switch, also those that the setup
    /// does not name. Empty while the driver has not introduced itself.
    fn unswitchable(&self) -> Vec<String> {
        let greeting = self.greeting();
        let names = greeting.iter().flat_map(|g| unswitchable(&g.outputs));
        names.map(Into::into).collect()
    }

    /// Warnings that apply with and without a connection: for coupled outputs that
    /// the driver would not notice, and for outputs that DenLab cannot switch and
    /// that nothing else shows, because the setup does not name them.
    ///
    /// @relation(SAF-018, INS-021, scope=function)
    fn general_warnings(&self) -> Vec<String> {
        let mut names = self.unswitchable();
        names.retain(|name| self.outputs.iter().all(|own| own.output != *name));
        let warning = |name| {
            format!(
                "The output {name} may be on: DenLab cannot switch it, and the setup does not \
                 name it"
            )
        };
        let may_be_coupled = self.greeting().is_some_and(|g| g.may_be_coupled);
        let coupled = may_be_coupled.then(|| {
            "The driver cannot tell whether outputs are coupled (series, parallel, tracking). \
             Check this on the instrument before switching on: a set value could also change \
             another output, without a check of its limits"
                .to_string()
        });
        let mut warnings = Vec::from_iter(names.into_iter().map(warning).chain(coupled));
        warnings.extend(self.connected_warnings());
        warnings
    }

    /// Warnings for terminals that are connected inside the instrument, although
    /// they are in different nets of the setup.
    ///
    /// @relation(INS-019, scope=function)
    fn connected_warnings(&self) -> Vec<String> {
        let rated = self.rated.lock().unwrap();
        let warning = |terminals: &Vec<String>| {
            let mut used = terminals.iter().filter_map(|terminal| {
                let net = self.nets.get(terminal)?;
                Some((terminal, net))
            });
            let (one, net) = used.next()?;
            let (other, other_net) = used.find(|(_, other)| *other != net)?;
            Some(format!(
                "{one} and {other} are connected inside the instrument, but the setup has them \
                 in the different nets {net} and {other_net}. This can be a short circuit"
            ))
        };
        rated.connected.iter().filter_map(warning).collect()
    }

    /// Checks the power of all outputs together. `switched_on` are those that are
    /// to be on as well, `changed` has the new state of one output.
    ///
    /// @relation(INS-019, scope=function)
    fn check_total(
        &self,
        states: &[Measured],
        switched_on: &[&Output],
        changed: Option<(&Output, &State)>,
    ) -> std::result::Result<(), String> {
        let all_ratings = self.ratings.lock().unwrap().clone();
        let mut watts = Vec::new();
        for Measured { output, state, .. } in states {
            let is_switched_on = switched_on.iter().any(|on| on.output == *output);
            if !state.output_on && !is_switched_on {
                continue;
            }
            let own = self.outputs.iter().find(|own| own.output == *output);
            let ratings = all_ratings.get(output).cloned().flatten();
            let has_thresholds =
                |own: &Output| is_switched_on || own.has_thresholds.load(Ordering::SeqCst);
            let ratings = match own.is_some_and(has_thresholds) {
                true => ratings,
                false => without_thresholds(ratings.as_ref()),
            };
            let state = match changed.filter(|(own, _)| own.output == *output) {
                Some((_, new)) => new,
                None => state,
            };
            let signals = ratings
                .as_ref()
                .and_then(|ratings| ratings.signals.as_ref());
            let watt = match &state.signal {
                Some(signal) => {
                    let share = own.map_or(Ok(1.0), |own| own.share(ratings.as_ref()));
                    let share = share.map_err(|_| signal::UNKNOWN)?;
                    signals.and_then(|r| r.highest_power(&signal.scaled(1.0 / share)))
                }
                None => {
                    let limits = own.map_or_else(Limits::default, |own| own.limits.clone());
                    let (volt, ampere) = highest(state, ratings.as_ref());
                    limits.highest_power(volt, ampere, ratings.as_ref())
                }
            };
            watts.push((self.address(output), watt));
        }
        self.rated.lock().unwrap().check(&watts)
    }

    /// The outputs that switch when this one does. It comes first. Also the names
    /// of those that the setup does not name.
    ///
    /// @relation(SAF-017, scope=function)
    fn together<'a>(&'a self, output: &'a Output) -> (Vec<&'a Output>, Vec<String>) {
        let greeting = self.greeting();
        let ratings = greeting.and_then(|greeting| greeting.outputs.get(&output.output)?.clone());
        let (mut outputs, mut unnamed) = (vec![output], Vec::new());
        for name in ratings.map_or(Vec::new(), |ratings| ratings.switched_with) {
            match self.outputs.iter().find(|own| own.output == name) {
                Some(own) => outputs.push(own),
                None => unnamed.push(name),
            }
        }
        (outputs, unnamed)
    }

    /// How often each output of the setup was switched off.
    fn switched_off(&self) -> Vec<u64> {
        let count = |output: &Output| output.switched_off.load(Ordering::SeqCst);
        self.outputs.iter().map(count).collect()
    }

    /// Whether DenLab can switch at least one output.
    fn is_switchable(&self) -> bool {
        let outputs = self.greeting().map_or(0, |greeting| greeting.outputs.len());
        self.has_output() && (outputs == 0 || self.unswitchable().len() < outputs)
    }

    /// Address of one of its outputs.
    fn address(&self, output: &str) -> String {
        setup::address(&[&self.name, output])
    }

    fn connection(&self) -> Connection {
        self.outputs[0].view.lock().unwrap().connection
    }
}

/// State of an output in an answer of the driver.
struct Measured {
    output: String,
    state: State,
    /// Names of the outputs that are coupled with it now.
    coupled_with: Vec<String>,
}

/// Warning if an output is coupled with others.
///
/// @relation(INS-021, scope=function)
fn coupled_warning(states: &[Measured], output: &str) -> Option<String> {
    let mut others = BTreeSet::new();
    for state in states {
        let names = state.coupled_with.iter().map(String::as_str);
        if state.output == output {
            // Also one whose state the driver has left out.
            others.extend(names);
        } else if names.into_iter().any(|name| name == output) {
            others.insert(&state.output);
        }
    }
    others.remove(output);
    if others.is_empty() {
        return None;
    }
    let is_on = |name: &&str| {
        let mut states = states.iter();
        states.any(|state| state.output == *name && state.state.output_on)
    };
    let on = std::iter::once(output).chain(others.iter().copied());
    let on = Vec::from_iter(on.filter(is_on)).join(" and ");
    let others = Vec::from_iter(others).join(" and ");
    Some(match on.is_empty() {
        true => format!(
            "The output is coupled with {others} on the instrument. DenLab neither sets it nor \
             switches it on"
        ),
        false => format!(
            "The output is coupled with {others} on the instrument while {on} is on. The limits \
             may not hold: switch off and end the coupling"
        ),
    })
}

/// Why a driver has not carried out a request.
struct Failed {
    reason: String,
    /// The connection to the instrument is lost.
    lost: bool,
}

fn log(name: &str, message: &str) {
    let time = humantime::format_rfc3339_millis(SystemTime::now());
    eprintln!("{time} {name}: {message}");
}

pub struct Service {
    pub setup: SetupFile,
    pub state_dir: PathBuf,
    messages: Messages,
    /// Who waits for which answer of which driver. Messages that nobody waits
    /// for, for example from an unknown driver, are dropped.
    waiting: Mutex<HashMap<(String, u64), oneshot::Sender<pb::ToService>>>,
    next_id: AtomicU64,
    clock: Clock,
    instruments: BTreeMap<String, Arc<Instrument>>,
    stopping: AtomicBool,
    recorder: Arc<Recorder>,
    /// The test that is running.
    pub player: Player,
}

impl Service {
    /// Checks the power of all outputs of an instrument that are on at the same
    /// time, with their set values. One that is not known does not count.
    ///
    /// @relation(INS-019, scope=function)
    pub(crate) fn check_together(
        &self,
        instrument: &str,
        on: &[(&str, Settings)],
    ) -> std::result::Result<(), String> {
        let instrument = &self.instruments[instrument];
        let watts = on.iter().filter_map(|(name, settings)| {
            let own = instrument.outputs.iter().find(|own| own.name == *name)?;
            let view = own.view();
            if let Some(signal) = &settings.signal {
                let share = own.share(view.ratings.as_ref()).ok()?;
                let signals = view.ratings.and_then(|ratings| ratings.signals)?;
                let watt = signals.highest_power(&signal.scaled(1.0 / share))?;
                return Some((name.to_string(), Some(watt)));
            }
            // The test need not state what DenLab cannot set.
            let fixed = view.ratings.as_ref();
            let selected = view.state.and_then(|state| state.set_volt);
            let fixed_volt = fixed
                .filter(|r| r.fixed_volt)
                .and_then(|r| selected.or(r.max_volt));
            let fixed_ampere = fixed.filter(|r| r.fixed_ampere).and_then(|r| r.max_ampere);
            let volt = settings.volt.or(fixed_volt);
            let ampere = settings.ampere.or(fixed_ampere);
            let watt = own.limits.highest_power(volt, ampere, fixed)?;
            Some((name.to_string(), Some(watt)))
        });
        let watts = Vec::from_iter(watts);
        instrument.rated.lock().unwrap().check(&watts)
    }
}

/// The nets of the setup by the terminals of an instrument, without its name.
fn nets(setup: &setup::Setup, instrument: &str) -> BTreeMap<String, String> {
    let mut nets = BTreeMap::new();
    for (net, terminals) in &setup.connections {
        for terminal in terminals {
            if let Some((owner, terminal)) = terminal.split_once('.') {
                if owner == instrument {
                    nets.insert(terminal.to_string(), net.clone());
                }
            }
        }
    }
    nets
}

fn output(address: &str, supply: &setup::Supply, driver: &Driver) -> Output {
    let limits = &supply.limits;
    Output {
        name: address.into(),
        output: supply.output.clone(),
        function: supply.function.clone(),
        class: supply.class,
        limits: limits.clone(),
        load: supply.signal_load,
        view: Mutex::new(InstrumentView {
            name: address.into(),
            instrument: supply.instrument.clone(),
            function: supply.function.clone(),
            class: supply.class,
            simulated: driver.is_simulated(),
            connection: Connection::Connecting,
            error: None,
            info: None,
            limits: LimitsView {
                volt: limits.voltage.0,
                negative_volt: limits.negative_voltage.map(|l| l.0),
                ampere_in: limits.current_in.map(|l| l.0),
                ampere: limits.current.map(|l| l.0),
                watt: limits.power.map(|l| l.0),
                lowest_volt: limits.lowest_voltage.map(|l| l.0),
                load_ohm: supply.signal_load.map(|load| load.0),
            },
            ratings: None,
            total_watt: None,
            state: None,
            warnings: Vec::new(),
            notes: Vec::new(),
        }),
        others: Mutex::default(),
        stopped: Mutex::default(),
        switched_off: AtomicU64::new(0),
        has_thresholds: AtomicBool::new(false),
        measured: broadcast::Sender::new(MEASUREMENTS_WAITING),
    }
}

impl Service {
    /// Starts the drivers of the setup.
    pub async fn start(
        setup: SetupFile,
        state_dir: PathBuf,
    ) -> std::result::Result<Arc<Self>, Box<dyn std::error::Error>> {
        let (messages, incoming) = Messages::bind().await?;
        let clock = Clock::new()?;
        let recorder = Arc::new(Recorder::new(&state_dir, clock));
        let instruments = setup
            .setup
            .instruments
            .iter()
            .map(|(name, config)| {
                let outputs = setup.setup.outputs.iter();
                let instrument = Instrument {
                    name: name.clone(),
                    config: config.clone(),
                    outputs: outputs
                        .filter(|(_, supply)| supply.instrument == *name)
                        .map(|(address, supply)| output(address, supply, &config.driver))
                        .collect(),
                    token: Mutex::default(),
                    process: tokio::sync::Mutex::default(),
                    commands: tokio::sync::Mutex::default(),
                    switching: tokio::sync::Mutex::default(),
                    recorder: recorder.clone(),
                    greeting: Mutex::default(),
                    capturing: tokio::sync::Mutex::default(),
                    rated: Mutex::default(),
                    ratings: Mutex::default(),
                    nets: nets(&setup.setup, name),
                    checking: tokio::sync::Mutex::default(),
                    failed: watch::Sender::default(),
                };
                (name.clone(), Arc::new(instrument))
            })
            .collect();
        let service = Arc::new(Self {
            setup,
            state_dir,
            messages,
            waiting: Mutex::default(),
            next_id: AtomicU64::new(1),
            clock,
            instruments,
            stopping: AtomicBool::new(false),
            recorder,
            player: Player::default(),
        });
        tokio::spawn(service.clone().receive(incoming));
        for instrument in service.instruments.values() {
            tokio::spawn(service.clone().supervise(instrument.clone()));
        }
        Ok(service)
    }

    async fn receive(self: Arc<Self>, mut incoming: mpsc::Receiver<ZmqMessage>) {
        while let Some(message) = incoming.recv().await {
            let frames = message.into_vec();
            let [token, message, ..] = &frames[..] else {
                continue;
            };
            let (Ok(token), Ok(message)) = (
                String::from_utf8(token.to_vec()),
                pb::ToService::decode(&message[..]),
            ) else {
                continue;
            };
            let waiting = self
                .waiting
                .lock()
                .unwrap()
                .remove(&(token, message.reply_to));
            if let Some(waiting) = waiting {
                let _ = waiting.send(message);
            }
        }
    }

    /// Tries again for a short time if the queue to the driver is full.
    async fn send(&self, token: &str, id: u64, body: Request) -> std::result::Result<(), String> {
        let deadline = Instant::now() + SEND_TIMEOUT;
        loop {
            let message = pb::ToDriver {
                id,
                service_time_ns: self.clock.now(),
                body: Some(body.clone()),
            };
            let mut frames = ZmqMessage::from(token.as_bytes().to_vec());
            frames.push_back(message.encode_to_vec().into());
            match timeout(SEND_TIMEOUT, self.messages.send(frames)).await {
                Ok(Ok(Sent::Yes)) => return Ok(()),
                Ok(Ok(Sent::QueueFull)) => {}
                Ok(Err(error)) => return Err(error),
                Err(_) => return Err("the message cannot be sent".into()),
            }
            if Instant::now() > deadline {
                return Err("the driver does not read its messages".into());
            }
            sleep(Duration::from_millis(1)).await;
        }
    }

    fn expect(&self, token: &str, id: u64) -> Expected<'_> {
        let (sender, receiver) = oneshot::channel();
        let key = (token.to_string(), id);
        self.waiting.lock().unwrap().insert(key.clone(), sender);
        Expected {
            service: self,
            key,
            receiver,
        }
    }

    async fn request(
        &self,
        token: &str,
        body: Request,
        limit: Duration,
    ) -> std::result::Result<pb::ToService, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let expected = self.expect(token, id);
        self.send(token, id, body).await?;
        expected.wait(limit).await
    }

    /// Waits until the driver has introduced itself. `None` if it has not.
    async fn greeting(&self, instrument: &Instrument) -> Option<Greeting> {
        let deadline = Instant::now() + CHECK_TIMEOUT;
        loop {
            let greeting = instrument.greeting();
            let connecting = instrument.connection() == Connection::Connecting;
            if greeting.is_some() || !connecting || Instant::now() > deadline {
                return greeting;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// Ratings of an output. The instrument need not be connected.
    pub(crate) async fn ratings(&self, name: &str) -> Option<Ratings> {
        let Target { instrument, output } = self.target(name).ok()?;
        self.greeting(instrument).await;
        output.view().ratings
    }

    /// Lets the driver check set values without the instrument. Says for each
    /// why it is not valid. `None` if the driver cannot check them.
    ///
    /// The driver gets a process of its own for this. So it does not matter
    /// whether the instrument is connected or what the driver is doing now.
    ///
    /// @relation(INS-013, scope=function)
    pub async fn check_values(
        &self,
        name: &str,
        values: &[driver::Values],
    ) -> Option<Vec<Option<String>>> {
        let Target { instrument, output } = self.target(name).ok()?;
        if !self.greeting(instrument).await?.checks_values {
            return None;
        }
        let of_output = |values: &driver::Values| driver::Values {
            output: output.output.clone(),
            ..*values
        };
        let values: Vec<_> = values.iter().map(of_output).collect();
        let run = async {
            let _one = instrument.checking.lock().await;
            let mut child = self
                .command(instrument, "check")?
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let mut input = child.stdin.take().expect("it is piped");
            let values = serde_json::to_vec(&values)?;
            let write = async move { input.write_all(&values).await };
            let (written, output) = tokio::join!(write, child.wait_with_output());
            written?;
            let output = output?;
            if !output.status.success() {
                return Err(std::io::Error::other(output.status.to_string()));
            }
            let reasons: Vec<Option<String>> = serde_json::from_slice(&output.stdout)?;
            std::io::Result::Ok(reasons)
        };
        let problem = match timeout(CHECK_TIMEOUT, run).await {
            Ok(Ok(reasons)) if reasons.len() == values.len() => return Some(reasons),
            Ok(Ok(_)) => "the number of answers is wrong".to_string(),
            Ok(Err(error)) => error.to_string(),
            Err(_) => "it takes too long".to_string(),
        };
        log(name, &format!("the driver did not check values: {problem}"));
        None
    }

    /// Program and arguments of a driver, without the mode such as `run`.
    ///
    /// @relation(INS-004, SAF-024, scope=function)
    fn command(&self, instrument: &Instrument, mode: &str) -> std::io::Result<Command> {
        let mut command = match &instrument.config.driver {
            Driver::BuiltIn(BuiltIn::Simulated) => {
                let mut command = Command::new(std::env::current_exe()?);
                command.args(["driver", "simulated"]);
                command
            }
            Driver::Command(parts) => {
                let mut command = Command::new(&parts[0]);
                command.args(&parts[1..]);
                command
            }
        };
        let functions = instrument.config.functions.iter();
        let functions = functions.map(|(name, function)| driver::Function {
            name: name.clone(),
            class: function.class,
        });
        let outputs = instrument.supplies().map(|output| output.output.clone());
        let config = driver::Config {
            name: instrument.name.clone(),
            class: instrument.config.class,
            functions: functions.collect(),
            state_dir: self.state_dir.clone(),
            simulation: instrument.config.simulation.clone(),
            outputs: outputs.filter(|output| !output.is_empty()).collect(),
            connection: instrument.config.connection.clone(),
        };
        command
            .arg(mode)
            .env(driver::CONFIG, serde_json::to_string(&config)?)
            // Paths in the setup are relative to its file.
            .current_dir(self.setup.path.parent().expect("the path is absolute"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true);
        // Ctrl+C is for the service: it switches off before the drivers end.
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(crate::cli::BACKGROUND);
        Ok(command)
    }

    /// Starts the driver and waits until it is connected to its instrument.
    async fn connect(&self, instrument: &Instrument) -> std::result::Result<String, ConnectError> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|e| e.to_string())?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let hello = self.expect(&token, 0);
        {
            let mut process = instrument.process.lock().await;
            if self.stopping.load(Ordering::SeqCst) {
                return Err("the service is stopping".to_string().into());
            }
            let child = self
                .command(instrument, "run")
                .and_then(|mut command| {
                    command
                        .env(driver::ENDPOINT, &self.messages.endpoint)
                        .env(driver::TOKEN, &token)
                        .spawn()
                })
                .map_err(|e| format!("the driver does not start: {e}"))?;
            process.child = Some(child);
        }
        let hello = tokio::select! {
            hello = hello.wait(CONNECT_TIMEOUT) => hello?,
            reason = self.ended(instrument) => return Err(reason.into()),
        };
        let Some(Answer::Hello(hello)) = hello.body else {
            return Err("the first message of the driver is not Hello"
                .to_string()
                .into());
        };
        let model = stated_outputs(&hello).and_then(|outputs| {
            let functions = instrument.fits_functions(&hello);
            let rated = hello.instrument.clone().unwrap_or_default();
            let checked = InstrumentRatings::new(rated, |name| has_terminals(&hello, name));
            let rated = checked.clone().unwrap_or_default();
            // Also if the setup does not fit: switching off needs to know which
            // outputs cannot be switched.
            if functions.is_ok() || !hello.functions.is_empty() {
                *instrument.greeting.lock().unwrap() = Some(Greeting {
                    checks_values: hello.checks_values,
                    has_functions: !hello.functions.is_empty(),
                    outputs: outputs.clone(),
                    may_be_coupled: outputs.len() > 1
                        && hello.coupling() == pb::Coupling::Unspecified,
                    rated: rated.clone(),
                    triggers: hello.trigger_connections.clone(),
                });
                *instrument.rated.lock().unwrap() = rated;
                *instrument.ratings.lock().unwrap() = outputs.clone();
            }
            functions?;
            checked?;
            check_triggers(&hello)?;
            instrument.fits(&outputs).map(|()| outputs)
        });
        let model = match model {
            Ok(model) => model,
            Err(reason) => {
                let reject = Request::Reject(pb::Reject {
                    reason: reason.clone(),
                });
                let _ = self.send(&token, 0, reject).await;
                // Time to read the message and to show it.
                let _ = timeout(STOP_TIMEOUT, self.ended(instrument)).await;
                return Err(ConnectError::Rejected(reason));
            }
        };
        let general = instrument.general_warnings();
        let total_watt = instrument.rated.lock().unwrap().max_watt;
        for output in &instrument.outputs {
            let mut view = output.view.lock().unwrap();
            view.ratings = model.get(&output.output).cloned().flatten();
            view.total_watt = total_watt.filter(|_| output.class.has_output());
            view.warnings = output.lasting_warnings(view.ratings.as_ref());
            view.warnings.extend(general.clone());
        }
        let welcome = Request::Welcome(pb::Welcome {
            heartbeat_timeout_ms: HEARTBEAT_TIMEOUT.as_millis() as u32,
        });
        let connected = tokio::select! {
            answer = self.request(&token, welcome, CONNECT_TIMEOUT) => answer?,
            error = self.heartbeat(&token) => return Err(error.into()),
            reason = self.ended(instrument) => return Err(reason.into()),
        };
        let info = match connected.body {
            Some(Answer::Connected(info)) => info,
            Some(Answer::Failed(failed)) => return Err(failed.reason.into()),
            _ => return Err("the driver did not answer Connected".to_string().into()),
        };
        // Trying again would not change the driver.
        let has_names = !hello.outputs.is_empty() && hello.protocol_version != pb::VERSION;
        let actual = match has_names || !hello.functions.is_empty() {
            false => output_ratings(vec![pb::Output {
                name: String::new(),
                ratings: info.ratings,
            }]),
            _ if info.ratings.is_some() => {
                Err("the driver must state the ratings for each output".into())
            }
            _ => output_ratings(info.outputs),
        };
        let actual = actual.and_then(|actual| check_directions(&hello, &actual).map(|()| actual));
        let actual = actual.map_err(ConnectError::Rejected)?;
        if let Some(name) = actual.keys().find(|name| !model.contains_key(*name)) {
            let reason = format!("the driver has not stated the output \"{name}\" before");
            return Err(ConnectError::Rejected(reason));
        }
        // An older service would not have noticed that.
        let known = unswitchable(&model);
        if unswitchable(&actual)
            .iter()
            .any(|name| !known.contains(name))
        {
            let reason = "the driver has not stated before that an output cannot be switched";
            return Err(ConnectError::Rejected(reason.into()));
        }
        // @relation(SAF-017, scope=line)
        for (name, actual) in &actual {
            let others = actual.as_ref().map_or(&[][..], |r| &r.switched_with);
            let known = model[name].as_ref().map_or(&[][..], |r| &r.switched_with);
            if !others.is_empty() && others != known {
                let reason = "the driver has not stated before which outputs switch together";
                return Err(ConnectError::Rejected(reason.into()));
            }
        }
        if let Some(rated) = info.instrument {
            let actual = InstrumentRatings::new(rated, |name| has_terminals(&hello, name));
            let actual = actual.map_err(ConnectError::Rejected)?;
            let mut rated = instrument.rated.lock().unwrap();
            let model = std::mem::take(&mut *rated);
            *rated = actual.or_model(model);
        }
        let total_watt = instrument.rated.lock().unwrap().max_watt;
        let info = Info {
            manufacturer: info.manufacturer,
            model: info.model,
            serial_number: info.serial_number,
            output_stays_on: info.output_stays_on,
        };
        let ratings = model.into_iter().map(|(name, model)| {
            let actual = actual.get(&name).cloned().flatten();
            let ratings = match actual {
                Some(actual) => Some(actual.or_model(model.as_ref())),
                None => model,
            };
            (name, ratings)
        });
        let ratings = OutputRatings::from_iter(ratings);
        *instrument.ratings.lock().unwrap() = ratings.clone();
        for output in &instrument.outputs {
            let mut view = output.view.lock().unwrap();
            view.connection = Connection::Connected;
            view.total_watt = total_watt.filter(|_| output.class.has_output());
            view.ratings = ratings.get(&output.output).cloned().flatten();
            view.error = None;
            view.info = Some(info.clone());
        }
        *instrument.token.lock().unwrap() = Some(token.clone());
        Ok(token)
    }

    /// Sends the sign of life until that fails.
    ///
    /// @relation(SAF-009, scope=function)
    async fn heartbeat(&self, token: &str) -> String {
        loop {
            let message = Request::Heartbeat(pb::Heartbeat {});
            if let Err(error) = self.send(token, 0, message).await {
                return error;
            }
            sleep(HEARTBEAT).await;
        }
    }

    /// Waits until the driver ends.
    async fn ended(&self, instrument: &Instrument) -> String {
        loop {
            // Locked: it is just being ended.
            if let Ok(mut process) = instrument.process.try_lock() {
                match process.child.as_mut().map(|child| child.try_wait()) {
                    Some(Ok(None)) => {}
                    Some(Ok(Some(status))) => return format!("the driver has ended: {status}"),
                    Some(Err(error)) => return format!("the driver has ended: {error}"),
                    None => return "the driver was ended because it did not switch off".into(),
                }
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// Reads the instrument regularly until that fails.
    async fn measure(self: &Arc<Self>, instrument: &Arc<Instrument>, token: &str) -> String {
        let mut last_read = Instant::now();
        loop {
            let started = Instant::now();
            // A capture can take longer than an answer may take. An instrument
            // with several functions answers all the same.
            // @relation(INS-030, scope=line)
            let capturing = match instrument.has_functions() || instrument.has_output() {
                true => None,
                false => Some(instrument.capturing.lock().await),
            };
            match self.read(instrument, token).await {
                Err(error) => return error,
                // @relation(SAF-028, scope=line)
                Ok(None) if last_read.elapsed() < UNREAD_TIMEOUT => {}
                Ok(None) => self.protect_sources(instrument, None).await,
                Ok(Some(states)) => {
                    last_read = Instant::now();
                    self.protect_sources(instrument, Some(&states)).await;
                }
            }
            drop(capturing);
            sleep(MEASURING.saturating_sub(started.elapsed())).await;
        }
    }

    /// Switches off every output that discharges a source too far, also if it was
    /// already on when DenLab connected. Without `states`, the instrument has not
    /// been read for some time.
    ///
    /// @relation(SAF-028, scope=function)
    async fn protect_sources(
        self: &Arc<Self>,
        instrument: &Arc<Instrument>,
        states: Option<&[Measured]>,
    ) {
        let unswitchable = instrument.unswitchable();
        for (i, output) in instrument.outputs.iter().enumerate() {
            if unswitchable.contains(&output.output) {
                continue;
            }
            let checked = match states {
                Some(states) => {
                    let state = states.iter().find(|state| state.output == output.output);
                    state.map_or(Ok(()), |state| output.limits.check_absorbing(&state.state))
                }
                None => match output.view().state {
                    // It may be on. Once is enough: ending the driver again and
                    // again would also switch off the other instruments. A reason
                    // from before, when it was seen to be off, does not count.
                    None if output.waits_for_off() => Ok(()),
                    None => output.limits.check_unread(true),
                    Some(last) => output.limits.check_unread(last.output_on),
                },
            };
            let Err(reason) = checked else { continue };
            let message = format!("DenLab has switched off {}: {reason}", output.name);
            log(&output.name, &message);
            let (together, _) = instrument.together(output);
            for output in &together {
                *output.stopped.lock().unwrap() = Some(Stopped {
                    message: message.clone(),
                    was_off: false,
                });
            }
            if together.iter().any(|output| self.player.uses(&output.name)) {
                self.player.abort(&message);
            }
            // A task of its own: measuring ends as soon as the driver is ended,
            // and that must not interrupt its switch-off function.
            let (service, instrument) = (self.clone(), instrument.clone());
            let off = tokio::spawn(async move {
                let output = &instrument.outputs[i];
                let result = service.switch_off(&instrument, Some(output)).await;
                log(&output.name, &result.detail);
            });
            let _ = off.await;
        }
    }

    /// Only an error if the connection is lost.
    async fn read(
        &self,
        instrument: &Instrument,
        token: &str,
    ) -> std::result::Result<Option<Vec<Measured>>, String> {
        let read = Request::Read(pb::Read {});
        let answer = self.request(token, read, ANSWER_TIMEOUT).await?;
        match instrument.states(answer) {
            Ok(states) => {
                instrument.store(&states);
                Ok(Some(states))
            }
            Err(failed) if !failed.lost => Ok(None),
            Err(failed) => Err(failed.reason),
        }
    }

    /// Keeps the driver of one instrument running.
    async fn supervise(self: Arc<Self>, instrument: Arc<Instrument>) {
        loop {
            match self.connect(&instrument).await {
                Ok(token) => {
                    log(&instrument.name, "connected");
                    for output in &instrument.outputs {
                        let info = output.view().info;
                        self.recorder.connection(&output.name, Ok(info));
                    }
                    // The sign of life comes from the same task as the
                    // measurements. If it fails, the driver switches off.
                    let reason = tokio::select! {
                        reason = self.measure(&instrument, &token) => reason,
                        reason = self.heartbeat(&token) => reason,
                        reason = self.ended(&instrument) => reason,
                        reason = instrument.capture_failed(&token) => reason,
                    };
                    self.lost(&instrument, &token, reason).await;
                }
                Err(error) => {
                    if let Some(mut child) = instrument.process.lock().await.child.take() {
                        let _ = child.kill().await;
                    }
                    if self.stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    match error {
                        ConnectError::Rejected(reason) => {
                            instrument.disconnected(Connection::Rejected, reason);
                            return;
                        }
                        ConnectError::Failed(reason) => {
                            instrument.disconnected(Connection::Lost, reason);
                        }
                    }
                }
            }
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            // Connecting again does not change anything on the instrument.
            sleep(RECONNECT).await;
        }
    }

    /// The connection to an instrument was lost or its driver has failed.
    ///
    /// @relation(SAF-007, SAF-008, scope=function)
    async fn lost(self: &Arc<Self>, instrument: &Arc<Instrument>, token: &str, reason: String) {
        instrument.disconnected(Connection::Lost, reason.clone());
        // Nobody answers these requests any more. A capture would wait for
        // seconds and keep the next driver from being read.
        self.waiting.lock().unwrap().retain(|key, _| key.0 != token);
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        let message = format!("the connection to {} was lost", instrument.name);
        self.player.abort(&message);
        let mut others = JoinSet::new();
        for other in self.instruments.values() {
            if !Arc::ptr_eq(other, instrument) && other.is_switchable() {
                let (service, other) = (self.clone(), other.clone());
                others.spawn(async move { service.switch_off(&other, None).await });
            }
        }
        let result = match self.force_off(instrument, Some(token)).await {
            Ok(()) => {
                let except: Vec<_> = instrument.unswitchable();
                match instrument.is_single() {
                    _ if !instrument.is_switchable() => "DenLab cannot switch it off".to_string(),
                    _ if !except.is_empty() => format!(
                        "all outputs were switched off except {}, which DenLab cannot switch",
                        except.join(", ")
                    ),
                    true => "the output was switched off".to_string(),
                    false => "all outputs were switched off".to_string(),
                }
            }
            Err(error) => may_be_on(instrument, &error),
        };
        if instrument.has_output() {
            instrument.disconnected(Connection::Lost, format!("{reason}; {result}"));
        }
        while let Some(result) = others.join_next().await {
            if let Ok(result) = result {
                let message = format!("switched off with {}: {}", instrument.name, result.detail);
                log(&result.name, &message);
            }
        }
    }

    /// Ends the driver and starts its switch-off function, if the instrument
    /// has an output.
    ///
    /// @relation(SAF-010, scope=function)
    async fn force_off(
        &self,
        instrument: &Instrument,
        token: Option<&str>,
    ) -> std::result::Result<(), String> {
        let mut process = instrument.process.lock().await;
        if let (Some(token), Some((forced, Ok(())))) = (token, &process.forced) {
            if token == forced {
                return Ok(());
            }
        }
        if let Some(mut child) = process.child.take() {
            child.kill().await.map_err(|e| e.to_string())?;
        }
        if !instrument.has_output() {
            return Ok(());
        }
        let run = async {
            let mut child = self
                .command(instrument, "switch-off")
                .and_then(|mut command| command.spawn())
                .map_err(|e| format!("the switch-off function does not start: {e}"))?;
            match timeout(SWITCH_OFF_FUNCTION_TIMEOUT, child.wait()).await {
                Ok(Ok(status)) if status.success() => Ok(()),
                Ok(Ok(status)) => Err(format!("the switch-off function has failed: {status}")),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("the switch-off function does not end".into()),
            }
        };
        let result = run.await;
        process.forced = token.map(|token| (token.to_string(), result.clone()));
        result
    }

    /// Switches off one output, or without `only` all of the instrument, also
    /// those that the setup does not name. If the driver does not confirm in
    /// time, its switch-off function always switches off all of them.
    ///
    /// @relation(SAF-010, SAF-012, SAF-016, scope=function)
    async fn switch_off(&self, instrument: &Instrument, only: Option<&Output>) -> OffResult {
        let mut outputs = match only {
            Some(output) => instrument.together(output).0,
            None => instrument.supplies().collect(),
        };
        let unswitchable = instrument.unswitchable();
        outputs.retain(|output| !unswitchable.contains(&output.output));
        let recorder = &self.recorder;
        let names: Vec<_> = outputs.iter().map(|output| &output.name[..]).collect();
        let numbers = recorder.begin_all(&names, Action::Off, (None, None));
        for output in outputs {
            output.switched_off.fetch_add(1, Ordering::SeqCst);
        }
        let result = self.switch_off_now(instrument, only).await;
        for number in numbers {
            let error = (!result.off).then(|| result.detail.clone());
            recorder.end(number, error);
        }
        result
    }

    async fn switch_off_now(&self, instrument: &Instrument, only: Option<&Output>) -> OffResult {
        let token = instrument.token();
        let name = only.map_or(&instrument.name, |output| &output.name);
        let mut reason = "the driver was not connected".to_string();
        if let Some(token) = &token {
            // One after the other: a driver answers a request to switch off
            // with Failed if the next one replaces it.
            let confirmed = async {
                let _switching = instrument.switching.lock().await;
                let off = Request::SwitchOff(pb::SwitchOff {
                    output: only.map_or(String::new(), |only| only.output.clone()),
                });
                match instrument.token().as_ref() == Some(token) {
                    true => self.request(token, off, OFF_TIMEOUT).await,
                    false => Err("the driver was ended".into()),
                }
            };
            // The whole instrument must be off in time, also if single outputs
            // are waiting before it. These may wait for each other.
            let confirmed = match only.is_some_and(|only| !only.output.is_empty()) {
                true => confirmed.await,
                false => timeout(OFF_TIMEOUT, confirmed)
                    .await
                    .unwrap_or_else(|_| Err("the driver does not answer".into())),
            };
            let states = confirmed.map(|answer| instrument.states(answer));
            match &states {
                Ok(Ok(_)) => {}
                Ok(Err(failed)) => {
                    reason = format!("the driver could not switch off ({})", failed.reason);
                }
                Err(error) => reason.clone_from(error),
            }
            if let Ok(Ok(states)) = states {
                // @relation(SAF-017, scope=line)
                let names = only.map(|only| {
                    let (outputs, unnamed) = instrument.together(only);
                    let names = outputs.into_iter().map(|output| output.output.clone());
                    Vec::from_iter(names.chain(unnamed))
                });
                let concerned = |state: &&Measured| {
                    let names = names.as_ref();
                    names.is_none_or(|names| names.contains(&state.output))
                };
                let unswitchable = instrument.unswitchable();
                let mut concerned = states
                    .iter()
                    .filter(concerned)
                    .filter(|state| !unswitchable.contains(&state.output));
                let Some(on) = concerned.find(|state| state.state.output_on) else {
                    instrument.store(&states);
                    return OffResult {
                        name: name.clone(),
                        off: true,
                        detail: "confirmed by the instrument".into(),
                    };
                };
                let on = instrument.address(&on.output);
                reason = format!("the driver has reported that {on} is still on");
            }
        }
        // This switches off all outputs.
        for output in &instrument.outputs {
            output.switched_off.fetch_add(1, Ordering::SeqCst);
        }
        let result = self.force_off(instrument, token.as_deref()).await;
        if token.is_some() && instrument.token() == token {
            instrument.disconnected(Connection::Lost, format!("{reason}, so it was ended"));
        }
        let function = format!("{reason}, its switch-off function was used");
        OffResult {
            name: name.clone(),
            off: result.is_ok(),
            detail: match result {
                Ok(()) if instrument.greeting().is_none() => format!(
                    "{function}. The driver has not said whether an output cannot be switched"
                ),
                Ok(()) if only.is_some_and(|only| !only.output.is_empty()) => {
                    format!("{function}, for all outputs of {}", instrument.name)
                }
                Ok(()) => function,
                Err(error) => may_be_on(instrument, &error),
            },
        }
    }

    /// Switches off all outputs of the setup at the same time.
    ///
    /// @relation(SAF-004, SAF-005, SAF-012, SAF-018, scope=function)
    pub async fn all_outputs_off(self: &Arc<Self>) -> OffResults {
        let reason = "all outputs were switched off";
        self.player.abort(reason);
        let mut results = loop {
            let mut running = JoinSet::new();
            for instrument in self.instruments.values().filter(|i| i.is_switchable()) {
                let (service, instrument) = (self.clone(), instrument.clone());
                running.spawn(async move { service.switch_off(&instrument, None).await });
            }
            let results = running.join_all().await;
            // A test that started in the meantime may have switched one on.
            if !self.player.abort(reason) {
                break results;
            }
        };
        results.sort_by(|a, b| a.name.cmp(&b.name));
        let not_switchable = self.instruments.values().flat_map(|instrument| {
            let names = instrument.unswitchable().into_iter();
            names.map(|name| instrument.address(&name))
        });
        let instruments = self.instruments.values();
        let not_disconnected = instruments.flat_map(|own| own.not_disconnected());
        OffResults {
            outputs: results,
            not_switchable: not_switchable.collect(),
            not_disconnected: not_disconnected.collect(),
        }
    }

    /// Switches off all outputs and ends the drivers.
    ///
    /// @relation(SAF-013, scope=function)
    pub async fn stop(self: &Arc<Self>) -> OffResults {
        self.stopping.store(true, Ordering::SeqCst);
        let results = self.all_outputs_off().await;
        // It still uses the drivers.
        if timeout(STOP_TIMEOUT, self.player.ended()).await.is_err() {
            log("test", "does not end, the drivers are stopped anyway");
        }
        // The outputs are off. A disk that hangs must not hold up the rest.
        let recording = timeout(STOP_TIMEOUT, self.recorder.close()).await;
        if let Ok(Some(Running {
            error: Some(error), ..
        })) = recording
        {
            log("recording", &format!("not complete: {error}"));
        }
        let mut ending = JoinSet::new();
        for instrument in self.instruments.values() {
            let (service, instrument) = (self.clone(), instrument.clone());
            ending.spawn(async move {
                if let Some(token) = instrument.token() {
                    let _ = service.send(&token, 0, Request::Stop(pb::Stop {})).await;
                }
                let mut process = instrument.process.lock().await;
                if let Some(mut child) = process.child.take() {
                    if timeout(STOP_TIMEOUT, child.wait()).await.is_err() {
                        let _ = child.kill().await;
                    }
                }
            });
        }
        ending.join_all().await;
        results
    }

    /// Records an action from its beginning to its result.
    async fn recorded(
        &self,
        output: &Output,
        action: Action,
        values: impl Into<Values<'_>>,
        work: impl Future<Output = Result<InstrumentView>>,
    ) -> Result<InstrumentView> {
        let number = self.recorder.begin(&output.name, action, values);
        let result = work.await;
        let error = result.as_ref().err().map(|e| e.message.clone());
        self.recorder.end(number, error);
        result
    }

    /// The recording that is running.
    pub fn recording(&self) -> Option<Running> {
        self.recorder.running()
    }

    /// Records all instruments from now on.
    ///
    /// @relation(OPS-006, scope=function)
    pub async fn start_recording(&self) -> Result<Running> {
        let views = self.views();
        let started = self.recorder.start(&self.setup, &views).await;
        started.map_err(rejected)
    }

    /// Ends the recording. An error if it is not complete.
    ///
    /// @relation(OPS-006, scope=function)
    pub async fn stop_recording(&self) -> Result<Running> {
        let recording = self.recorder.stop().await;
        let recording = recording.ok_or_else(|| rejected("no recording is running"))?;
        match &recording.error {
            None => Ok(recording),
            Some(error) => Err(not_carried_out(format!(
                "the recording {} is not complete: {error}",
                recording.id
            ))),
        }
    }

    /// The output with this address, or all outputs of the setup that the
    /// function with this address or the instrument with this name has.
    ///
    /// @relation(MOD-015, scope=function)
    fn targets(&self, name: &str) -> Result<Vec<Target<'_>>> {
        fn of(instrument: &Arc<Instrument>) -> impl Iterator<Item = Target<'_>> {
            let outputs = instrument.outputs.iter();
            outputs.map(move |output| Target { instrument, output })
        }
        if let Some(instrument) = self.instruments.get(name) {
            return Ok(of(instrument).collect());
        }
        let all = self.instruments.values().flat_map(of);
        let targets = Vec::from_iter(all.filter(|Target { instrument, output }| {
            let function = &output.function;
            let is_function = || !function.is_empty() && instrument.address(function) == name;
            output.name == name || is_function()
        }));
        match targets.is_empty() {
            false => Ok(targets),
            true => Err(Error {
                kind: ErrorKind::UnknownInstrument,
                message: format!(
                    "there is no instrument \"{name}\" in the setup, only: {}",
                    Vec::from_iter(self.setup.setup.outputs.keys().cloned()).join(", ")
                ),
            }),
        }
    }

    /// Exactly one output that can be set and switched.
    fn target(&self, name: &str) -> Result<Target<'_>> {
        let targets = self.supplies(name)?;
        match targets[..] {
            [target] => Ok(target),
            _ => {
                let names: Vec<_> = targets.iter().map(|t| t.output.name.clone()).collect();
                Err(rejected(format!(
                    "{name} has several outputs, name one of them: {}",
                    names.join(", ")
                )))
            }
        }
    }

    /// Like `target`, only for this class.
    fn target_of(&self, name: &str, class: Class) -> Result<Target<'_>> {
        let target = self.target(name)?;
        let name = &target.output.name;
        match target.output.class {
            own if own.is_a(class) => Ok(target),
            Class::FunctionGenerator => Err(rejected(format!(
                "{name} is a function generator, use \"denlab generate {name}\""
            ))),
            own => Err(rejected(format!("{name} is not a {class}, but a {own}"))),
        }
    }

    /// Like `targets`, for outputs that can be set and switched.
    fn supplies(&self, name: &str) -> Result<Vec<Target<'_>>> {
        let mut targets = self.targets(name)?;
        let first = targets[0].output;
        targets.retain(|target| target.output.class.has_output());
        match targets.is_empty() {
            false => Ok(targets),
            true => Err(rejected(format!(
                "{0} is an oscilloscope, use \"denlab capture {0}\"",
                first.name
            ))),
        }
    }

    /// Captures signals with an oscilloscope.
    ///
    /// @relation(INS-025, scope=function)
    pub async fn capture(&self, name: &str, settings: &Capture) -> Result<Waveforms> {
        let target = self.oscilloscope(name)?;
        self.capture_as(User::Client, target, settings, None).await
    }

    /// Like `capture`, for the test that uses the oscilloscope. With `inputs`, a
    /// simulated one sees these signals from now on. What it would capture much
    /// later is not what the test wants to see, so that is an error.
    ///
    /// @relation(TST-041, scope=function)
    pub(crate) async fn capture_for_test(
        &self,
        name: &str,
        settings: &Capture,
        inputs: Option<ScopeInputs>,
    ) -> Result<Waveforms> {
        let target = self.oscilloscope(name)?;
        self.capture_as(User::Test, target, settings, inputs).await
    }

    fn oscilloscope(&self, name: &str) -> Result<Target<'_>> {
        let mut targets = self.targets(name)?;
        targets.retain(|target| target.output.class == Class::Oscilloscope);
        match targets[..] {
            [target] => Ok(target),
            [] => Err(rejected(format!("{name} is not an oscilloscope"))),
            _ => {
                let names = targets.iter().map(|t| t.output.name.clone());
                Err(rejected(format!(
                    "{name} has several oscilloscopes, name one of them: {}",
                    Vec::from_iter(names).join(", ")
                )))
            }
        }
    }

    async fn capture_as(
        &self,
        user: User,
        target: Target<'_>,
        settings: &Capture,
        inputs: Option<ScopeInputs>,
    ) -> Result<Waveforms> {
        let Target { instrument, output } = target;
        settings.check().map_err(rejected)?;
        let _capture = match user {
            User::Client => instrument.capturing.lock().await,
            User::Test => timeout(CAPTURE_DELAY, instrument.capturing.lock())
                .await
                .map_err(|_| {
                    not_carried_out("the oscilloscope was busy when the capture should begin")
                })?,
        };
        self.may_change(output, user)?;
        if let Some(inputs) = inputs {
            self.simulate_inputs(target, &inputs).await?;
        }
        let token = self.ready(instrument).await?;
        let request = Request::Capture(pb::Capture {
            function: output.function.clone(),
            ..settings.into()
        });
        let limit = settings.waits() + CAPTURE_TIMEOUT;
        let failed = |reason: String| {
            let failed = Some((token.clone(), reason.clone()));
            instrument.failed.send_replace(failed);
            not_carried_out(reason)
        };
        // It is about to be ended, so another capture would only wait in vain.
        if let Some((_, reason)) = instrument.failed.borrow().as_ref().filter(|f| f.0 == token) {
            return Err(not_carried_out(reason.clone()));
        }
        let answer = self.request(&token, request, limit).await;
        let answer = answer.map_err(failed)?;
        let time = time_text(answer.service_time_ns);
        match answer.body {
            Some(Answer::Waveforms(waveforms)) => {
                Waveforms::new(&output.name, time, settings, waveforms).map_err(not_carried_out)
            }
            Some(Answer::Failed(answer)) if answer.connection_lost => Err(failed(answer.reason)),
            Some(Answer::Failed(answer)) => Err(not_carried_out(answer.reason)),
            _ => Err(failed("the driver gave a wrong answer".into())),
        }
    }

    /// Waits while the driver of an instrument is starting.
    async fn settle(&self, output: &Output) -> InstrumentView {
        let deadline = Instant::now() + 2 * CONNECT_TIMEOUT;
        loop {
            let view = output.view();
            let waiting = match view.connection {
                Connection::Connecting => true,
                Connection::Connected => view.class.has_output() && view.state.is_none(),
                Connection::Lost | Connection::Rejected => false,
            };
            if !waiting || Instant::now() > deadline {
                return view;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    fn outputs(&self) -> impl Iterator<Item = &Output> {
        self.instruments.values().flat_map(|i| &i.outputs)
    }

    pub async fn status(&self) -> Vec<InstrumentView> {
        let mut views = Vec::new();
        for output in self.outputs() {
            views.push(self.settle(output).await);
        }
        views
    }

    /// The current state, also of instruments that are still connecting.
    pub fn views(&self) -> Vec<InstrumentView> {
        self.outputs().map(Output::view).collect()
    }

    pub async fn status_of(&self, name: &str) -> Result<Views> {
        let mut views = Vec::new();
        for target in self.targets(name)? {
            views.push(self.settle(target.output).await);
        }
        Ok(views.into())
    }

    /// Token of an instrument that can carry out commands.
    async fn ready(&self, instrument: &Instrument) -> Result<String> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(rejected("the service is stopping"));
        }
        let view = self.settle(&instrument.outputs[0]).await;
        instrument.token().ok_or_else(|| {
            let reason = view.error.unwrap_or("it is still connecting".into());
            not_carried_out(format!("{} is not connected: {reason}", instrument.name))
        })
    }

    /// The outputs of the instrument after a command.
    fn views_after(
        &self,
        instrument: &Instrument,
        answer: pb::ToService,
    ) -> Result<Vec<InstrumentView>> {
        let states = instrument
            .states(answer)
            .map_err(|failed| not_carried_out(failed.reason))?;
        instrument.store(&states);
        let view = |output: &Output| {
            let mut view = output.view();
            // What this command has done, also if another answer is newer.
            let own = states.iter().find(|state| state.output == output.output);
            view.state = view.state.and(own.map(|own| own.state.clone()));
            view
        };
        Ok(instrument.outputs.iter().map(view).collect())
    }

    fn view_after(&self, target: Target<'_>, answer: pb::ToService) -> Result<InstrumentView> {
        let views = self.views_after(target.instrument, answer)?;
        let own = views.into_iter().find(|v| v.name == target.output.name);
        Ok(own.expect("it is an output of the instrument"))
    }

    async fn command_to(
        &self,
        target: Target<'_>,
        token: &str,
        request: Request,
    ) -> Result<InstrumentView> {
        let answer = self
            .request(token, request, ANSWER_TIMEOUT)
            .await
            .map_err(not_carried_out)?;
        self.view_after(target, answer)
    }

    /// Reads the instrument now.
    pub async fn read_now(&self, name: &str) -> Result<Views> {
        self.command_to_all(&self.supplies(name)?, Request::Read(pb::Read {}))
            .await
    }

    /// A command for the whole instrument. Returns the given outputs of it.
    async fn command_to_all(&self, targets: &[Target<'_>], request: Request) -> Result<Views> {
        let instrument = targets[0].instrument;
        let token = self.ready(instrument).await?;
        let answer = self.request(&token, request, ANSWER_TIMEOUT).await;
        let mut views = self.views_after(instrument, answer.map_err(not_carried_out)?)?;
        views.retain(|view| targets.iter().any(|t| t.output.name == view.name));
        Ok(views.into())
    }

    /// Sets voltage, current or both, if they are within the limits.
    ///
    /// @relation(SAF-001, INS-016, INS-019, scope=function)
    pub async fn set(
        &self,
        name: &str,
        volt: Option<f64>,
        ampere: Option<f64>,
    ) -> Result<InstrumentView> {
        let target = self.target_of(name, Class::PowerSupply)?;
        let work = self.set_values(target, User::Client, volt, ampere);
        self.recorded(target.output, Action::Set, (volt, ampere), work)
            .await
    }

    /// Like `set`, for the test that uses the instrument.
    pub(crate) async fn set_for_test(
        &self,
        name: &str,
        volt: Option<f64>,
        ampere: Option<f64>,
    ) -> Result<InstrumentView> {
        let target = self.target_of(name, Class::PowerSupply)?;
        let work = self.set_values(target, User::Test, volt, ampere);
        self.recorded(target.output, Action::Set, (volt, ampere), work)
            .await
    }

    /// While a test uses an output, only the test may change it. Everybody may
    /// switch off.
    ///
    /// The caller holds the lock for commands. So a command that has started
    /// before the test is over when the test reads the instrument.
    fn may_change(&self, output: &Output, user: User) -> Result<()> {
        if user == User::Client && self.player.uses(&output.name) {
            return Err(rejected(format!(
                "a test is using {}. \"denlab test stop\" ends it.",
                output.name
            )));
        }
        Ok(())
    }

    /// Reads an instrument when no command for it is running.
    pub(crate) async fn read_alone(&self, name: &str) -> Result<InstrumentView> {
        let target = self.target(name)?;
        let _command = target.instrument.commands.lock().await;
        let token = self.ready(target.instrument).await?;
        self.command_to(target, &token, Request::Read(pb::Read {}))
            .await
    }

    async fn set_values(
        &self,
        target: Target<'_>,
        user: User,
        volt: Option<f64>,
        ampere: Option<f64>,
    ) -> Result<InstrumentView> {
        let Target { instrument, output } = target;
        // @relation(INS-020, scope=line)
        let bipolar = output.class.is_a(Class::SourceMeasureUnit);
        let is = |value: Option<f64>, bipolar| {
            value.is_none_or(|value| value.is_finite() && (bipolar || value >= 0.0))
        };
        if !is(volt, bipolar) || !is(ampere, false) {
            return Err(rejected("a set value must not be negative"));
        }
        let limits = &output.limits;
        limits.check(volt, ampere).map_err(rejected)?;
        let _command = instrument.commands.lock().await;
        self.may_change(output, user)?;
        let token = self.ready(instrument).await?;
        // Now that it is connected, these are the ratings of the instrument.
        let ratings = output.view().ratings;
        if let Some(ratings) = &ratings {
            ratings.check(volt, None).map_err(rejected)?;
            ratings.check(None, ampere).map_err(rejected)?;
        }
        let states = self.current(instrument, &token).await?;
        let state = states.iter().find(|state| state.output == output.output);
        let state = state.ok_or_else(|| not_carried_out("the instrument cannot be read"))?;
        let state = &state.state;
        let fixed = |what: fn(&Ratings) -> bool| ratings.as_ref().is_some_and(what);
        let (fixed_volt, fixed_ampere) = (fixed(|r| r.fixed_volt), fixed(|r| r.fixed_ampere));
        // Nothing is known about the values that the output will have then.
        // @relation(INS-023, scope=line)
        let changed = state.held.map(|_| State {
            held: None,
            ..state.clone()
        });
        if changed.is_some() {
            if state.output_on {
                return Err(rejected(CHANGE_WHILE_OFF));
            }
            if volt.is_none() || ampere.is_none() {
                return Err(rejected(
                    "the output is set to hold a current. State voltage and current to change that",
                ));
            }
        }
        let state = changed.as_ref().unwrap_or(state);
        let volt = settable("voltage", volt, fixed_volt, state.set_volt, Volt)?;
        let ampere = settable("current", ampere, fixed_ampere, state.set_ampere, Ampere)?;
        if volt.is_none() && ampere.is_none() {
            return self
                .command_to(target, &token, Request::Read(pb::Read {}))
                .await;
        }
        // @relation(SAF-028, scope=line)
        if state.output_on && volt.is_some() {
            let known = output.with_set_thresholds(ratings.as_ref());
            let check =
                |state: &State| limits.check_discharge(state, known.as_ref(), output.stays_on());
            let new = State {
                set_volt: volt,
                ..state.clone()
            };
            // It may already have been too low when DenLab connected. Then a
            // higher one is better, although it may still be too low.
            let is_higher = volt
                .zip(state.set_volt)
                .is_some_and(|(new, old)| new * old >= 0.0 && above(new.abs(), old.abs()));
            if check(state).is_ok() || !is_higher {
                check(&new).map_err(rejected)?;
            }
        }
        let (old_volt, old_ampere) = highest(state, ratings.as_ref());
        let (new_volt, new_ampere) = (volt.or(old_volt), ampere.or(old_ampere));
        // The value that is not changed may already be above its limit. That
        // must not prevent lowering the other one.
        // A fixed one stays the same, so it does not matter if it is unknown.
        let or = |fixed: bool| if fixed { 1.0 } else { f64::NAN };
        let power = |volt: Option<f64>, ampere: Option<f64>| {
            volt.unwrap_or(or(fixed_volt)).abs() * ampere.unwrap_or(or(fixed_ampere))
        };
        // A test sets one value after the other while the output is off. The old
        // other one does not matter then: switching on checks both again.
        let matters = user == User::Client || state.output_on;
        let old_power = power(old_volt, old_ampere);
        // An unknown power may have been lower.
        let rises = old_power.is_nan() || above(power(new_volt, new_ampere), old_power);
        // The power that an output absorbs does not depend on the set voltage.
        let absorbs_more = limits.absorbs
            && ampere.is_some_and(|new| old_ampere.is_none_or(|old| above(new, old)));
        if matters && absorbs_more {
            if let Some(limit) = limits.power {
                limits
                    .check_absorbed(new_ampere, limit, ratings.as_ref())
                    .map_err(rejected)?;
            }
        }
        if matters && rises {
            limits
                .check_power(new_volt, new_ampere, ratings.as_ref())
                .map_err(rejected)?;
            if let (Some(ratings), Some(volt), Some(ampere)) = (&ratings, new_volt, new_ampere) {
                ratings.check_power(volt, ampere).map_err(rejected)?;
            }
            // Lowering one value is possible, also if the other one is unknown.
            let rises = |new: Option<f64>, old: Option<f64>| match (new, old) {
                (Some(new), Some(old)) => above(new.abs(), old.abs()),
                (new, _) => new.is_some(),
            };
            let rises = rises(new_volt, old_volt) || rises(new_ampere, old_ampere);
            if state.output_on && rises {
                let new = State {
                    set_volt: new_volt,
                    set_ampere: new_ampere,
                    ..state.clone()
                };
                instrument
                    .check_total(&states, &[], Some((output, &new)))
                    .map_err(rejected)?;
            }
        }
        let set = Request::Set(pb::Set {
            volt,
            ampere,
            output: output.output.clone(),
            held: None,
        });
        self.command_to(target, &token, set).await
    }

    /// Sets a current that the output holds, and the voltages that it does not leave.
    ///
    /// @relation(INS-023, SAF-001, SAF-027, scope=function)
    pub async fn hold(&self, name: &str, wanted: Hold) -> Result<InstrumentView> {
        let target = self.target_of(name, Class::SourceMeasureUnit)?;
        let Target { instrument, output } = target;
        let limits = &output.limits;
        // The set values of the instrument may be inaccurate, but not the wanted one.
        limits.check(wanted.lowest_volt, None).map_err(rejected)?;
        let _command = instrument.commands.lock().await;
        self.may_change(output, User::Client)?;
        let token = self.ready(instrument).await?;
        // Now that it is connected, these are the ratings of the instrument.
        let ratings = output.view().ratings;
        held::check_possible(ratings.as_ref()).map_err(rejected)?;
        let states = self.current(instrument, &token).await?;
        let state = states.iter().find(|state| state.output == output.output);
        let state = state.ok_or_else(|| not_carried_out("the instrument cannot be read"))?;
        let state = &state.state;
        if state.output_on && state.held.is_none() {
            return Err(rejected(CHANGE_WHILE_OFF));
        }
        let held = wanted
            .after(state.held.filter(|_| state.output_on))
            .map_err(rejected)?;
        let work = async {
            let new = State {
                held: Some(held),
                set_volt: None,
                set_ampere: None,
                ..state.clone()
            };
            limits.check_on(&new, ratings.as_ref()).map_err(rejected)?;
            let mut ratings_of_it = ratings.iter();
            ratings_of_it
                .try_for_each(|ratings| ratings.check_held(&held))
                .map_err(rejected)?;
            if state.output_on {
                let known = output.with_set_thresholds(ratings.as_ref());
                limits
                    .check_discharge(&new, known.as_ref(), output.stays_on())
                    .map_err(rejected)?;
                instrument
                    .check_total(&states, &[], Some((output, &new)))
                    .map_err(rejected)?;
            }
            let set = Request::Set(pb::Set {
                output: output.output.clone(),
                held: Some(held.into()),
                ..Default::default()
            });
            self.command_to(target, &token, set).await
        };
        self.recorded(output, Action::Hold, held, work).await
    }

    /// Sets the signal of a function generator, if it is within the limits.
    ///
    /// @relation(SAF-001, INS-016, INS-029, INS-031, scope=function)
    pub async fn generate(&self, name: &str, wanted: &Generate) -> Result<InstrumentView> {
        let target = self.target_of(name, Class::FunctionGenerator)?;
        let work = self.set_signal(target, User::Client, wanted);
        self.recorded(target.output, Action::Generate, wanted, work)
            .await
    }

    /// Like `generate`, for the test that uses the instrument.
    pub(crate) async fn generate_for_test(
        &self,
        name: &str,
        wanted: &Generate,
    ) -> Result<InstrumentView> {
        let target = self.target_of(name, Class::FunctionGenerator)?;
        let work = self.set_signal(target, User::Test, wanted);
        self.recorded(target.output, Action::Generate, wanted, work)
            .await
    }

    /// Whether the instrument with this output can generate a signal, as far as
    /// its ratings are known.
    ///
    /// @relation(INS-019, scope=function)
    pub(crate) fn check_signal(
        &self,
        name: &str,
        signal: &Signal,
    ) -> std::result::Result<(), String> {
        let output = self.used(name).output;
        self.unloaded(output, signal).map(|_| ())
    }

    /// What the instrument has to generate for a signal with the load that the
    /// setup states.
    fn unloaded(&self, output: &Output, signal: &Signal) -> std::result::Result<Signal, String> {
        let ratings = output.view().ratings;
        let unloaded = signal.scaled(1.0 / output.share(ratings.as_ref())?);
        if let Some(ratings) = ratings.and_then(|ratings| ratings.signals) {
            ratings.check(&unloaded)?;
        }
        Ok(unloaded)
    }

    /// The signal that a function generator has with another load than the one
    /// that the setup states. `None`: nothing is connected.
    ///
    /// @relation(INS-031, TST-011, scope=function)
    pub(crate) fn with_load(
        &self,
        name: &str,
        signal: &Signal,
        load_ohm: Option<f64>,
    ) -> std::result::Result<Signal, String> {
        let output = self.used(name).output;
        let ratings = output.view().ratings;
        let share = output.share(ratings.as_ref())?;
        let signals = ratings.and_then(|ratings| ratings.signals);
        let signals = signals.unwrap_or_default();
        // Without a known impedance, the load changes nothing.
        let loaded = signals.share(load_ohm.map(Ohm)).unwrap_or(1.0);
        Ok(signal.scaled(loaded / share))
    }

    async fn set_signal(
        &self,
        target: Target<'_>,
        user: User,
        wanted: &Generate,
    ) -> Result<InstrumentView> {
        wanted.check().map_err(rejected)?;
        let Target { instrument, output } = target;
        let signal = wanted.signal();
        signal.check(&output.limits).map_err(rejected)?;
        let _command = instrument.commands.lock().await;
        self.may_change(output, user)?;
        let token = self.ready(instrument).await?;
        // Now that it is connected, the ratings are those of the instrument.
        let unloaded = self.unloaded(output, &signal).map_err(rejected)?;
        let states = self.current(instrument, &token).await?;
        let state = states.iter().find(|state| state.output == output.output);
        let state = state.ok_or_else(|| not_carried_out("the instrument cannot be read"))?;
        if let Some(seen) = wanted.based_on {
            let now = state.state.signal;
            if !now.is_some_and(|now| now.is_like(&seen)) {
                return Err(rejected(
                    "the signal has changed in the meantime, so nothing was set. Check it and \
                     try again",
                ));
            }
        }
        let old = state.state.signal.and_then(|signal| signal.extreme());
        let rises = old.is_none_or(|old| {
            let new = signal.extreme().map_or(f64::NAN, f64::abs);
            above(new, old.abs())
        });
        if state.state.output_on && rises {
            let new = State {
                signal: Some(signal),
                ..state.state.clone()
            };
            instrument
                .check_total(&states, &[], Some((output, &new)))
                .map_err(rejected)?;
        }
        let generate = Request::Generate(pb::Generate {
            signal: Some(unloaded.into()),
            samples: wanted.samples.clone(),
            output: output.output.clone(),
        });
        self.command_to(target, &token, generate).await
    }

    async fn current(&self, instrument: &Instrument, token: &str) -> Result<Vec<Measured>> {
        let states = self.read(instrument, token).await;
        states
            .map_err(not_carried_out)?
            .ok_or_else(|| not_carried_out("the instrument cannot be read"))
    }

    /// Switches on, if the set values on the instrument are within the limits.
    ///
    /// @relation(SAF-001, SAF-003, INS-016, INS-019, scope=function)
    pub async fn switch_on(&self, name: &str) -> Result<InstrumentView> {
        let target = self.target(name)?;
        let switched_off = target.instrument.switched_off();
        if target.instrument.greeting().is_none() {
            // Otherwise, nobody knows which outputs switch together.
            self.settle(target.output).await;
        }
        self.switch_on_recorded(target, User::Client, &switched_off)
            .await
    }

    /// Records it for all outputs that are switched on.
    async fn switch_on_recorded(
        &self,
        target: Target<'_>,
        user: User,
        switched_off: &[u64],
    ) -> Result<InstrumentView> {
        let (outputs, _) = target.instrument.together(target.output);
        let names: Vec<_> = outputs.iter().map(|output| &output.name[..]).collect();
        let numbers = self.recorder.begin_all(&names, Action::On, (None, None));
        let result = self.switch_on_now(target, user, switched_off).await;
        for number in numbers {
            let error = result.as_ref().err().map(|e| e.message.clone());
            self.recorder.end(number, error);
        }
        result
    }

    /// Like `switch_on`, for the test that uses the instrument. The output
    /// stays off if it was switched off since `switched_off` was read.
    pub(crate) async fn switch_on_for_test(
        &self,
        name: &str,
        switched_off: &[u64],
    ) -> Result<InstrumentView> {
        self.switch_on_recorded(self.target(name)?, User::Test, switched_off)
            .await
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// How often each output of the instrument was switched off that has the
    /// output with this address.
    pub(crate) fn switched_off(&self, name: &str) -> Vec<u64> {
        self.used(name).instrument.switched_off()
    }

    /// What is known now, without waiting.
    pub(crate) fn view_of(&self, name: &str) -> InstrumentView {
        self.used(name).output.view()
    }

    /// The trigger between two outputs or oscilloscopes that is connected inside
    /// their instrument.
    ///
    /// @relation(SYN-001, SYN-007, scope=function)
    pub(crate) fn trigger_between(&self, from: &str, to: &str) -> Option<pb::TriggerConnection> {
        let (from, to) = (self.used(from), self.used(to));
        if from.instrument.name != to.instrument.name {
            return None;
        }
        let greeting = from.instrument.greeting.lock().unwrap();
        let mut triggers = greeting.as_ref()?.triggers.iter();
        let is_between = |trigger: &&pb::TriggerConnection| {
            trigger.from == from.output.output
                && (trigger.to == to.output.output || trigger.to == to.output.function)
        };
        triggers.find(is_between).cloned()
    }

    /// The measurements of an instrument from now on.
    pub(crate) fn measurements(&self, name: &str) -> broadcast::Receiver<State> {
        self.used(name).output.measured.subscribe()
    }

    /// An output or an oscilloscope that a test uses, so it is in the setup.
    fn used(&self, name: &str) -> Target<'_> {
        let target = self.target(name).or_else(|_| self.oscilloscope(name));
        target.expect("the test was checked")
    }

    /// Time on the clock of the measurements.
    pub(crate) fn now_ns(&self) -> u64 {
        self.clock.now()
    }

    /// What is connected to a simulated instrument from now on.
    ///
    /// @relation(TST-016, scope=function)
    pub(crate) async fn simulate(&self, name: &str, load_ohm: Option<f64>) -> Result<()> {
        let target = self.target(name)?;
        let _command = target.instrument.commands.lock().await;
        let token = self.ready(target.instrument).await?;
        let output = target.output.output.clone();
        let simulate = Request::Simulate(pb::Simulate {
            load_ohm,
            output,
            inputs: None,
        });
        self.command_to(target, &token, simulate).await?;
        Ok(())
    }

    /// What the channels of a simulated oscilloscope see from now on. Without any,
    /// it has its own signals again.
    async fn simulate_inputs(&self, target: Target<'_>, inputs: &ScopeInputs) -> Result<()> {
        let input = |input: &ScopeInput| pb::SimulatedInput {
            channel: input.channel,
            signal: Some(input.signal.into()),
            start_second: input.start,
        };
        let inputs = pb::SimulatedInputs {
            channels: inputs.channels.iter().map(input).collect(),
            triggered: inputs.triggered,
        };
        let _command = target.instrument.commands.lock().await;
        let token = self.ready(target.instrument).await?;
        let simulate = Request::Simulate(pb::Simulate {
            inputs: Some(inputs),
            ..Default::default()
        });
        self.command_to(target, &token, simulate).await?;
        Ok(())
    }

    /// Gives a simulated oscilloscope its own signals again. If it still waits for
    /// a trigger, for example after a test was stopped, that happens afterwards.
    pub(crate) async fn simulate_own_inputs(self: &Arc<Self>, name: &str) -> Result<()> {
        let (service, name) = (self.clone(), name.to_string());
        let simulated = tokio::spawn(async move {
            let target = service.oscilloscope(&name)?;
            let _capture = target.instrument.capturing.lock().await;
            service
                .simulate_inputs(target, &ScopeInputs::default())
                .await
        });
        match timeout(ANSWER_TIMEOUT, simulated).await {
            Ok(simulated) => simulated.map_err(|e| not_carried_out(e.to_string()))?,
            Err(_) => Ok(()),
        }
    }

    /// An error if an oscilloscope is not connected.
    pub(crate) async fn is_ready(&self, name: &str) -> Result<()> {
        self.ready(self.oscilloscope(name)?.instrument)
            .await
            .map(|_| ())
    }

    /// Switches off one output for a test, without aborting the test.
    pub(crate) async fn switch_off_named(&self, name: &str) -> OffResult {
        let Target { instrument, output } = self.used(name);
        self.switch_off(instrument, Some(output)).await
    }

    /// Switches off all outputs of the instruments that a test uses.
    ///
    /// @relation(TST-008, SAF-016, scope=function)
    pub(crate) async fn switch_off_instruments(&self, names: &[String]) -> Vec<OffResult> {
        let used = names.iter().map(|name| self.used(name).instrument);
        let instruments: BTreeMap<_, _> = used.map(|i| (&i.name, i)).collect();
        let off = instruments.values().map(|i| self.switch_off(i, None));
        futures_util::future::join_all(off).await
    }

    async fn switch_on_now(
        &self,
        target: Target<'_>,
        user: User,
        switched_off: &[u64],
    ) -> Result<InstrumentView> {
        let Target { instrument, output } = target;
        let _command = instrument.commands.lock().await;
        self.may_change(output, user)?;
        let token = self.ready(instrument).await?;
        // @relation(SAF-017, scope=line)
        let (outputs, unnamed) = instrument.together(output);
        for other in &outputs {
            self.may_change(other, user)?;
        }
        if let [other, ..] = &unnamed[..] {
            return Err(rejected(format!(
                "the output stays off: {} only switches together with the output {other}, which \
                 the setup does not name",
                output.name
            )));
        }
        let ratings = output.view().ratings;
        // @relation(SAF-018, scope=line)
        if ratings.as_ref().is_some_and(|ratings| ratings.unswitchable) {
            return Err(cannot_switch(&output.name));
        }
        let states = self.read(instrument, &token).await;
        let states = states.map_err(not_carried_out)?.unwrap_or_default();
        let mut requests = Vec::new();
        for other in &outputs {
            let state = states.iter().find(|state| state.output == other.output);
            let state = state.ok_or_else(|| not_carried_out("the instrument cannot be read"))?;
            let request = other.checked_on(&state.state).map_err(|reason| {
                let which = match other.name == output.name {
                    true => String::new(),
                    false => format!("{}, which switches together with it: ", other.name),
                };
                rejected(format!("the output stays off: {which}{reason}"))
            })?;
            requests.push(request);
        }
        instrument
            .check_total(&states, &outputs, None)
            .map_err(|reason| rejected(format!("the output stays off: {reason}")))?;
        let mut on = requests.remove(0);
        on.together = requests;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let expected = self.expect(&token, id);
        {
            // Nothing can switch off between this check and sending.
            let _switching = instrument.switching.lock().await;
            let now = instrument.switched_off();
            let mut counts = instrument.outputs.iter().zip(now.iter().zip(switched_off));
            let concerned = |own: &Output| outputs.iter().any(|output| output.name == own.name);
            if counts.any(|(own, (now, before))| concerned(own) && now != before) {
                return Err(rejected("the output was switched off in the meantime"));
            }
            let on = Request::SwitchOn(on);
            self.send(&token, id, on).await.map_err(not_carried_out)?;
            for output in &outputs {
                *output.stopped.lock().unwrap() = None;
            }
        }
        // The driver sets the thresholds of each of them.
        let limit = ANSWER_TIMEOUT * outputs.len() as u32;
        let answer = expected.wait(limit).await.map_err(not_carried_out)?;
        // Failed can mean that the thresholds were not set.
        if !matches!(answer.body, Some(Answer::Failed(_))) {
            for output in &outputs {
                output.has_thresholds.store(true, Ordering::SeqCst);
            }
        }
        let mut views = self.views_after(instrument, answer)?;
        let state = |output: &Output| {
            let view = views.iter().find(|view| view.name == output.name);
            view.and_then(|view| view.state.clone())
        };
        let is_on = |output: &&Output| state(output).is_some_and(|state| state.output_on);
        if let Some(failed) = outputs.iter().copied().find(|output| !is_on(output)) {
            let which = match failed.name == output.name {
                true => "the output".to_string(),
                false => format!("{}, which switches together with it", failed.name),
            };
            let mut reason = match state(failed).and_then(|state| state.tripped) {
                Some(tripped) => format!("{tripped} has switched off {which}"),
                None => format!("{which} did not stay on"),
            };
            // Nobody expects an output to be on after "on" has failed.
            if outputs.iter().copied().any(|output| is_on(&output)) {
                let result = self.switch_off(instrument, Some(output)).await;
                reason += &match result.off {
                    true => ", so all of them were switched off".to_string(),
                    false => format!("; switching off the others: {}", result.detail),
                };
            }
            return Err(not_carried_out(reason));
        }
        views.retain(|view| view.name == output.name);
        Ok(views.remove(0))
    }

    /// Switches off the output or the function with this address, or the whole
    /// instrument with this name.
    ///
    /// @relation(INS-017, INS-028, SAF-016, scope=function)
    pub async fn switch_off_one(&self, name: &str) -> Result<Views> {
        let mut targets = self.targets(name)?;
        let instrument = targets[0].instrument;
        let whole = name == instrument.name;
        // The setup may only name the oscilloscope of an instrument that also
        // has outputs.
        if !(whole && instrument.has_output()) {
            targets = self.supplies(name)?;
        }
        let unswitchable = instrument.unswitchable();
        let is_one = |target: &Target| unswitchable.contains(&target.output.output);
        let stays_on = match whole {
            true => !instrument.is_switchable(),
            false => targets.iter().all(is_one),
        };
        if stays_on {
            return Err(cannot_switch(name));
        }
        let abort = || {
            // @relation(SAF-017, scope=line)
            let is_used = |target: &Target| {
                let (outputs, _) = target.instrument.together(target.output);
                outputs.iter().any(|output| self.player.uses(&output.name))
            };
            if targets.iter().any(is_used) {
                self.player.abort(&format!("{name} was switched off"));
            }
        };
        abort();
        let switchable = targets.iter().filter(|target| !is_one(target));
        let parts = match whole {
            true => vec![None],
            false => Vec::from_iter(switchable.map(|target| Some(target.output))),
        };
        let off = parts
            .into_iter()
            .map(|only| self.switch_off(instrument, only));
        let mut results = futures_util::future::join_all(off).await;
        let function = &targets[0].output.function;
        if !whole && !function.is_empty() && instrument.address(function) == name {
            results.extend(self.switch_off_unnamed(instrument, function).await);
        }
        // A test may have started in the meantime.
        abort();
        match results.into_iter().find(|result| !result.off) {
            None => Ok(Vec::from_iter(targets.iter().map(|t| t.output.view())).into()),
            Some(failed) => Err(not_carried_out(failed.detail)),
        }
    }

    /// Switches off the outputs of a function that the setup does not name. When
    /// in doubt, the whole instrument goes off.
    ///
    /// @relation(INS-028, SAF-016, scope=function)
    async fn switch_off_unnamed(
        &self,
        instrument: &Instrument,
        function: &str,
    ) -> Option<OffResult> {
        let greeting = instrument.greeting()?;
        let unswitchable = instrument.unswitchable();
        let is_named = |name: &String| instrument.outputs.iter().any(|own| own.output == *name);
        let names = greeting.outputs.into_keys().filter(|name| {
            function_of(name) == function && !is_named(name) && !unswitchable.contains(name)
        });
        for name in names {
            let off = async {
                let _switching = instrument.switching.lock().await;
                let output = name.clone();
                let off = Request::SwitchOff(pb::SwitchOff { output });
                let answer = self.request(&instrument.token()?, off, OFF_TIMEOUT).await;
                let states = instrument.states(answer.ok()?).ok()?;
                let own = states.into_iter().find(|state| state.output == name)?;
                Some(!own.state.output_on)
            };
            if off.await != Some(true) {
                return Some(self.switch_off(instrument, None).await);
            }
        }
        None
    }

    /// Unlocks the controls on the whole instrument.
    ///
    /// @relation(INS-012, scope=function)
    pub async fn release(&self, name: &str) -> Result<Views> {
        let targets = self.supplies(name)?;
        let instrument = targets[0].instrument;
        let begin = |output: &Output| {
            let nothing = (None, None);
            self.recorder.begin(&output.name, Action::Release, nothing)
        };
        let numbers: Vec<_> = instrument.supplies().map(begin).collect();
        let work = async {
            let _command = instrument.commands.lock().await;
            for output in &instrument.outputs {
                self.may_change(output, User::Client)?;
            }
            self.command_to_all(&targets, Request::Release(pb::Release {}))
                .await
        };
        let result = work.await;
        for number in numbers {
            let error = result.as_ref().err().map(|e| e.message.clone());
            self.recorder.end(number, error);
        }
        result
    }
}

fn cannot_switch(name: &str) -> Error {
    rejected(format!(
        "DenLab cannot switch the output of {name}, which may always be on"
    ))
}

fn may_be_on(instrument: &Instrument, error: &str) -> String {
    match instrument.is_single() {
        true => format!("the output may still be on: {error}"),
        false => format!("the outputs may still be on: {error}"),
    }
}

/// Who sends a command.
#[derive(Clone, Copy, PartialEq)]
enum User {
    Client,
    Test,
}

enum ConnectError {
    Rejected(String),
    Failed(String),
}

impl From<String> for ConnectError {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

/// An answer that is awaited. Dropping it forgets the answer.
struct Expected<'a> {
    service: &'a Service,
    key: (String, u64),
    receiver: oneshot::Receiver<pb::ToService>,
}

impl Expected<'_> {
    async fn wait(mut self, limit: Duration) -> std::result::Result<pb::ToService, String> {
        match timeout(limit, &mut self.receiver).await {
            Ok(Ok(message)) => Ok(message),
            _ => Err("the driver does not answer".into()),
        }
    }
}

impl Drop for Expected<'_> {
    fn drop(&mut self) {
        self.service.waiting.lock().unwrap().remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits {
            voltage: Volt(12.0),
            negative_voltage: None,
            current: Some(Ampere(1.0)),
            current_in: Some(Ampere(1.0)),
            power: Some(Watt(6.0)),
            absorbs: false,
            lowest_voltage: None,
            allow: Vec::new(),
        }
    }

    /// @relation(SAF-025, scope=function)
    #[test]
    fn limits_apply_to_both_signs() {
        let both = Limits {
            negative_voltage: Some(Volt(5.0)),
            current_in: Some(Ampere(0.5)),
            ..limits()
        };
        for (limits, volt, ampere, reason) in [
            (&both, Some(-5.0), Some(0.5), ""),
            (&both, Some(-5.1), None, "-5.1 V is below the limit of -5 V"),
            (&both, None, Some(0.6), "above the limit of 0.5 A into +"),
            (&limits(), Some(-0.1), None, "states no limit"),
        ] {
            match limits.check(volt, ampere) {
                Ok(()) => assert_eq!(reason, ""),
                Err(error) => assert!(!reason.is_empty() && error.contains(reason), "{error}"),
            }
        }
        // The power counts in every quadrant.
        let wide = Limits {
            negative_voltage: Some(Volt(12.0)),
            ..limits()
        };
        assert!(wide.check(Some(-12.0), Some(0.6)).is_err());
        // An instrument could report a set current with the wrong sign.
        assert!(both.check(None, Some(-0.4)).is_err());

        let warned = |limits: &Limits, volt: f64, ampere: f64| {
            let state = pb::PowerSupplyState {
                output_on: true,
                volt,
                ampere,
                ..Default::default()
            };
            let warnings = limits.warnings(&State::of(&state, 0, None), None);
            warnings.join(";")
        };
        assert_eq!(warned(&both, -5.0, -0.5), "");
        assert!(warned(&both, -5.1, 0.0).contains("its voltage is above"));
        assert!(warned(&both, 1.0, -0.6).contains("its current is above"));
        assert_eq!(warned(&both, 1.0, 0.6), "");
        assert_eq!(warned(&limits(), -0.05, 0.0), "", "only inaccurate");
        assert!(warned(&limits(), -0.2, 0.0).contains("its voltage is above"));
        assert!(warned(&wide, 10.0, -0.7).contains("its power is above"));
    }

    /// @relation(SAF-025, scope=function)
    #[test]
    fn absorbed_power_does_not_depend_on_the_set_voltage() {
        let state = pb::PowerSupplyState {
            set_volt: 1.0,
            set_ampere: 1.0,
            ..Default::default()
        };
        let state = State::of(&state, 0, None);
        let unit = Limits {
            absorbs: true,
            lowest_voltage: None,
            allow: Vec::new(),
            ..limits()
        };
        // A source could bring the output up to 12 V.
        let error = unit.check_on(&state, None).unwrap_err();
        assert!(error.contains("can absorb 12 W with 1 A"), "{error}");
        let opp = Ratings {
            has_opp: true,
            ..Default::default()
        };
        assert_eq!(unit.check_on(&state, Some(&opp)), Ok(()));
        assert_eq!(limits().check_on(&state, None), Ok(()));
    }

    /// @relation(ARCH-012, INS-022, scope=function)
    #[test]
    fn only_a_source_measure_unit_states_both_directions() {
        let negative = pb::Ratings {
            min_volt: Some(-1.0),
            ..Default::default()
        };
        let absorbing = pb::Ratings {
            max_ampere_in: Some(1.0),
            ..Default::default()
        };
        for ratings in [negative, absorbing] {
            for (class, accepted) in [("PowerSupply", false), ("SourceMeasureUnit", true)] {
                let hello = pb::Hello {
                    protocol_version: 1,
                    instrument_class: class.into(),
                    ratings: Some(ratings.clone()),
                    ..Default::default()
                };
                let error = stated_outputs(&hello).err().unwrap_or_default();
                assert_eq!(error.is_empty(), accepted, "{class}: {error}");
                assert!(accepted || error.contains("which only a SourceMeasureUnit can have"));
            }
        }
    }

    /// @relation(INS-021, scope=function)
    #[test]
    fn coupled_output_without_a_state_is_named_too() {
        let state = pb::PowerSupplyState {
            output_on: true,
            ..Default::default()
        };
        let states = [Measured {
            output: "ch1".into(),
            state: State::of(&state, 0, None),
            coupled_with: vec!["ch2".into()],
        }];
        let warning = coupled_warning(&states, "ch1").unwrap();
        assert!(warning.contains("with ch2 on the instrument while ch1 is on"));
        assert!(coupled_warning(&states, "ch3").is_none());
    }

    /// The answer to SwitchOn comes after a newer measurement.
    ///
    /// @relation(SAF-019, scope=function)
    #[test]
    fn late_answer_to_switching_on_ends_the_warning_about_the_thresholds() {
        let text = "instruments:\n  supply:\n    class: PowerSupply\n    driver: simulated\n    \
                    limits: {voltage: 5 V, current: 1 A}\nconnections: {}\n";
        let setup = setup::Setup::parse(text).unwrap();
        let config = &setup.instruments["supply"];
        let output = output("supply", &setup.outputs["supply"], &config.driver);
        let mut view = output.view();
        view.connection = Connection::Connected;
        view.ratings = Some(Ratings {
            max_ampere: Some(3.0),
            fixed_ampere: true,
            has_ocp: true,
            ..Default::default()
        });
        let state = |time_ns, set_volt| {
            let state = pb::PowerSupplyState {
                output_on: true,
                set_volt,
                ..Default::default()
            };
            State::of(&state, time_ns, view.ratings.as_ref())
        };
        // The old one would be above the limit of 5 V.
        let (old, new) = (state(1, 6.0), state(2, 5.0));
        assert!(output.keep(&mut view, &new, &["other".into()]));
        assert_eq!(view.warnings.len(), 2, "{:?}", view.warnings);
        output.has_thresholds.store(true, Ordering::SeqCst);
        assert!(!output.keep(&mut view, &old, &[]));
        assert_eq!(view.warnings, ["other"]);
        assert_eq!(view.state.unwrap().time_ns, 2);
    }

    /// @relation(SAF-001, scope=function)
    #[test]
    fn limits_apply_to_voltage_current_and_power() {
        let check = |volt, ampere| limits().check(volt, ampere);
        assert_eq!(check(Some(12.0), Some(0.5)), Ok(()));
        assert_eq!(check(None, Some(f64::from(1.0_f32))), Ok(()));
        for (volt, ampere, reason) in [
            (Some(12.001), None, "12.001 V is above the limit of 12 V"),
            (None, Some(1.001), "1.001 A is above the limit of 1 A"),
            (Some(12.0), Some(0.6), "above the limit of 6 W"),
        ] {
            let error = check(volt, ampere).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        assert!(Limits::default().check(Some(60.1), None).is_err());
        assert!(Limits::default().check(Some(f64::NAN), None).is_err());
    }

    /// @relation(SAF-014, scope=function)
    #[test]
    fn warning_only_for_an_output_that_is_on() {
        let mut state = State::new(
            &pb::PowerSupplyState {
                output_on: true,
                set_volt: 12.0,
                set_ampere: 1.0,
                volt: 12.05,
                ampere: 0.45,
                ..Default::default()
            },
            0,
        );
        assert!(limits().warnings(&state, None).is_empty());
        state.set_volt = Some(13.0);
        assert_eq!(limits().warnings(&state, None).len(), 1);
        state.output_on = false;
        assert!(limits().warnings(&state, None).is_empty());
    }

    fn fixed() -> Ratings {
        Ratings {
            max_volt: Some(5.0),
            fixed_volt: true,
            fixed_ampere: true,
            unmeasured_volt: true,
            unmeasured_ampere: true,
            volts: vec![3.3, 5.0],
            ..Default::default()
        }
    }

    /// @relation(SAF-019, scope=function)
    #[test]
    fn what_nobody_can_keep_within_the_limit_counts_as_its_highest_value() {
        // The instrument tells neither what is selected nor what it measures.
        let unknown = pb::PowerSupplyState {
            output_on: true,
            set_volt: f64::NAN,
            set_ampere: f64::NAN,
            ..Default::default()
        };
        let check = |volt, ampere: Option<f64>, watt: Option<f64>, ratings: Ratings| {
            let limits = Limits {
                voltage: Volt(volt),
                negative_voltage: None,
                current: ampere.map(Ampere),
                current_in: ampere.map(Ampere),
                power: watt.map(Watt),
                absorbs: false,
                lowest_voltage: None,
                allow: Vec::new(),
            };
            let state = State::of(&unknown, 0, Some(&ratings));
            let problem = limits.check_on(&state, Some(&ratings)).err();
            // An output that is already on has the same problem.
            let warnings = limits.warnings(&state, Some(&ratings));
            assert_eq!(warnings.is_empty(), problem.is_none(), "{warnings:?}");
            problem.unwrap_or_default()
        };
        let known = |max_ampere, max_watt| Ratings {
            max_ampere: Some(max_ampere),
            max_watt,
            ..fixed()
        };
        let limited = || Ratings {
            limits_power: true,
            ..known(3.0, Some(12.0))
        };
        let ocp = || Ratings {
            has_ocp: true,
            ..fixed()
        };
        let opp = || Ratings {
            has_opp: true,
            ..fixed()
        };
        for (volt, ampere, watt, ratings, reason) in [
            (5.0, None, None, fixed(), ""),
            (4.0, None, None, fixed(), "5 V is above the limit of 4 V"),
            (5.0, Some(3.0), None, fixed(), "current is unknown"),
            (5.0, Some(3.0), None, known(3.0, None), ""),
            (
                5.0,
                Some(2.0),
                None,
                known(3.0, None),
                "above the limit of 2 A",
            ),
            (5.0, Some(2.0), None, ocp(), ""),
            (5.0, None, Some(15.0), fixed(), "power is unknown"),
            (5.0, None, Some(15.0), known(3.0, None), ""),
            (5.0, None, Some(14.0), known(3.0, None), "15 W"),
            (5.0, None, Some(14.0), known(3.0, Some(12.0)), "15 W"),
            (5.0, None, Some(14.0), limited(), ""),
            (5.0, None, Some(1.0), opp(), ""),
            (5.0, Some(2.0), Some(10.0), ocp(), ""),
            (5.0, Some(2.0), Some(9.0), ocp(), "10 W"),
        ] {
            let problem = check(volt, ampere, watt, ratings);
            assert!(problem.contains(reason), "{problem} instead of {reason}");
            assert_eq!(problem.is_empty(), reason.is_empty(), "{problem}");
        }
    }

    /// Only a driver that has said so before may leave out a value.
    #[test]
    fn missing_values_are_not_trusted() {
        let missing = pb::PowerSupplyState {
            output_on: true,
            set_volt: 5.0,
            set_ampere: f64::NAN,
            volt: f64::NAN,
            ampere: 0.1,
            ..Default::default()
        };
        let state = State::of(&missing, 0, None);
        assert!(limits().check_on(&state, None).is_err());
        assert_eq!(limits().warnings(&state, None).len(), 3);
        // Neither does 0 A for a fixed current mean that there is none.
        let ratings = Ratings {
            max_ampere: Some(3.0),
            ..fixed()
        };
        let state = State::of(&pb::PowerSupplyState::default(), 0, Some(&ratings));
        assert_eq!((state.set_volt, state.set_ampere), (None, Some(3.0)));
        // 0 V of an output that is not measured is not a measurement.
        let state = State::of(&pb::PowerSupplyState::default(), 0, Some(&fixed()));
        assert_eq!((state.volt, state.ampere, state.watt), (None, None, None));
    }

    /// @relation(ARCH-012, INS-028, scope=function)
    #[test]
    fn outputs_must_belong_to_a_function_with_outputs() {
        let stated = |version, functions: &[(&str, &str)], outputs: &[&str]| {
            let functions = functions.iter().map(|(name, class)| pb::Function {
                name: name.to_string(),
                instrument_class: class.to_string(),
            });
            let outputs = outputs.iter().map(|name| pb::Output {
                name: name.to_string(),
                ratings: None,
            });
            let hello = pb::Hello {
                protocol_version: version,
                functions: functions.collect(),
                outputs: outputs.collect(),
                ..Default::default()
            };
            stated_functions(&hello).and(stated_outputs(&hello))
        };
        let (supply, scope) = (("supply", "PowerSupply"), ("scope", "Oscilloscope"));
        let now = pb::VERSION_FUNCTIONS;
        for right in [&["supply"][..], &["supply.ch1"], &["supply.a", "supply.b"]] {
            assert!(stated(now, &[supply, scope], right).is_ok(), "{right:?}");
        }
        assert!(stated(now, &[scope], &[]).is_ok());
        // An older service would not know it.
        assert!(stated(pb::VERSION_TOGETHER, &[supply], &["supply"]).is_err());
        assert!(stated(now, &[], &["supply"]).is_err());
        // Nobody would know how to switch it off.
        assert!(stated(now, &[("lamp", "Lamp")], &[]).is_err());
        assert!(stated(now, &[supply, supply], &["supply"]).is_err());
        assert!(stated(now, &[("a.b", "PowerSupply")], &["a.b"]).is_err());
        for wrong in [
            &[][..],
            &["ch1"],
            &["supply", "supply.ch1"],
            &["supply.ch1.x"],
            &["supply", "scope"],
            &["supply", "scope.a"],
            &["supply", "supply"],
            &["supply", ""],
        ] {
            assert!(stated(now, &[supply, scope], wrong).is_err(), "{wrong:?}");
        }
    }

    /// @relation(ARCH-012, SAF-017, scope=function)
    #[test]
    fn outputs_that_switch_together_must_all_say_so() {
        let stated = |version, outputs: &[(&str, &[&str], bool)]| {
            let outputs = outputs
                .iter()
                .map(|(name, others, unswitchable)| pb::Output {
                    name: name.to_string(),
                    ratings: Some(pb::Ratings {
                        switched_with: others.iter().map(|other| other.to_string()).collect(),
                        unswitchable: *unswitchable,
                        ..Default::default()
                    }),
                });
            stated_outputs(&pb::Hello {
                protocol_version: version,
                outputs: outputs.collect(),
                ..Default::default()
            })
            .map(|_| ())
        };
        let pair = [("a", &["b"][..], false), ("b", &["a"], false)];
        assert_eq!(stated(pb::VERSION_TOGETHER, &pair), Ok(()));
        // An older service would not know it.
        assert!(stated(pb::VERSION_SWITCHING, &pair).is_err());
        for wrong in [
            &[("a", &["b"][..], false), ("b", &[], false)][..],
            &[("a", &["a"], false)],
            &[("a", &["c"], false)],
            &[("a", &["b"], true), ("b", &["a"], false)],
            &[
                ("a", &["b"], false),
                ("b", &["a", "c"], false),
                ("c", &["b"], false),
            ],
        ] {
            assert!(stated(pb::VERSION_TOGETHER, wrong).is_err(), "{wrong:?}");
        }
    }
}
