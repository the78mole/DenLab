//! Runs tests in the service. So they see the same instruments as the command
//! line and the web UI, and end safely if a client goes away.
//!
//! @relation(TST-006, scope=file)

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::future::{join_all, try_join_all};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast::{error::TryRecvError, Receiver};
use tokio::sync::watch;
use tokio::time::{sleep_until, timeout};

use crate::driver::Values;
use crate::ratings::{same, Ratings};
use crate::recording::rfc3339;
use crate::service::{not_carried_out, rejected, Connection, Error, OffResult, Service, State};
use crate::test_file::{self, Expected, Models, Must, Range, Settings, Signal, Step, Test};
use crate::units::{Ampere, Volt};

/// Time between two set values of a ramp and between two looks at the
/// instruments.
const TICK: Duration = Duration::from_millis(100);
/// How long stopping a test waits for its last command and for switching off.
const END_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    Running,
    /// All steps have run. [`Verdict`] says what was measured.
    Completed,
    Aborted,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Passed,
    Failed,
    /// Nothing was expected, or it could not be evaluated.
    #[default]
    NotEvaluated,
}

/// Where the measurements of a step come from.
///
/// @relation(TST-015, scope=class)
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Simulated instruments, but no model of the device under test.
    DryRun,
    /// Simulated instruments and a model of the device under test.
    Simulation,
    /// Real instruments.
    Real,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Quantity {
    Voltage,
    Current,
}

/// An expected value and what was measured. Values in volts and amperes, times
/// in seconds since the beginning of the step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Number of the step, from 1.
    pub step: usize,
    #[serde(default)]
    pub step_name: String,
    pub mode: Mode,
    pub signal: String,
    pub instrument: String,
    pub quantity: Quantity,
    pub from: f64,
    pub to: f64,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// `null` without a measurement.
    pub lowest: Option<f64>,
    pub highest: Option<f64>,
    /// Number of measurements between `from` and `to`.
    pub measurements: usize,
    pub verdict: Verdict,
}

impl Check {
    fn show(&self, value: f64) -> String {
        match self.quantity {
            Quantity::Voltage => Volt(value).to_string(),
            Quantity::Current => Ampere(value).to_string(),
        }
    }

    /// The limits in words.
    pub fn expected(&self) -> String {
        match (self.min, self.max) {
            (Some(min), Some(max)) => format!("{} to {}", self.show(min), self.show(max)),
            (Some(min), None) => format!("at least {}", self.show(min)),
            (None, Some(max)) => format!("at most {}", self.show(max)),
            (None, None) => "nothing".into(),
        }
    }

    /// The lowest and the highest measured value.
    pub fn measured(&self) -> String {
        match (self.lowest, self.highest) {
            (Some(lowest), Some(highest)) => {
                let (lowest, highest) = (self.show(lowest), self.show(highest));
                match lowest == highest {
                    true => lowest,
                    false => format!("{lowest} to {highest}"),
                }
            }
            _ => "nothing".into(),
        }
    }

    fn evaluated(mut self, values: impl Iterator<Item = f64>) -> Self {
        let check = &mut self;
        // A value that is not a number is not good.
        let mut good = true;
        for value in values {
            check.measurements += 1;
            check.lowest = Some(check.lowest.map_or(value, |lowest| lowest.min(value)));
            check.highest = Some(check.highest.map_or(value, |highest| highest.max(value)));
            good &= check.min.is_none_or(|min| value >= min);
            // A source measure unit can have a negative voltage or current, which must
            // not pass as a low one. The range itself is never negative.
            good &= check.max.is_none_or(|max| value.abs() <= max);
        }
        check.verdict = match check.mode {
            Mode::DryRun => Verdict::NotEvaluated,
            // Without a measurement, nobody knows.
            _ if good && check.measurements > 0 => Verdict::Passed,
            _ => Verdict::Failed,
        };
        self
    }
}

/// What a step has shown with one of its other models.
///
/// @relation(TST-013, scope=class)
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VariantResult {
    /// Number of the step, from 1.
    pub step: usize,
    pub step_name: String,
    pub name: String,
    pub must: Must,
    /// Passed if the step does with this model what it must. So that is also
    /// the case if it must fail and a check has failed. Without a measurement,
    /// nobody knows whether the fault was found, so that is never good.
    pub verdict: Verdict,
    pub checks: Vec<Check>,
}

impl VariantResult {
    fn evaluated(mut self) -> Self {
        let is = |verdict| move |check: &Check| check.verdict == verdict;
        let found = if self.checks.iter().any(is(Verdict::Failed)) {
            Some(Must::Fail)
        } else if !self.checks.is_empty() && self.checks.iter().all(is(Verdict::Passed)) {
            Some(Must::Pass)
        } else {
            None
        };
        self.verdict = match found {
            _ if self.unmeasured() => Verdict::Failed,
            Some(found) if found == self.must => Verdict::Passed,
            Some(_) => Verdict::Failed,
            None => Verdict::NotEvaluated,
        };
        self
    }

    fn unmeasured(&self) -> bool {
        self.checks.iter().any(|check| check.measurements == 0)
    }

    /// What was wrong with the step or the model, in words.
    pub fn result(&self) -> &'static str {
        match (self.verdict, self.must) {
            (Verdict::Passed, Must::Fail) => "it fails, as it must",
            (Verdict::Passed, Must::Pass) => "it passes, as it must",
            (Verdict::Failed, _) if self.unmeasured() => "a measurement is missing",
            (Verdict::Failed, Must::Fail) => "it passes, but it must fail",
            (Verdict::Failed, Must::Pass) => "it fails, but it must pass",
            (Verdict::NotEvaluated, _) => "not evaluated",
        }
    }
}

