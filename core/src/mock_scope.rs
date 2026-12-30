//! Driver "simulated" for the class `Oscilloscope`: every channel sees a square
//! wave between 0 V and 2 V. That of channel 1 has 1 kHz, that of channel 2 has
//! 2 kHz, and so on. A test can give it other signals.
//!
//! @relation(INS-011, scope=file)

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::driver::{Config, Failure, Oscilloscope};
use crate::mock::{fail, fault};
use crate::protocol as pb;
use crate::signal::{Shape, Signal};

const CHANNELS: u32 = 4;
const SAMPLES: u32 = 2500;
const SAMPLES_PER_DIV: f64 = 250.0;
/// The screen shows 5 divisions above and below 0 V.
const DIVISIONS: f64 = 5.0;

pub struct Simulated {
    fault: PathBuf,
    inputs: Inputs,
}

/// What the channels see.
#[derive(Default)]
pub(crate) struct Inputs {
    channels: BTreeMap<u32, Input>,
    /// An event at 0 s triggers the captures.
    triggered: bool,
}

#[derive(Clone, Copy)]
struct Input {
    signal: Signal,
    /// Before that, there are 0 V.
    start: Option<f64>,
}

impl Input {
    fn volt(&self, second: f64) -> f64 {
        match self.start {
            // An edge must not depend on how a time was rounded.
            Some(start) if second < start - 1e-12 => 0.0,
            start => self.signal.volt(second - start.unwrap_or_default()),
        }
    }
}

impl From<Signal> for Input {
    fn from(signal: Signal) -> Self {
        Self {
            signal,
            start: None,
        }
    }
}

impl Inputs {
    /// @relation(TST-041, scope=function)
    pub(crate) fn new(inputs: &pb::SimulatedInputs) -> Self {
        let input = |input: &pb::SimulatedInput| {
            let channel = input.channel;
            let signal = input.signal.as_ref().map(Signal::from);
            let input = Input {
                signal: signal.unwrap_or(Signal::constant(0.0)),
                start: input.start_second,
            };
            (channel, input)
        };
        Self {
            channels: inputs.channels.iter().map(input).collect(),
            triggered: inputs.triggered,
        }
    }

    /// All signals begin at 0 s, a square wave with its rising edge.
    fn input(&self, channel: u32) -> Input {
        match self.channels.is_empty() {
            true => Signal {
                shape: Shape::Square,
                hertz: 1000.0 * f64::from(channel),
                peak_volt: 1.0,
                ..Signal::constant(1.0)
            }
            .into(),
            false => (self.channels.get(&channel).copied())
                .unwrap_or_else(|| Signal::constant(0.0).into()),
        }
    }
}

/// A capture that is running.
pub(crate) struct Running {
    ready: Instant,
    result: Result<pb::Waveforms, Failure>,
}

impl Running {
    /// How long it still waits for the trigger.
    pub(crate) fn remaining(&self) -> Duration {
        self.ready.saturating_duration_since(Instant::now())
    }

    pub(crate) fn result(self) -> Result<pb::Waveforms, Failure> {
        self.result
    }
}

/// Starts a capture. The instrument can fail during it, see [`fault`].
pub(crate) fn start(
    capture: &pb::Capture,
    inputs: &Inputs,
    fault: &Path,
) -> Result<Running, Failure> {
    let text = std::fs::read_to_string(fault);
    match text.as_deref().map(str::trim) {
        Ok("lost-capture") => return Err(Failure::Lost("the capture was aborted".into())),
        Ok("crash-capture") => std::process::abort(),
        _ => {}
    }
    for channel in &capture.channels {
        if !(1..=CHANNELS).contains(&channel.number) {
            let reason = format!("there is no channel {}, only 1 to 4", channel.number);
            return Err(Failure::Refused(reason));
        }
    }
    let mut trigger_time = 0.0;
    if let Some(trigger) = &capture.trigger {
        let signal = inputs.input(trigger.channel).signal;
        let Some(time) = signal.crossing(trigger.volt, trigger.falling) else {
            let reason = format!("no trigger within {} s", trigger.timeout_second);
            return Ok(Running {
                ready: Instant::now() + Duration::from_secs_f64(trigger.timeout_second),
                result: Err(Failure::Refused(reason)),
            });
        };
        trigger_time = time;
    }
    let interval = capture.second_per_div / SAMPLES_PER_DIV;
    let middle = SAMPLES / 2;
    let waveforms = capture.channels.iter().map(|channel| {
        let limit = channel.volt_per_div * DIVISIONS;
        let input = inputs.input(channel.number);
        let volts = (0..SAMPLES).map(|sample| {
            let second = (f64::from(sample) - f64::from(middle)) * interval;
            input.volt(trigger_time + second)
        });
        pb::Waveform {
            channel: channel.number,
            clipped: volts.clone().any(|volt| volt.abs() > limit),
            volt: volts.map(|volt| volt.clamp(-limit, limit) as f32).collect(),
        }
    });
    Ok(Running {
        ready: Instant::now(),
        result: Ok(pb::Waveforms {
            sample_interval_second: interval,
            waveforms: waveforms.collect(),
            trigger_sample: (capture.trigger.is_some() || inputs.triggered).then_some(middle),
        }),
    })
}

/// Captures and waits for the trigger.
fn capture(capture: &pb::Capture, inputs: &Inputs, fault: &Path) -> Result<pb::Waveforms, Failure> {
    let running = start(capture, inputs, fault)?;
    std::thread::sleep(running.remaining());
    running.result()
}

