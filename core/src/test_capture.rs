//! Captures of an oscilloscope during a step of a test, and what they show.
//!
//! @relation(TST-041, scope=file)

use std::sync::Arc;

use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::capture::{self, Waveforms};
use crate::player::{Check, Mode, Quantity, Verdict};
use crate::service::{Error, ScopeInput, ScopeInputs, Service};
use crate::signal::Signal;
use crate::test_file::{self, Capture, Features, Models, Range, Step};

/// A capture while its step is running.
pub(crate) struct Capturing {
    /// Without results.
    checks: Vec<(u32, Check)>,
    /// `None` in a dry run.
    task: Option<JoinHandle<Result<Waveforms, Error>>>,
    /// The step was over before the capture.
    late: bool,
}

impl Service {
    /// Starts a capture and returns while it is running. Without a model, a
    /// simulation has nothing to capture.
    pub(crate) async fn begin_capture(
        self: &Arc<Self>,
        step: &Step,
        number: usize,
        name: &str,
        capture: &Capture,
        model: Option<&Models>,
    ) -> Result<Capturing, String> {
        let setup = &self.setup.setup;
        let (instrument, numbers) = capture.oscilloscope(setup)?;
        let error = |e| format!("capture \"{name}\": {e}");
        let (mode, inputs) = match model {
            _ if !self.simulated(instrument) => (Mode::Real, None),
            Some(model) => {
                let inputs = self.inputs(step, capture, &numbers, model);
                match inputs.await.map_err(error)? {
                    Some(inputs) => (Mode::Simulation, Some(inputs)),
                    None => (Mode::DryRun, None),
                }
            }
            None => (Mode::DryRun, None),
        };
        let mut checks = Vec::new();
        for ((channel, own), number_of_channel) in capture.channels.iter().zip(&numbers) {
            checks.extend(
                limits(&own.expected)
                    .into_iter()
                    .map(|(quantity, min, max)| {
                        let check = Check {
                            step: number,
                            step_name: step.name.clone(),
                            mode,
                            capture: Some(name.into()),
                            signal: channel.clone(),
                            instrument: instrument.into(),
                            quantity,
                            from: capture.start(),
                            to: capture.end(),
                            min,
                            max,
                            lowest: None,
                            highest: None,
                            measurements: 0,
                            problem: None,
                            verdict: Verdict::NotEvaluated,
                        };
                        (*number_of_channel, check)
                    }),
            );
        }
        let task = (mode != Mode::DryRun).then(|| {
            let (service, instrument) = (self.clone(), instrument.to_string());
            let settings = capture.settings(&numbers);
            // The step goes on meanwhile.
            tokio::spawn(async move {
                let capture = service.capture_for_test(&instrument, &settings, inputs);
                capture.await
            })
        });
        Ok(Capturing {
            checks,
            task,
            late: false,
        })
    }

    /// What the channels of a simulated oscilloscope see now. `None` if a real
    /// instrument provides one of the signals, because that is not simulated.
    ///
    /// @relation(TST-011, TST-015, scope=function)
    async fn inputs(
        &self,
        step: &Step,
        capture: &Capture,
        numbers: &[u32],
        model: &Models,
    ) -> Result<Option<ScopeInputs>, String> {
        let mut inputs = Vec::new();
        for (channel, number) in capture.channels.values().zip(numbers) {
            let source = step.source(model, &channel.hi, &channel.lo);
            let (signal_name, signal, gain) = source.ok_or("the model is not complete")?;
            let name = signal.instrument(&self.setup.setup)?;
            if !self.simulated(name) {
                return Ok(None);
            }
            // As the instrument is, not as the test wants it to be.
            let view = self.read_alone(name).await;
            let view = view.map_err(|e| format!("{name}: {}", e.message))?;
            let state = view.state.ok_or("an instrument cannot be read")?;
            let seen = match state.signal {
                _ if !state.output_on => Signal::constant(0.0),
                Some(waveform) => {
                    self.with_load(name, &waveform, test_file::load(model, signal))?
                }
                // Not all of them measure it.
                None => Signal::constant(
                    (state.volt.or(state.set_volt))
                        .ok_or_else(|| format!("the voltage of {name} is unknown"))?,
                ),
            };
            inputs.push(ScopeInput {
                channel: *number,
                signal: seen.scaled(gain),
                start: step.start_in(capture, signal_name),
            });
        }
        Ok(Some(ScopeInputs {
            channels: inputs,
            triggered: capture.sync.is_some(),
        }))
    }
}

impl Capturing {
    /// The step is over. What is captured from now on does not belong to it.
    pub(crate) fn end(&mut self) {
        self.late = self.task.as_ref().is_some_and(|task| !task.is_finished());
    }

    pub(crate) fn is_late(&self) -> bool {
        self.late
    }