/// The test that is running, or the last one.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TestRun {
    /// Counts the tests since the service was started.
    pub id: u64,
    pub name: String,
    pub progress: Progress,
    /// Number of the step, from 1.
    pub step: usize,
    pub steps: usize,
    pub step_name: String,
    /// The other model with which the step is running.
    #[serde(default)]
    pub variant: Option<String>,
    /// Longest time in seconds by which a change was started too late.
    pub delay: f64,
    /// Why the test was aborted.
    pub error: Option<String>,
    /// Whether all outputs of the test were switched off at its end. `null`
    /// while it is running, or if it has not started and switched nothing.
    pub outputs_off: Option<bool>,
    /// A service that is still running may be older than the command line and
    /// evaluate nothing.
    #[serde(default)]
    pub verdict: Verdict,
    /// Beginning and end in UTC, as in RFC 3339.
    #[serde(default)]
    pub started: String,
    #[serde(default)]
    pub ended: Option<String>,
    /// Results of the steps that are over.
    #[serde(default)]
    pub checks: Vec<Check>,
    #[serde(default)]
    pub variants: Vec<VariantResult>,
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Passed => "Passed",
            Self::Failed => "Failed",
            Self::NotEvaluated => "Not evaluated",
        })
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::DryRun => "dry run without a model",
            Self::Simulation => "simulation",
            Self::Real => "real instrument",
        })
    }
}

impl fmt::Display for Quantity {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Voltage => "voltage",
            Self::Current => "current",
        })
    }
}

impl TestRun {
    /// What the test has shown, in a few words.
    pub fn outcome(&self) -> &'static str {
        match (self.progress, self.verdict) {
            (Progress::Running, _) => "Still running",
            (Progress::Aborted, _) => "Aborted",
            (_, Verdict::Passed) => "Passed",
            (_, Verdict::Failed) => "Failed",
            _ if self.checks.is_empty() => "Completed, nothing was expected",
            _ => "Completed, not everything was evaluated",
        }
    }

    /// A test has only passed if everything that it expects was evaluated, and
    /// if its steps do with their other models what they must.
    ///
    /// @relation(TST-012, TST-013, TST-014, scope=function)
    fn verdict(&self) -> Verdict {
        let checks = self.checks.iter().map(|check| check.verdict);
        let mut verdicts = checks.chain(self.variants.iter().map(|variant| variant.verdict));
        if verdicts.clone().any(|verdict| verdict == Verdict::Failed) {
            Verdict::Failed
        } else if self.progress == Progress::Completed
            && !self.checks.is_empty()
            && verdicts.all(|verdict| verdict == Verdict::Passed)
        {
            Verdict::Passed
        } else {
            Verdict::NotEvaluated
        }
    }
}

/// The place for one test at a time.
#[derive(Default)]
pub struct Player(Mutex<Option<Current>>);

struct Current {
    run: watch::Sender<TestRun>,
    /// Why the test must end.
    abort: watch::Sender<Option<String>>,
    instruments: Vec<String>,
}

impl Player {
    pub fn view(&self) -> Option<TestRun> {
        let current = self.0.lock().unwrap();
        current.as_ref().map(|current| current.run.borrow().clone())
    }

    /// Whether a test is running that uses this instrument.
    pub fn uses(&self, instrument: &str) -> bool {
        self.0.lock().unwrap().as_ref().is_some_and(|current| {
            current.run.borrow().progress == Progress::Running
                && current.instruments.iter().any(|name| name == instrument)
        })
    }

    /// Waits until no test is running.
    pub async fn ended(&self) {
        let run = self.0.lock().unwrap().as_ref().map(|c| c.run.subscribe());
        if let Some(mut run) = run {
            let _ = run.wait_for(|run| run.progress != Progress::Running).await;
        }
    }

    /// Aborts the running test and returns whether nobody did that before. The
    /// first reason stays.
    pub fn abort(&self, reason: &str) -> bool {
        self.0.lock().unwrap().as_ref().is_some_and(|current| {
            current.run.borrow().progress == Progress::Running && current.abort(reason)
        })
    }

    /// Nothing can abort the test between looking for that and its end.
    fn finish(
        &self,
        run: &watch::Sender<TestRun>,
        abort: &Abort,
        mut errors: Vec<String>,
        off: Option<bool>,
        ended_ns: u64,
    ) {
        let _current = self.0.lock().unwrap();
        if let (true, Err(reason)) = (errors.is_empty(), aborted(abort)) {
            errors.push(reason);
        }
        run.send_modify(|run| {
            run.progress = match errors.is_empty() {
                true => Progress::Completed,
                false => Progress::Aborted,
            };
            run.error = (!errors.is_empty()).then(|| errors.join("; "));
            run.outputs_off = off;
            run.ended = Some(rfc3339(ended_ns));
            run.verdict = run.verdict();
        });
    }
}

impl Current {
    fn abort(&self, reason: &str) -> bool {
        self.abort.send_if_modified(|old| {
            let first = old.is_none();
            old.get_or_insert_with(|| reason.into());
            first
        })
    }
}

type Abort = watch::Receiver<Option<String>>;

fn aborted(abort: &Abort) -> Result<(), String> {
    abort.borrow().clone().map_or(Ok(()), Err)
}

/// Whether a test can run.
#[derive(Debug, Serialize)]
pub struct TestCheck {
    /// Why not.
    pub problem: Option<String>,
    /// Instruments whose drivers have not checked the values.
    pub unchecked: Vec<String>,
}

/// A signal while its step is running.
struct Playing<'a> {
    /// The output.
    name: &'a str,
    signal: &'a Signal,
    /// What was set last.
    settings: Settings,
}