impl Oscilloscope for Simulated {
    fn connect(config: &Config) -> Result<(Self, pb::Connected), Failure> {
        let simulated = Self {
            fault: fault(&config.state_dir, &config.name),
            inputs: Inputs::default(),
        };
        fail(&simulated.fault)?;
        let info = pb::Connected {
            manufacturer: "DenLab".into(),
            model: "Simulated oscilloscope".into(),
            ..Default::default()
        };
        Ok((simulated, info))
    }

    fn read(&mut self) -> Result<(), Failure> {
        fail(&self.fault)
    }

    fn capture(&mut self, settings: &pb::Capture) -> Result<pb::Waveforms, Failure> {
        fail(&self.fault)?;
        capture(settings, &self.inputs, &self.fault)
    }

    fn simulate(&mut self, inputs: &pb::SimulatedInputs) -> Result<(), Failure> {
        self.inputs = Inputs::new(inputs);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An instrument that does not fail.
    fn capture(settings: &pb::Capture) -> Result<pb::Waveforms, Failure> {
        super::capture(settings, &Inputs::default(), Path::new(""))
    }

    fn settings(channel: u32, volt_per_div: f64, trigger: Option<(f64, bool)>) -> pb::Capture {
        pb::Capture {
            channels: vec![pb::CaptureChannel {
                number: channel,
                volt_per_div,
            }],
            second_per_div: 1e-4,
            trigger: trigger.map(|(volt, falling)| pb::Trigger {
                channel,
                volt,
                falling,
                timeout_second: 0.01,
            }),
            function: String::new(),
        }
    }

    #[test]
    fn trigger_is_at_the_edge() {
        for channel in 1..=CHANNELS {
            for (falling, before, after) in [(false, 0.0, 2.0), (true, 2.0, 0.0)] {
                let result = capture(&settings(channel, 1.0, Some((1.0, falling)))).unwrap();
                let sample = result.trigger_sample.unwrap() as usize;
                let volt = &result.waveforms[0].volt;
                assert_eq!((volt[sample - 1], volt[sample]), (before, after));
            }
        }
        let outside = capture(&settings(1, 1.0, Some((3.0, false))));
        assert!(matches!(outside, Err(Failure::Refused(reason)) if reason.contains("no trigger")));
    }

    #[test]
    fn signal_above_the_range_is_clipped() {
        let clipped = |volt_per_div| {
            let result = capture(&settings(1, volt_per_div, None)).unwrap();
            result.waveforms[0].clipped
        };
        assert!(clipped(0.2) && !clipped(1.0));
    }

    /// @relation(TST-041, scope=function)
    #[test]
    fn channels_see_the_signals_of_a_test() {
        let input = pb::SimulatedInput {
            channel: 2,
            signal: Some(
                Signal {
                    peak_volt: 3.0,
                    hertz: 1000.0,
                    ..Signal::constant(-1.0)
                }
                .into(),
            ),
            start_second: None,
        };
        let inputs = Inputs::new(&pb::SimulatedInputs {
            channels: vec![input],
            triggered: false,
        });
        let capture = |settings| super::capture(&settings, &inputs, Path::new(""));
        let volt = |channel, volt_per_div, trigger| {
            let result = capture(settings(channel, volt_per_div, trigger)).unwrap();
            let sample = result.trigger_sample.unwrap_or(0) as usize;
            let waveform = &result.waveforms[0];
            let volts = waveform.volt.iter().copied();
            let (min, max) = (volts.clone().reduce(f32::min), volts.reduce(f32::max));
            (
                waveform.volt[sample],
                min.unwrap(),
                max.unwrap(),
                waveform.clipped,
            )
        };
        let (at, min, max, clipped) = volt(2, 1.0, Some((0.5, false)));
        assert!((at - 0.5).abs() < 1e-3 && !clipped, "{at}");
        assert!((min + 4.0).abs() < 1e-3 && (max - 2.0).abs() < 1e-3);
        // The negative part does not fit on the screen.
        assert_eq!((volt(2, 0.7, None).1, volt(2, 0.7, None).3), (-3.5, true));
        assert_eq!(volt(1, 1.0, None), (0.0, 0.0, 0.0, false));
        assert!(capture(settings(1, 1.0, Some((1.0, false)))).is_err());
    }

    /// @relation(SYN-010, scope=function)
    #[test]
    fn start_of_a_signal_triggers() {
        let input = |channel, start_second| pb::SimulatedInput {
            channel,
            signal: Some(Signal::constant(2.0).into()),
            start_second,
        };
        let inputs = Inputs::new(&pb::SimulatedInputs {
            channels: vec![input(1, Some(0.0)), input(2, Some(2e-4)), input(3, None)],
            triggered: true,
        });
        // Volts at a number of divisions from the middle.
        for (channel, volts) in [
            (1, [(-0.004, 0.0), (0.0, 2.0)]),
            (2, [(1.996, 0.0), (2.0, 2.0)]),
            (3, [(-5.0, 2.0), (4.9, 2.0)]),
        ] {
            let settings = settings(channel, 1.0, None);
            let result = super::capture(&settings, &inputs, Path::new("")).unwrap();
            assert_eq!(result.trigger_sample, Some(SAMPLES / 2));
            for (division, volt) in volts {
                let sample = f64::from(SAMPLES / 2) + division * SAMPLES_PER_DIV;
                let shown = result.waveforms[0].volt[sample.round() as usize];
                assert_eq!(shown, volt, "channel {channel} at {division}");
            }
        }
    }

    #[test]
    fn unknown_channel_is_refused() {
        assert!(matches!(
            capture(&settings(5, 1.0, None)),
            Err(Failure::Refused(_))
        ));
    }
}
