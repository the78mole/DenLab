//! Driver "simulated" for the class `Oscilloscope`: every channel sees a square
//! wave between 0 V and 2 V. That of channel 1 has 1 kHz, that of channel 2 has
//! 2 kHz, and so on.
//!
//! @relation(INS-011, scope=file)

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::driver::{Config, Failure, Oscilloscope};
use crate::mock::{fail, fault};
use crate::protocol as pb;

const CHANNELS: u32 = 4;
const HIGH: f64 = 2.0;
const SAMPLES: u32 = 2500;
const SAMPLES_PER_DIV: f64 = 250.0;
/// The screen shows 5 divisions above and below 0 V.
const DIVISIONS: f64 = 5.0;

pub struct Simulated {
    fault: PathBuf,
}

/// Voltage at a channel. All channels have a rising edge at 0 s.
fn signal(channel: u32, second: f64) -> f64 {
    // An edge must not depend on how a time was rounded.
    let phase = (second * 1000.0 * f64::from(channel) + 1e-9).rem_euclid(1.0);
    match phase < 0.5 {
        true => HIGH,
        false => 0.0,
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
pub(crate) fn start(capture: &pb::Capture, fault: &Path) -> Result<Running, Failure> {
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
        if !(trigger.volt > 0.0 && trigger.volt <= HIGH) {
            let reason = format!("no trigger within {} s", trigger.timeout_second);
            return Ok(Running {
                ready: Instant::now() + Duration::from_secs_f64(trigger.timeout_second),
                result: Err(Failure::Refused(reason)),
            });
        }
        if trigger.falling {
            trigger_time = 0.5 / (1000.0 * f64::from(trigger.channel));
        }
    }
    let interval = capture.second_per_div / SAMPLES_PER_DIV;
    let middle = SAMPLES / 2;
    let waveforms = capture.channels.iter().map(|channel| {
        let limit = channel.volt_per_div * DIVISIONS;
        let volts = (0..SAMPLES).map(|sample| {
            let second = (f64::from(sample) - f64::from(middle)) * interval;
            signal(channel.number, trigger_time + second)
        });
        pb::Waveform {
            channel: channel.number,
            clipped: volts.clone().any(|volt| volt > limit),
            volt: volts.map(|volt| volt.min(limit) as f32).collect(),
        }
    });
    Ok(Running {
        ready: Instant::now(),
        result: Ok(pb::Waveforms {
            sample_interval_second: interval,
            waveforms: waveforms.collect(),
            trigger_sample: capture.trigger.is_some().then_some(middle),
        }),
    })
}

/// Captures and waits for the trigger.
fn capture(capture: &pb::Capture, fault: &Path) -> Result<pb::Waveforms, Failure> {
    let running = start(capture, fault)?;
    std::thread::sleep(running.remaining());
    running.result()
}

impl Oscilloscope for Simulated {
    fn connect(config: &Config) -> Result<(Self, pb::Connected), Failure> {
        let simulated = Self {
            fault: fault(&config.state_dir, &config.name),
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
        capture(settings, &self.fault)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An instrument that does not fail.
    fn capture(settings: &pb::Capture) -> Result<pb::Waveforms, Failure> {
        super::capture(settings, Path::new(""))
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

    #[test]
    fn unknown_channel_is_refused() {
        assert!(matches!(
            capture(&settings(5, 1.0, None)),
            Err(Failure::Refused(_))
        ));
    }
}