/// What was measured for a signal while its step was running.
struct Measured<'a> {
    instrument: &'a str,
    receiver: Receiver<State>,
    states: Vec<State>,
}

/// Compares the measurements of a step that started at `started_ns` with what it
/// expects. `mode` says where those of an instrument come from.
///
/// @relation(TST-011, TST-012, TST-015, scope=function)
fn checks(
    step: &Step,
    number: usize,
    started_ns: u64,
    measured: &BTreeMap<&str, Measured>,
    mode: impl Fn(&str) -> Mode,
) -> Vec<Check> {
    let mut checks = Vec::new();
    for expected in &step.expected {
        let Measured {
            instrument, states, ..
        } = &measured[expected.signal.as_str()];
        let states = states
            .iter()
            .filter(|state| is_in(expected, state, started_ns));
        let check = |quantity, min, max| Check {
            step: number,
            step_name: step.name.clone(),
            mode: mode(instrument),
            signal: expected.signal.clone(),
            instrument: instrument.to_string(),
            quantity,
            from: expected.from.0,
            to: expected.to.0,
            min,
            max,
            lowest: None,
            highest: None,
            measurements: 0,
            verdict: Verdict::NotEvaluated,
        };
        if let Some(Range { min, max }) = &expected.voltage {
            let check = check(Quantity::Voltage, min.map(|v| v.0), max.map(|v| v.0));
            checks
                .push(check.evaluated(states.clone().map(|state| state.volt.unwrap_or(f64::NAN))));
        }
        if let Some(Range { min, max }) = &expected.current {
            let check = check(Quantity::Current, min.map(|a| a.0), max.map(|a| a.0));
            checks.push(check.evaluated(states.map(|state| state.ampere.unwrap_or(f64::NAN))));
        }
    }
    checks
}

/// Whether an output gets more power at this time than before. A test need not
/// state a value that DenLab cannot set. It stays the same then.
fn rises(old: &Settings, new: &Settings) -> bool {
    let watt = |settings: &Settings| match settings.output_on {
        true => settings.volt.unwrap_or(1.0) * settings.ampere.unwrap_or(1.0),
        false => 0.0,
    };
    watt(new) > watt(old)
}

/// Says which set value of a test an instrument cannot reach.
///
/// @relation(INS-019, scope=function)
fn outside_ratings(name: &str, places: &[(String, Values)], ratings: &Ratings) -> Option<String> {
    places.iter().find_map(|(place, values)| {
        let reason = ratings.check(values.volt, values.ampere).err()?;
        Some(format!("{place}: {name}: {reason}"))
    })
}

/// Says which voltage of a test is not the one of an output whose voltage DenLab
/// cannot set. Only the connected instrument can tell what is selected.
///
/// @relation(INS-018, scope=function)
fn not_selected(
    name: &str,
    places: &[(String, Values)],
    ratings: &Ratings,
    selected: Option<f64>,
) -> Option<String> {
    let mut places = places.iter().filter(|_| ratings.fixed_volt);
    places.find_map(|(place, values)| {
        let is_selected = |volt| selected.is_some_and(|selected| same(selected, volt));
        let volt = values.volt.filter(|volt| !is_selected(*volt))?;
        let now = selected.map_or("an unknown voltage".into(), |now| Volt(now).to_string());
        Some(format!(
            "{place}: {name}: DenLab cannot set {}, the output has {now}",
            Volt(volt)
        ))
    })
}

/// Says that a test cannot use an output, if DenLab cannot switch it.
///
/// @relation(SAF-018, scope=function)
fn not_switchable(name: &str, ratings: &Ratings) -> Option<String> {
    let problem = "DenLab cannot switch this output, so a test cannot use it";
    ratings.unswitchable.then(|| format!("{name}: {problem}"))
}

/// Says where a test would switch an output together with another one, but does
/// not want that. `instrument` is the one with the output `name`.
///
/// @relation(SAF-017, scope=function)
fn switched_alone(
    test: &Test,
    setup: &crate::setup::Setup,
    name: &str,
    instrument: &str,
    ratings: &Ratings,
) -> Option<String> {
    let of_step = |step: &Step, other: &str| {
        let signal = |name: &str| {
            let mut signals = step.signals.values();
            signals.find(|signal| signal.instrument(setup) == Ok(name))
        };
        let own = signal(name)?;
        let other_signal = signal(other);
        let events = other_signal
            .into_iter()
            .chain([own])
            .flat_map(|s| &s.events);
        let mut times = events.map(|event| event.at);
        let is_on = |signal: &Signal, at: f64| signal.settings(at).output_on;
        let different = times.find(|at| {
            let other_on = other_signal.is_some_and(|other| is_on(other, at.0));
            is_on(own, at.0) != other_on
        })?;
        Some(format!(
            "step \"{}\": at {different}: {name} and {other} only switch together, so the test \
             must switch both at the same times",
            step.name
        ))
    };
    ratings.switched_with.iter().find_map(|output| {
        let other = format!("{instrument}.{output}");
        test.steps.iter().find_map(|step| of_step(step, &other))
    })
}

/// Says which expected value an instrument does not measure.
///
/// @relation(INS-018, scope=function)
fn not_measured(
    test: &Test,
    setup: &crate::setup::Setup,
    name: &str,
    ratings: &Ratings,
) -> Option<String> {
    let of_step = |step: &Step| {
        step.expected.iter().find_map(|expected| {
            let signal = step.signals.get(&expected.signal)?;
            if signal.instrument(setup).ok()? != name {
                return None;
            }
            let what = match expected {
                _ if expected.voltage.is_some() && ratings.unmeasured_volt => "voltage",
                _ if expected.current.is_some() && ratings.unmeasured_ampere => "current",
                _ => return None,
            };
            Some(format!(
                "step \"{}\": signal \"{}\": {name} does not measure the {what}",
                step.name, expected.signal
            ))
        })
    };
    test.steps.iter().find_map(of_step)
}