    /// Waits for the capture and evaluates it.
    pub(crate) async fn checks(
        self,
        abort: &watch::Receiver<Option<String>>,
    ) -> Result<Vec<Check>, String> {
        let result = match self.task {
            None => return Ok(self.checks.into_iter().map(|(_, check)| check).collect()),
            Some(task) => {
                let mut abort = abort.clone();
                tokio::select! {
                    result = task => result.map_err(|e| format!("error in DenLab: {e}"))?,
                    reason = abort.wait_for(Option::is_some) => {
                        let reason = reason.ok().and_then(|reason| reason.clone());
                        return Err(reason.unwrap_or_default());
                    }
                }
            }
        };
        let waveforms = match result {
            _ if self.late => Err("not finished before the end of the step".to_string()),
            result => result.map_err(|e| e.message),
        };
        let evaluated = |(number, check)| evaluated(check, number, &waveforms);
        Ok(self.checks.into_iter().map(evaluated).collect())
    }
}

/// @relation(TST-014, TST-041, scope=function)
fn evaluated(mut check: Check, number: u32, waveforms: &Result<Waveforms, String>) -> Check {
    let waveform = waveforms.as_ref().map_err(String::clone).and_then(|w| {
        let channel = w.channel(number).ok_or("the channel is missing")?;
        match channel.clipped {
            true => Err("the signal is outside of the screen".into()),
            false => Ok((channel, channel.features(w.sample_interval_second))),
        }
    });
    let (waveform, features) = match waveform {
        Ok(waveform) => waveform,
        Err(problem) => {
            check.problem = Some(problem);
            return check.evaluated(std::iter::empty());
        }
    };
    let value = value(check.quantity, &features);
    let mut check = check.evaluated(value.into_iter());
    check.measurements = waveform.volt.len();
    if value.is_none() {
        check.problem = Some("less than one period".into());
    }
    check
}

fn value(quantity: Quantity, features: &capture::Features) -> Option<f64> {
    match quantity {
        Quantity::Minimum => Some(features.minimum),
        Quantity::Maximum => Some(features.maximum),
        Quantity::PeakToPeak => Some(features.maximum - features.minimum),
        Quantity::Mean => Some(features.mean),
        Quantity::Rms => Some(features.rms),
        Quantity::Frequency => features.hertz,
        Quantity::Voltage | Quantity::Current => None,
    }
}

type Limits = (Quantity, Option<f64>, Option<f64>);

/// What is expected of a channel, in the base units.
fn limits(expected: &Features) -> Vec<Limits> {
    fn of<T: Copy>(
        quantity: Quantity,
        range: &Option<Range<T>>,
        value: fn(T) -> f64,
    ) -> Option<Limits> {
        let Range { min, max } = range.as_ref()?;
        Some((quantity, min.map(value), max.map(value)))
    }
    // Not a single one can be forgotten this way.
    let Features {
        minimum,
        maximum,
        peak_to_peak,
        mean,
        rms,
        frequency,
    } = expected;
    let limits = [
        of(Quantity::Minimum, minimum, |v| v.0),
        of(Quantity::Maximum, maximum, |v| v.0),
        of(Quantity::PeakToPeak, peak_to_peak, |v| v.0),
        of(Quantity::Mean, mean, |v| v.0),
        of(Quantity::Rms, rms, |v| v.0),
        of(Quantity::Frequency, frequency, |f| f.0),
    ];
    limits.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @relation(TST-041, scope=function)
    #[tokio::test]
    async fn capture_after_the_end_of_the_step_is_not_evaluated() {
        let check = Check {
            step: 1,
            step_name: "One".into(),
            mode: Mode::Real,
            capture: Some("a".into()),
            signal: "x".into(),
            instrument: "scope".into(),
            quantity: Quantity::Mean,
            from: 0.0,
            to: 1.0,
            min: None,
            max: Some(1.0),
            lowest: None,
            highest: None,
            measurements: 0,
            problem: None,
            verdict: Verdict::NotEvaluated,
        };
        let waveforms = Waveforms {
            instrument: "scope".into(),
            time: String::new(),
            sample_interval_second: 1e-3,
            trigger_sample: None,
            channels: vec![],
        };
        let (finish, finished) = tokio::sync::oneshot::channel();
        let mut capturing = Capturing {
            checks: vec![(1, check)],
            task: Some(tokio::spawn(async {
                finished.await.unwrap();
                Ok(waveforms)
            })),
            late: false,
        };
        capturing.end();
        assert!(capturing.is_late());
        finish.send(()).unwrap();
        let (_abort, aborted) = watch::channel(None);
        let check = capturing.checks(&aborted).await.unwrap().remove(0);
        assert_eq!((check.verdict, check.measurements), (Verdict::Failed, 0));
        let problem = check.problem.unwrap();
        assert_eq!(problem, "not finished before the end of the step");
    }
}
