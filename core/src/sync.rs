//! Triggers between the instruments of a test, and their paths.
//!
//! @relation(SYN-007, scope=file)

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::protocol as pb;
use crate::service::Service;
use crate::test_file::{Sync, Test};
use crate::units::ShortTime;

/// What starts together with a signal.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Started {
    Signal,
    Capture,
}

/// How a trigger gets from one instrument to the other one.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Path {
    /// It is connected inside an instrument with several functions.
    Internal,
}

/// Something in a test that starts together with a signal.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Synced {
    /// Number of the step, from 1.
    pub step: usize,
    pub step_name: String,
    pub started: Started,
    /// Name of the signal or capture that is started.
    pub name: String,
    /// Name of the signal whose start is the event.
    pub signal: String,
    /// The instruments of the event and of what it starts.
    pub from: String,
    pub to: String,
    /// Time from the event to the start in seconds.
    pub delay: f64,
    /// `None` if there is none. Then, only a simulation can run the test.
    pub path: Option<Path>,
    /// Why there is no path.
    pub problem: Option<String>,
    /// Largest expected error of the time in seconds, if it is known.
    pub time_error: Option<f64>,
}

impl fmt::Display for Synced {
    /// In words, such as `capture "edge" starts with "input"`.
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let started = match self.started {
            Started::Signal => "signal",
            Started::Capture => "capture",
        };
        write!(f, "{started} \"{}\" starts ", self.name)?;
        if self.delay > 0.0 {
            write!(f, "{} after", ShortTime(self.delay))?;
        } else {
            write!(f, "with")?;
        }
        write!(f, " \"{}\"", self.signal)
    }
}

impl Synced {
    /// The path in words.
    pub fn path(&self) -> String {
        let problem = self.problem.as_deref().unwrap_or_default();
        match (self.path, self.time_error) {
            (None, _) => format!("no trigger path: {problem}"),
            (Some(Path::Internal), Some(error)) => {
                let error = ShortTime(error);
                format!("trigger inside of the instrument, time error at most {error}")
            }
            (Some(Path::Internal), None) => {
                "trigger inside of the instrument, time error unknown".into()
            }
        }
    }
}

/// Largest expected error of a trigger inside of an instrument. Its delay is known
/// for a capture, whose time is then corrected. For a signal, only a part up to
/// the stated delay can be taken into account.
fn time_error(trigger: &pb::TriggerConnection, sync: &Sync, started: Started) -> Option<f64> {
    let late = match started {
        Started::Capture => 0.0,
        Started::Signal => (trigger.delay_second? - sync.delay.0).max(0.0),
    };
    trigger.delay_second?;
    Some(late + trigger.jitter_second?)
}

impl Service {
    /// The trigger paths for a test. A software trigger is not possible yet.
    ///
    /// @relation(SYN-007, SYN-010, scope=function)
    pub(crate) fn synced(&self, test: &Test) -> Result<Vec<Synced>, String> {
        let setup = &self.setup.setup;
        let mut all = Vec::new();
        for (step, number) in test.steps.iter().zip(1..) {
            let mut add = |started, name: &str, to: &str, sync: &Sync| -> Result<(), String> {
                let from = step.signals[&sync.signal].instrument(setup)?;
                let trigger = self.trigger_between(from, to);
                let time_error = trigger
                    .as_ref()
                    .and_then(|trigger| time_error(trigger, sync, started));
                let problem = match (trigger.is_some(), sync.max_time_error, time_error) {
                    (false, ..) => Some(format!("DenLab knows no trigger from {from} to {to}")),
                    (true, Some(_), None) => Some(format!(
                        "the time error of the trigger from {from} to {to} is unknown"
                    )),
                    (true, Some(max), Some(error)) if error > max.0 => Some(format!(
                        "the trigger from {from} to {to} has a time error of up to {}, but {max} \
                         are permitted",
                        ShortTime(error)
                    )),
                    _ => None,
                };
                all.push(Synced {
                    step: number,
                    step_name: step.name.clone(),
                    started,
                    name: name.into(),
                    signal: sync.signal.clone(),
                    from: from.into(),
                    to: to.into(),
                    delay: sync.delay.0,
                    path: problem.is_none().then_some(Path::Internal),
                    problem,
                    time_error,
                });
                Ok(())
            };
            for (name, signal) in &step.signals {
                if let Some(sync) = &signal.sync {
                    add(Started::Signal, name, signal.instrument(setup)?, sync)?;
                }
            }
            for (name, capture) in &step.captures {
                if let Some(sync) = &capture.sync {
                    add(Started::Capture, name, capture.oscilloscope(setup)?.0, sync)?;
                }
            }
        }
        Ok(all)
    }

    /// Says which trigger DenLab cannot use yet. Without it, nobody would know how
    /// large the time error is.
    ///
    /// @relation(SYN-007, scope=function)
    pub(crate) fn not_synced(&self, all: &[Synced]) -> Option<String> {
        all.iter().find_map(|synced| {
            let mut names = [&synced.from, &synced.to].into_iter();
            let name = names.find(|name| !self.simulated(name))?;
            Some(format!(
                "step \"{}\": {synced}: DenLab cannot use triggers of real instruments yet, and \
                 {name} is one",
                synced.step_name
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trigger(delay_second: Option<f64>, jitter_second: Option<f64>) -> pb::TriggerConnection {
        pb::TriggerConnection {
            delay_second,
            jitter_second,
            ..Default::default()
        }
    }

    /// @relation(SYN-010, scope=function)
    #[test]
    fn only_a_known_delay_can_be_corrected() {
        let error = |trigger, started, delay| {
            let sync = Sync {
                signal: "a".into(),
                delay: ShortTime(delay),
                max_time_error: None,
            };
            time_error(&trigger, &sync, started)
        };
        let known = || trigger(Some(3.0), Some(1.0));
        assert_eq!(error(known(), Started::Capture, 0.0), Some(1.0));
        assert_eq!(error(known(), Started::Signal, 0.0), Some(4.0));
        assert_eq!(error(known(), Started::Signal, 5.0), Some(1.0));
        for unknown in [trigger(None, Some(1.0)), trigger(Some(3.0), None)] {
            assert_eq!(error(unknown.clone(), Started::Capture, 0.0), None);
            assert_eq!(error(unknown, Started::Signal, 0.0), None);
        }
    }
}