/// Whether something is expected of a measurement.
fn is_in(expected: &Expected, state: &State, started_ns: u64) -> bool {
    let time = state.time_ns as f64 - started_ns as f64;
    (expected.from.0 * 1e9..=expected.to.0 * 1e9).contains(&time)
}

impl Service {
    /// Says where all outputs of an instrument together would deliver too much
    /// in a test. Outputs that the test does not use are only checked when it
    /// switches on.
    ///
    /// @relation(INS-019, scope=function)
    fn too_much_together(&self, test: &Test, instrument: &str) -> Option<String> {
        let setup = &self.setup.setup;
        test.steps.iter().find_map(|step| {
            let signals = step.signals.values().filter_map(|signal| {
                let output = signal.instrument(setup).ok()?;
                (setup.outputs[output].instrument == instrument).then_some((output, signal))
            });
            let signals = Vec::from_iter(signals);
            let used = Vec::from_iter(signals.iter().map(|(_, signal)| *signal));
            Test::times(&used).into_iter().find_map(|at| {
                let on = signals.iter().filter_map(|(output, signal)| {
                    let settings = signal.settings(at.0);
                    settings
                        .output_on
                        .then_some((*output, settings.volt, settings.ampere))
                });
                let reason = self.check_together(instrument, &Vec::from_iter(on)).err()?;
                Some(format!("step \"{}\": at {at}: {reason}", step.name))
            })
        })
    }

    /// Checks a test without setting anything on an instrument.
    ///
    /// @relation(TST-034, TST-035, INS-019, scope=function)
    pub async fn check_test(&self, test: &Test) -> TestCheck {
        let setup = &self.setup.setup;
        if let Err(problem) = test.check(setup) {
            return TestCheck {
                problem: Some(problem),
                unchecked: Vec::new(),
            };
        }
        let checks = test
            .values(setup)
            .into_iter()
            .map(|(name, places)| async move {
                let values: Vec<_> = places.iter().map(|(_, values)| values.clone()).collect();
                let ratings = self.ratings(name).await;
                (
                    name,
                    places,
                    ratings,
                    self.check_values(name, &values).await,
                )
            });
        let (mut problem, mut unchecked) = (None, Vec::new());
        for (name, places, ratings, reasons) in join_all(checks).await {
            // Also if the driver cannot check values itself.
            problem = problem.or_else(|| {
                let ratings = ratings?;
                let instrument = self.view_of(name).instrument;
                not_switchable(name, &ratings)
                    .or_else(|| switched_alone(test, setup, name, &instrument, &ratings))
                    .or_else(|| outside_ratings(name, &places, &ratings))
                    .or_else(|| not_measured(test, setup, name, &ratings))
            });
            let Some(reasons) = reasons else {
                unchecked.push(name.to_string());
                continue;
            };
            let mut invalid = places.iter().zip(reasons);
            problem = problem.or_else(|| {
                invalid
                    .find_map(|((place, _), reason)| Some(format!("{place}: {name}: {}", reason?)))
            });
        }
        for instrument in setup.instruments.keys() {
            problem = problem.or_else(|| self.too_much_together(test, instrument));
        }
        TestCheck { problem, unchecked }
    }

    /// Starts a test and returns while it is running.
    ///
    /// @relation(TST-003, TST-006, SAF-001, scope=function)
    ///
    /// `real` allows real instruments. Without it, a test for the simulation
    /// cannot switch them by mistake.
    pub async fn start_test(self: &Arc<Self>, test: Test, real: bool) -> Result<TestRun, Error> {
        let setup = &self.setup.setup;
        test.check(setup).map_err(rejected)?;
        let mut instruments: Vec<String> = Vec::new();
        for signal in test.steps.iter().flat_map(|step| step.signals.values()) {
            let name = signal.instrument(setup).map_err(rejected)?;
            if !instruments.iter().any(|known| known == name) {
                instruments.push(name.into());
            }
        }
        if let Some(name) = instruments.iter().find(|name| !self.simulated(name)) {
            if !real {
                return Err(rejected(format!(
                    "{name} is a real instrument, which must be allowed: \"--real\" on the \
                     command line, \"?real=true\" in a request"
                )));
            }
        }
        let (run, abort) = {
            let mut current = self.player.0.lock().unwrap();
            // Stopping the service aborts a test that is here before.
            if self.is_stopping() {
                return Err(rejected("the service is stopping"));
            }
            let last = current.as_ref().map(|current| current.run.borrow().clone());
            if let Some(last) = last.as_ref().filter(|l| l.progress == Progress::Running) {
                let message = format!("the test \"{}\" is already running", last.name);
                return Err(rejected(message));
            }
            let run = watch::Sender::new(TestRun {
                id: last.map_or(1, |last| last.id + 1),
                name: test.name.clone(),
                progress: Progress::Running,
                step: 1,
                steps: test.steps.len(),
                step_name: test.steps[0].name.clone(),
                variant: None,
                delay: 0.0,
                error: None,
                outputs_off: None,
                started: rfc3339(self.now_ns()),
                ended: None,
                verdict: Verdict::NotEvaluated,
                checks: Vec::new(),
                variants: Vec::new(),
            });
            let abort = watch::Sender::new(None);
            let receiver = abort.subscribe();
            *current = Some(Current {
                run: run.clone(),
                abort,
                instruments: instruments.clone(),
            });
            (run, receiver)
        };
        // From here on, nobody else can set these instruments or switch them on.
        let values = test.values(setup);
        for name in &instruments {
            // Now it is connected, so these are the ratings of the instrument.
            let possible = self.free(name).await.and_then(|()| {
                let view = self.view_of(name);
                let (ratings, instrument) = (view.ratings, view.instrument);
                let problem = ratings.and_then(|ratings| {
                    let selected = self.view_of(name).state.and_then(|state| state.set_volt);
                    outside_ratings(name, &values[&name[..]], &ratings)
                        .or_else(|| not_selected(name, &values[&name[..]], &ratings, selected))
                        .or_else(|| not_measured(&test, setup, name, &ratings))
                        .or_else(|| switched_alone(&test, setup, name, &instrument, &ratings))
                });
                let problem = problem.or_else(|| self.too_much_together(&test, &instrument));
                problem.map_or(Ok(()), |problem| Err(rejected(problem)))
            });
            if let Err(error) = possible {
                // The test has switched nothing.
                let errors = vec![error.message.clone()];
                self.player
                    .finish(&run, &abort, errors, None, self.now_ns());
                return Err(error);
            }
        }
        let view = run.borrow().clone();
        let service = self.clone();
        tokio::spawn(async move {
            let (player, state, stop) = (service.clone(), run.clone(), abort.clone());
            let work = async move { player.play(&test, &state, &stop).await };
            let result = tokio::spawn(work)
                .await
                .unwrap_or_else(|e| Err(format!("error in DenLab: {e}")));
            // When in doubt, the whole instruments.
            let whole = result.is_err() || aborted(&abort).is_err();
            let off = match whole {
                true => service.instruments_off(&instruments).await,
                false => service.outputs_off(&instruments).await,
            };
            let restored = service.simulate_setup(&instruments).await;
            let is_off = off.is_ok();
            let errors = [result, off, restored].into_iter().filter_map(Result::err);
            service.player.finish(
                &run,
                &abort,
                errors.collect(),
                Some(is_off),
                service.now_ns(),
            );
        });
        Ok(view)
    }

    /// Ends the running test, switches off its outputs and waits for that. With
    /// `id` only this one, so that a late request does not end the next test.
    ///
    /// @relation(TST-008, scope=function)
    pub async fn stop_test(&self, id: Option<u64>) -> Result<TestRun, Error> {
        let (mut run, instruments) = {
            let current = self.player.0.lock().unwrap();
            let running = current
                .as_ref()
                .filter(|current| {
                    let run = current.run.borrow();
                    run.progress == Progress::Running && id.is_none_or(|id| id == run.id)
                })
                .ok_or_else(|| {
                    rejected(match id {
                        Some(_) => "this test is not running any more",
                        None => "no test is running",
                    })
                })?;
            running.abort("the test was stopped");
            (running.run.subscribe(), running.instruments.clone())
        };
        // At once, not only after the command that is just running. If it
        // fails, the end of the test tries it again and reports it.
        let _ = self.instruments_off(&instruments).await;
        let ended = run.wait_for(|run| run.progress != Progress::Running);
        let ended = timeout(END_TIMEOUT, ended).await;
        let ended = ended.ok().and_then(Result::ok).map(|run| run.clone());
        ended.ok_or_else(|| not_carried_out("the test does not end, an output may still be on"))
    }

    /// An error if the instrument cannot be used by a test now.
    async fn free(&self, name: &str) -> Result<(), Error> {
        let view = self.read_alone(name).await?;
        if let Some(problem) = view.ratings.and_then(|r| not_switchable(name, &r)) {
            return Err(rejected(problem));
        }
        let state = view.state;
        if state.is_none_or(|state| state.output_on) {
            return Err(rejected(format!(
                "a test begins with outputs that are off, but {name} is on"
            )));
        }
        Ok(())
    }

    fn simulated(&self, name: &str) -> bool {
        self.view_of(name).simulated
    }

    /// Simulates again what the setup says, not the model of the last step.
    async fn simulate_setup(&self, instruments: &[String]) -> Result<(), String> {
        let mut errors = Vec::new();
        for name in instruments.iter().filter(|name| self.simulated(name)) {
            let load = &self.setup.setup.outputs[name].load;
            // One that is lost starts again with the setup.
            if self.view_of(name).connection == Connection::Connected && !self.is_stopping() {
                if let Err(error) = self.simulate(name, load.as_ref().map(|l| l.0)).await {
                    errors.push(format!("{name}: {}", error.message));
                }
            }
        }
        match errors.is_empty() {
            true => Ok(()),
            false => Err(errors.join("; ")),
        }
    }

    /// @relation(TST-008, scope=function)
    async fn outputs_off(&self, instruments: &[String]) -> Result<(), String> {
        // One of those that only switch together is enough.
        let groups = instruments
            .iter()
            .rev()
            .map(|name| (self.group(name), name));
        let groups: BTreeMap<_, _> = groups.collect();
        let off = groups.values().map(|name| self.switch_off_named(name));
        all_off(&join_all(off).await)
    }

    /// Like `outputs_off`, but also the other outputs of the same instruments.
    ///
    /// @relation(TST-008, SAF-016, scope=function)
    async fn instruments_off(&self, outputs: &[String]) -> Result<(), String> {
        all_off(&self.switch_off_instruments(outputs).await)
    }

    async fn play(
        &self,
        test: &Test,
        run: &watch::Sender<TestRun>,
        abort: &Abort,
    ) -> Result<(), String> {
        for (i, step) in test.steps.iter().enumerate() {
            run.send_modify(|run| {
                run.step = i + 1;
                run.step_name = step.name.clone();
                run.variant = None;
            });
            let result = self.play_step(step, step.model.as_ref(), run, abort).await;
            // A command that fails because of the abort is not the reason.
            aborted(abort)?;
            let checks = result.map_err(|e| format!("step \"{}\": {e}", step.name))?;
            run.send_modify(|run| run.checks.extend(checks));
            self.play_variants(step, run, abort).await?;
        }
        Ok(())
    }

    /// Runs a step again with each of its other models. A real instrument has
    /// the real device under test, so there is no other one.
    ///
    /// @relation(TST-013, scope=function)
    async fn play_variants(
        &self,
        step: &Step,
        run: &watch::Sender<TestRun>,
        abort: &Abort,
    ) -> Result<(), String> {
        for signal in step.signals.values() {
            if !self.simulated(signal.instrument(&self.setup.setup)?) {
                return Ok(());
            }
        }
        for (name, variant) in &step.variants {
            run.send_modify(|run| run.variant = Some(name.clone()));
            let result = self.play_step(step, Some(&variant.model), run, abort).await;
            aborted(abort)?;
            let checks =
                result.map_err(|e| format!("step \"{}\", variant \"{name}\": {e}", step.name))?;
            run.send_modify(|run| {
                let result = VariantResult {
                    step: run.step,
                    step_name: step.name.clone(),
                    name: name.clone(),
                    must: variant.must,
                    verdict: Verdict::NotEvaluated,
                    checks,
                };
                run.variants.push(result.evaluated());
            });
        }
        Ok(())
    }

    async fn play_step(
        &self,
        step: &Step,
        model: Option<&Models>,
        run: &watch::Sender<TestRun>,
        abort: &Abort,
    ) -> Result<Vec<Check>, String> {
        let mut signals = BTreeMap::new();
        let mut measurements = BTreeMap::new();
        let setup = &self.setup.setup;
        for (signal_name, signal) in &step.signals {
            let name = signal.instrument(setup)?;
            let load = match model {
                Some(model) => test_file::load(model, signal),
                None => setup.outputs[name].load.map(|load| load.0),
            };
            if self.simulated(name) {
                let simulate = self.simulate(name, load);
                simulate
                    .await
                    .map_err(|e| format!("{name}: {}", e.message))?;
            }
            measurements.insert(
                signal_name.as_str(),
                Measured {
                    instrument: name,
                    receiver: self.measurements(name),
                    states: Vec::new(),
                },
            );
            let nothing = Settings {
                volt: None,
                ampere: None,
                output_on: false,
            };
            signals.insert(name, (signal, nothing));
        }
        // Outputs that only switch together change together.
        // @relation(SAF-017, scope=line)
        let mut groups = BTreeMap::<String, Vec<Playing>>::new();
        for (name, (signal, settings)) in signals {
            let playing = Playing {
                name,
                signal,
                settings,
            };
            groups.entry(self.group(name)).or_default().push(playing);
        }
        let mut events: Vec<f64> = step
            .signals
            .values()
            .flat_map(|signal| signal.events.iter().map(|event| event.at.0))
            .collect();
        events.sort_by(f64::total_cmp);
        events.dedup();
        let mut events = events.into_iter().peekable();
        let duration = step.duration.0;
        let started = Instant::now();
        let started_ns = self.now_ns();
        // A long step has many measurements.
        let needed = |signal: &str, state: &State| {
            let expected = step.expected.iter();
            expected
                .filter(|expected| expected.signal == signal)
                .any(|expected| is_in(expected, state, started_ns))
        };
        let mut look = 0.0;
        loop {
            // Events all take place, in their order and with their values, even
            // if one is late. A look between them is left out then.
            let event = events.next_if(|event| *event <= look);
            let time = event.unwrap_or(look);
            let end = event.is_none() && time >= duration;
            let time = time.min(duration);
            let due = started + Duration::from_secs_f64(time);
            let mut abort_now = abort.clone();
            tokio::select! {
                biased;
                _ = abort_now.wait_for(Option::is_some) => {}
                _ = sleep_until(due.into()) => {}
            }
            aborted(abort)?;
            if end {
                break;
            }
            let delay = due.elapsed().as_secs_f64();
            run.send_if_modified(|run| {
                let longer = delay > run.delay;
                run.delay = run.delay.max(delay);
                longer
            });
            let mut instruments = BTreeMap::<&str, Vec<_>>::new();
            for group in groups.values_mut() {
                let instrument = &self.setup.setup.outputs[group[0].name].instrument;
                instruments.entry(instrument).or_default().push(group);
            }
            // An instrument first lowers its power. Otherwise, all its outputs
            // together could have too much in between (INS-019).
            let changes = instruments.into_values().map(|mut groups| async move {
                let lower = groups
                    .iter_mut()
                    .map(|group| self.lower(group, time, abort));
                try_join_all(lower).await?;
                let raise = groups
                    .iter_mut()
                    .map(|group| self.raise(group, time, abort));
                try_join_all(raise).await
            });
            try_join_all(changes).await?;
            for (signal, measured) in &mut measurements {
                receive(measured)?;
                measured.states.retain(|state| needed(signal, state));
            }
            look = started.elapsed().as_secs_f64().max(time) + TICK.as_secs_f64();
        }
        let outputs = groups.values().flatten();
        let outputs: Vec<_> = outputs
            .map(|output| (output.name, output.settings.output_on))
            .collect();
        self.planned_off(&outputs).await?;
        measurements.values_mut().try_for_each(receive)?;
        let mode = |instrument: &str| match model {
            _ if !self.simulated(instrument) => Mode::Real,
            Some(_) => Mode::Simulation,
            None => Mode::DryRun,
        };
        let number = run.borrow().step;
        Ok(checks(step, number, started_ns, &measurements, mode))
    }

    /// The same for all outputs that only switch together.
    fn group(&self, name: &str) -> String {
        let view = self.view_of(name);
        let others = view.ratings.map_or(Vec::new(), |r| r.switched_with);
        let address = |output| format!("{}.{output}", view.instrument);
        let all = others.into_iter().map(address).chain([name.into()]);
        all.min().expect("there is at least this one")
    }

    /// The first half of bringing outputs that only switch together to what
    /// applies at this time: switches off and sets the values of those that do not
    /// get more power.
    ///
    /// @relation(SAF-017, INS-019, scope=function)
    async fn lower(
        &self,
        group: &mut [Playing<'_>],
        time: f64,
        abort: &Abort,
    ) -> Result<(), String> {
        aborted(abort)?;
        self.all_still_on(group)?;
        let was_on = group[0].settings.output_on;
        let is_on = group[0].signal.settings(time).output_on;
        if was_on && !is_on {
            let outputs: Vec<_> = group.iter().map(|output| (output.name, true)).collect();
            self.planned_off(&outputs).await?;
            for output in &mut *group {
                output.settings.output_on = false;
            }
        }
        self.set_group(group, time, false).await
    }

    /// The second half: the other values, and switching on after all are set.
    ///
    /// @relation(SAF-017, INS-019, scope=function)
    async fn raise(
        &self,
        group: &mut [Playing<'_>],
        time: f64,
        abort: &Abort,
    ) -> Result<(), String> {
        // Read before looking for an abort. So the outputs cannot be switched on
        // if somebody switches them off from now on.
        let first = group[0].name;
        let switched_off = self.switched_off(first);
        aborted(abort)?;
        self.all_still_on(group)?;
        self.set_group(group, time, true).await?;
        let was_on = group[0].settings.output_on;
        let is_on = group[0].signal.settings(time).output_on;
        if !was_on && is_on {
            let on = self.switch_on_for_test(first, &switched_off);
            on.await
                .map_err(|e| format!("at {time:.3} s: {first}: {}", e.message))?;
        }
        for output in group {
            output.settings.output_on = is_on;
        }
        Ok(())
    }

    /// Sets the values of the outputs that get more power, or of the others.
    async fn set_group(
        &self,
        group: &mut [Playing<'_>],
        time: f64,
        rising: bool,
    ) -> Result<(), String> {
        for Playing {
            name,
            signal,
            settings,
        } in group
        {
            let new = signal.settings(time);
            if rises(settings, &new) != rising {
                continue;
            }
            let changed = |old: Option<f64>, new: Option<f64>| new.filter(|_| old != new);
            let volt = changed(settings.volt, new.volt);
            let ampere = changed(settings.ampere, new.ampere);
            if volt.is_some() || ampere.is_some() {
                let set = self.set_for_test(name, volt, ampere);
                set.await
                    .map_err(|e| format!("at {time:.3} s: {name}: {}", e.message))?;
            }
            (settings.volt, settings.ampere) = (new.volt, new.ampere);
        }
        Ok(())
    }

    /// Switches off outputs as a test wants it. `outputs` says which must have
    /// been on until now. A protection may have tripped since the last look, so
    /// the state that confirms the switching off is looked at too. Reading
    /// before would delay it.
    async fn planned_off(&self, outputs: &[(&str, bool)]) -> Result<(), String> {
        let tripped = |name| self.view_of(name).state.and_then(|state| state.tripped);
        let on = outputs.iter().filter(|(_, on)| *on);
        let before: Vec<_> = on
            .map(|(name, _)| (*name, self.still_on(name), tripped(name)))
            .collect();
        let names: Vec<_> = outputs.iter().map(|(name, _)| name.to_string()).collect();
        self.outputs_off(&names).await?;
        for (name, still_on, before) in before {
            still_on?;
            if let (None, Some(tripped)) = (before, tripped(name)) {
                return Err(has_tripped(&tripped, name));
            }
        }
        Ok(())
    }

    fn all_still_on(&self, group: &[Playing<'_>]) -> Result<(), String> {
        let mut on = group.iter().filter(|output| output.settings.output_on);
        on.try_for_each(|output| self.still_on(output.name))
    }

    /// An error if an output is off that must be on, for example because a
    /// protection has tripped.
    fn still_on(&self, name: &str) -> Result<(), String> {
        let view = self.view_of(name);
        match view.state {
            Some(state) if state.output_on => Ok(()),
            Some(state) => Err(match state.tripped {
                Some(tripped) => has_tripped(&tripped, name),
                None => format!("the output of {name} is off, but must be on"),
            }),
            None if view.connection == Connection::Connected => Ok(()),
            None => Err(format!("{name} is not connected any more")),
        }
    }
}

fn all_off(results: &[OffResult]) -> Result<(), String> {
    let failed: Vec<String> = results
        .iter()
        .filter(|result| !result.off)
        .map(|OffResult { name, detail, .. }| format!("{name}: {detail}"))
        .collect();
    match failed.is_empty() {
        true => Ok(()),
        false => Err(failed.join("; ")),
    }
}

fn has_tripped(protection: &str, name: &str) -> String {
    format!("{protection} has switched off the output of {name}")
}

/// Takes what has been measured since the last time.
fn receive(measured: &mut Measured) -> Result<(), String> {
    loop {
        match measured.receiver.try_recv() {
            Ok(state) => measured.states.push(state),
            // A bad one could be among those that are missing.
            Err(TryRecvError::Lagged(_)) => return Err("measurements were lost".into()),
            Err(_) => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(mode: Mode, values: &[f64]) -> Check {
        let check = Check {
            step: 1,
            step_name: "One".into(),
            mode,
            signal: "a".into(),
            instrument: "b".into(),
            quantity: Quantity::Voltage,
            from: 0.0,
            to: 1.0,
            min: Some(1.0),
            max: Some(2.0),
            lowest: None,
            highest: None,
            measurements: 0,
            verdict: Verdict::NotEvaluated,
        };
        check.evaluated(values.iter().copied())
    }

    /// @relation(INS-022, scope=function)
    #[test]
    fn a_negative_value_does_not_pass_as_a_low_one() {
        for (value, verdict) in [(-0.01, Verdict::Passed), (-3.0, Verdict::Failed)] {
            let at_most = Check {
                min: None,
                ..check(Mode::DryRun, &[])
            };
            let check = Check {
                mode: Mode::Real,
                ..at_most
            };
            assert_eq!(check.evaluated([value].into_iter()).verdict, verdict);
        }
    }

    /// @relation(INS-019, scope=function)
    #[test]
    fn output_with_a_fixed_value_rises_too() {
        let at = |volt, ampere, output_on| Settings {
            volt,
            ampere,
            output_on,
        };
        for volt in [None, Some(5.0)] {
            let (low, high) = (at(volt, Some(1.0), true), at(volt, Some(3.0), true));
            assert!(rises(&low, &high));
            assert!(!rises(&high, &low));
            assert!(!rises(&low, &low));
            assert!(rises(&at(volt, Some(3.0), false), &low));
            assert!(!rises(&low, &at(volt, Some(3.0), false)));
        }
    }

    /// @relation(TST-011, TST-012, TST-015, scope=function)
    #[test]
    fn only_measurements_in_the_stated_time_count() {
        let step = serde_json::from_value(serde_json::json!({
            "name": "One", "duration": "3 s",
            "signals": {"a": {"type": "dc_supply", "hi": "dut.A", "lo": "dut.B", "events": []}},
            "expected": [{"signal": "a", "from": "1 s", "to": "2 s",
                "voltage": {"min": "4 V", "max": "6 V"}, "current": {"max": "1 A"}}],
        }))
        .unwrap();
        let state = |ms: u64, volt, ampere| State {
            time: String::new(),
            output_on: true,
            set_volt: None,
            set_ampere: None,
            volt: Some(volt),
            ampere: Some(ampere),
            watt: None,
            regulation: None,
            tripped: None,
            controls_locked: false,
            signal: None,
            time_ns: ms * 1_000_000,
        };
        let evaluated = |states: Vec<State>| {
            let (_, receiver) = tokio::sync::broadcast::channel(1);
            let measured = Measured {
                instrument: "supply",
                receiver,
                states,
            };
            // The step has started 10 s after the clock.
            let measured = BTreeMap::from([("a", measured)]);
            checks(&step, 2, 10_000_000_000, &measured, |_| Mode::Simulation)
        };
        let outside = || [state(10_999, 9.0, 9.0), state(12_001, 9.0, 9.0)];
        let mut states = vec![state(11_000, 4.0, 0.5), state(12_000, 6.0, 1.5)];
        states.extend(outside());
        let [volt, ampere] = &evaluated(states)[..] else {
            panic!("one check for each quantity");
        };
        assert_eq!((volt.step, volt.measurements), (2, 2));
        assert_eq!((volt.lowest, volt.highest), (Some(4.0), Some(6.0)));
        assert_eq!(volt.verdict, Verdict::Passed);
        assert_eq!(ampere.verdict, Verdict::Failed);
        // Without a measurement in that time, nothing has passed.
        let checks = evaluated(outside().into());
        assert!(checks.iter().all(|check| check.verdict == Verdict::Failed));
    }

    /// @relation(TST-013, scope=function)
    #[test]
    fn a_fault_must_be_found() {
        let verdict = |must, checks| {
            let result = VariantResult {
                step: 1,
                step_name: "One".into(),
                name: "Open".into(),
                must,
                verdict: Verdict::NotEvaluated,
                checks,
            };
            result.evaluated().verdict
        };
        let good = || check(Mode::Simulation, &[1.5]);
        let bad = || check(Mode::Simulation, &[3.0]);
        assert_eq!(verdict(Must::Fail, vec![good(), bad()]), Verdict::Passed);
        assert_eq!(verdict(Must::Fail, vec![good(), good()]), Verdict::Failed);
        assert_eq!(verdict(Must::Pass, vec![good(), bad()]), Verdict::Failed);
        assert_eq!(verdict(Must::Pass, vec![good(), good()]), Verdict::Passed);
        let nothing = check(Mode::Simulation, &[]);
        assert_eq!(verdict(Must::Fail, vec![nothing, bad()]), Verdict::Failed);
        let dry = check(Mode::DryRun, &[3.0]);
        assert_eq!(verdict(Must::Fail, vec![dry]), Verdict::NotEvaluated);
    }

    /// @relation(TST-012, TST-014, scope=function)
    #[test]
    fn every_measurement_must_be_good() {
        let verdict = |values: &[f64]| check(Mode::Simulation, values).verdict;
        assert_eq!(verdict(&[1.0, 2.0]), Verdict::Passed);
        assert_eq!(verdict(&[1.5, 2.1, 1.5]), Verdict::Failed);
        assert_eq!(verdict(&[0.9]), Verdict::Failed);
        assert_eq!(verdict(&[1.5, f64::NAN]), Verdict::Failed);
        assert_eq!(verdict(&[]), Verdict::Failed);
        let dry = check(Mode::DryRun, &[3.0, 1.5]);
        assert_eq!((dry.lowest, dry.highest), (Some(1.5), Some(3.0)));
        assert_eq!(dry.verdict, Verdict::NotEvaluated);
    }
}
