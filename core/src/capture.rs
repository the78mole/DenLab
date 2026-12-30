//! Captures of an oscilloscope: what the user asks for and what comes back.
//!
//! @relation(INS-025, scope=file)

use std::collections::BTreeMap;
use std::io::{self, Write};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::protocol as pb;
use crate::units::{ShortTime, SignedVolt, Volt};

/// Longest time to wait for a trigger. Meanwhile, nobody else can use the
/// oscilloscope.
const MAX_TIMEOUT: f64 = 10.0;
/// Time to wait for a trigger if nothing is stated.
const DEFAULT_TIMEOUT: f64 = 2.0;

/// Settings of one capture, in SI base units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Capture {
    pub channels: Vec<Channel>,
    pub second_per_div: f64,
    /// Without it, the capture starts at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger: Option<Trigger>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    /// As on the instrument, the first one is 1.
    pub number: u32,
    pub volt_per_div: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Trigger {
    pub channel: u32,
    /// Level that the signal has to cross.
    pub volt: f64,
    /// On the falling edge instead of the rising one.
    #[serde(default)]
    pub falling: bool,
    #[serde(default = "default_timeout")]
    pub timeout_second: f64,
}

pub(crate) fn default_timeout() -> f64 {
    DEFAULT_TIMEOUT
}

/// Number of divisions that a capture lasts.
pub(crate) const DIVISIONS: f64 = 10.0;

impl Capture {
    /// Says what no oscilloscope could do. The driver checks the rest.
    pub fn check(&self) -> Result<(), String> {
        let positive = |value: f64| value.is_finite() && value > 0.0;
        if self.channels.is_empty() {
            return Err("a capture needs at least one channel".into());
        }
        for (index, channel) in self.channels.iter().enumerate() {
            let number = channel.number;
            if self.channels[..index].iter().any(|c| c.number == number) {
                return Err(format!("channel {number} is stated twice"));
            }
            if !positive(channel.volt_per_div) {
                return Err(format!("the scale of channel {number} must be above 0 V"));
            }
        }
        if !positive(self.second_per_div) {
            return Err("the time per division must be above 0 s".into());
        }
        let Some(trigger) = &self.trigger else {
            return Ok(());
        };
        if !self.channels.iter().any(|c| c.number == trigger.channel) {
            return Err(format!(
                "the trigger uses channel {}, which is not captured",
                trigger.channel
            ));
        }
        if !trigger.volt.is_finite() {
            return Err("the level of the trigger is not a number".into());
        }
        if !positive(trigger.timeout_second) || trigger.timeout_second > MAX_TIMEOUT {
            return Err(format!(
                "the time to wait for the trigger must be above 0 s and at most {MAX_TIMEOUT} s"
            ));
        }
        Ok(())
    }

    /// How long the driver may wait for the trigger and for all samples.
    pub(crate) fn waits(&self) -> Duration {
        let seconds = self.trigger.map_or(0.0, |trigger| trigger.timeout_second);
        // At most an hour, so that no value is too large for a `Duration`.
        let samples = (DIVISIONS * self.second_per_div).min(3600.0);
        Duration::from_secs_f64(seconds + samples)
    }
}

impl From<&Capture> for pb::Capture {
    fn from(capture: &Capture) -> Self {
        let channel = |channel: &Channel| pb::CaptureChannel {
            number: channel.number,
            volt_per_div: channel.volt_per_div,
        };
        Self {
            channels: capture.channels.iter().map(channel).collect(),
            second_per_div: capture.second_per_div,
            trigger: capture.trigger.map(|trigger| pb::Trigger {
                channel: trigger.channel,
                volt: trigger.volt,
                falling: trigger.falling,
                timeout_second: trigger.timeout_second,
            }),
            function: String::new(),
        }
    }
}

/// What an oscilloscope has captured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Waveforms {
    pub instrument: String,
    /// When the samples were read from the instrument, on the clock of the
    /// service. They were taken shortly before.
    pub time: String,
    pub sample_interval_second: f64,
    /// Index of the sample at which the trigger fired.
    pub trigger_sample: Option<u32>,
    pub channels: Vec<Waveform>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Waveform {
    pub number: u32,
    /// The signal was outside the range of the scale, so its real values are
    /// not known.
    pub clipped: bool,
    pub volt: Vec<f32>,
}

impl Waveforms {
    /// An error if the driver has sent something else than what it was asked
    /// for.
    pub(crate) fn new(
        instrument: &str,
        time: String,
        asked: &Capture,
        answer: pb::Waveforms,
    ) -> Result<Self, String> {
        let mut answers: BTreeMap<u32, pb::Waveform> = answer
            .waveforms
            .into_iter()
            .map(|waveform| (waveform.channel, waveform))
            .collect();
        let mut channels = Vec::new();
        for Channel { number, .. } in &asked.channels {
            let waveform = answers
                .remove(number)
                .ok_or_else(|| format!("the driver has sent no samples of channel {number}"))?;
            channels.push(Waveform {
                number: *number,
                clipped: waveform.clipped,
                volt: waveform.volt,
            });
        }
        let length = channels[0].volt.len();
        let interval = answer.sample_interval_second;
        let trigger = answer.trigger_sample;
        if asked.trigger.is_some() && trigger.is_none() {
            return Err("the driver has not sent the position of the trigger".into());
        }
        if length == 0
            || channels.iter().any(|channel| channel.volt.len() != length)
            || channels
                .iter()
                .flat_map(|c| &c.volt)
                .any(|v| !v.is_finite())
            || !(interval.is_finite() && interval > 0.0)
            || trigger.is_some_and(|sample| sample as usize >= length)
        {
            return Err("the driver has sent samples that make no sense".into());
        }
        Ok(Self {
            instrument: instrument.into(),
            time,
            sample_interval_second: interval,
            trigger_sample: trigger,
            channels,
        })
    }

    /// The samples of a channel.
    pub fn channel(&self, number: u32) -> Option<&Waveform> {
        self.channels
            .iter()
            .find(|channel| channel.number == number)
    }

    /// One row for every sample. The time counts from the trigger, or from the
    /// first sample if there was none.
    pub fn write_csv(&self, out: &mut impl Write) -> io::Result<()> {
        write!(out, "time_s")?;
        for channel in &self.channels {
            write!(out, ",ch{}_V", channel.number)?;
        }
        writeln!(out)?;
        let start = f64::from(self.trigger_sample.unwrap_or(0));
        for index in 0..self.channels[0].volt.len() {
            let time = (index as f64 - start) * self.sample_interval_second;
            write!(out, "{time:.6e}")?;
            for channel in &self.channels {
                write!(out, ",{}", channel.volt[index])?;
            }
            writeln!(out)?;
        }
        Ok(())
    }
}

/// What the samples of a waveform show, in SI base units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Features {
    pub minimum: f64,
    pub maximum: f64,
    /// Over whole periods if there is at least one, otherwise over all samples.
    pub mean: f64,
    /// Like `mean`, and with the direct voltage.
    pub rms: f64,
    /// `None` if there is not at least one whole period.
    pub hertz: Option<f64>,
}

impl Waveform {
    /// @relation(TST-041, scope=function)
    pub fn features(&self, interval_second: f64) -> Features {
        let volts = Vec::from_iter(self.volt.iter().map(|volt| f64::from(*volt)));
        let minimum = volts.iter().copied().fold(f64::INFINITY, f64::min);
        let maximum = volts.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mut edges = rising_edges(&volts, minimum, maximum);
        if edges.len() < 2 {
            // A whole period can also be between two falling edges.
            let inverted = Vec::from_iter(volts.iter().map(|volt| -volt));
            edges = rising_edges(&inverted, -maximum, -minimum);
        }
        let (periods, hertz) = match edges[..] {
            [first, .., last] => {
                let count = (edges.len() - 1) as f64;
                let hertz = count / ((last - first) * interval_second);
                (first.ceil() as usize..last.ceil() as usize, Some(hertz))
            }
            _ => (0..volts.len(), None),
        };
        let volts = &volts[periods];
        let mean = |values: &mut dyn Iterator<Item = f64>| {
            let sum: f64 = values.sum();
            sum / volts.len() as f64
        };
        Features {
            minimum,
            maximum,
            mean: mean(&mut volts.iter().copied()),
            rms: mean(&mut volts.iter().map(|volt| volt * volt)).sqrt(),
            hertz,
        }
    }
}

/// Where the voltage rises through the middle, as a position between two
/// samples. It must first fall and then rise by more than the noise at an edge.
fn rising_edges(volts: &[f64], minimum: f64, maximum: f64) -> Vec<f64> {
    let middle = (minimum + maximum) / 2.0;
    let noise = (maximum - minimum) / 10.0;
    let (mut edges, mut is_low) = (Vec::new(), false);
    let mut crossed = 0.0;
    for (i, volt) in volts.iter().enumerate() {
        if i > 0 && volts[i - 1] < middle && *volt >= middle {
            let before = volts[i - 1];
            crossed = (i - 1) as f64 + (middle - before) / (volt - before);
        }
        if *volt < middle - noise {
            is_low = true;
        } else if is_low && *volt > middle + noise {
            is_low = false;
            edges.push(crossed);
        }
    }
    edges
}

/// Reads "1" or "1=500 mV".
pub fn parse_channel(text: &str) -> Result<Channel, String> {
    let (number, scale) = match text.split_once('=') {
        Some((number, scale)) => (number, scale.parse::<Volt>()?),
        None => (text, Volt(1.0)),
    };
    let number = number
        .trim()
        .parse()
        .map_err(|_| format!("\"{text}\" is not a channel, such as \"1\" or \"1=500 mV\""))?;
    Ok(Channel {
        number,
        volt_per_div: scale.0,
    })
}

/// Reads the time per division, which can be in nanoseconds.
pub fn parse_time(text: &str) -> Result<f64, String> {
    Ok(text.parse::<ShortTime>()?.0)
}

/// Reads the level of a trigger, which can be negative.
pub fn parse_level(text: &str) -> Result<f64, String> {
    Ok(text.parse::<SignedVolt>()?.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture() -> Capture {
        Capture {
            channels: vec![
                parse_channel("1").unwrap(),
                parse_channel("3=500 mV").unwrap(),
            ],
            second_per_div: 1e-3,
            trigger: Some(Trigger {
                channel: 3,
                volt: 0.5,
                falling: false,
                timeout_second: 2.0,
            }),
        }
    }

    fn answer() -> pb::Waveforms {
        let waveform = |channel, volt: &[f32]| pb::Waveform {
            channel,
            volt: volt.into(),
            clipped: false,
        };
        pb::Waveforms {
            sample_interval_second: 1e-6,
            waveforms: vec![waveform(3, &[0.0, 0.5]), waveform(1, &[1.0, -1.25])],
            trigger_sample: Some(1),
        }
    }

    #[test]
    fn values_of_the_command_line() {
        assert_eq!(parse_channel("2=20 mV").unwrap().volt_per_div, 0.02);
        assert_eq!(parse_channel("2").unwrap().volt_per_div, 1.0);
        assert_eq!(parse_time("200 ns"), Ok(2e-7));
        assert_eq!(parse_time("500 us"), Ok(5e-4));
        assert_eq!(parse_level("-1.5 V"), Ok(-1.5));
        for wrong in ["", "x", "1=", "1=500", "=1 V", "-1"] {
            assert!(parse_channel(wrong).is_err(), "{wrong} was accepted");
        }
        assert!(parse_time("200").is_err() && parse_time("-1 ns").is_err());
        assert!(parse_level("--1 V").is_err() && parse_level("1").is_err());
    }

    /// @relation(TST-041, scope=function)
    #[test]
    fn features_of_a_waveform() {
        let of = |volt: &dyn Fn(f64) -> f64| {
            let volt = (0..2500).map(|i| volt(f64::from(i) / 1000.0) as f32);
            let waveform = Waveform {
                number: 1,
                clipped: false,
                volt: volt.collect(),
            };
            waveform.features(1e-6)
        };
        let near = |a: f64, b: f64| assert!((a - b).abs() < 2e-3 * b.abs().max(1.0), "{a} {b}");
        // 1 kHz, 2.5 periods that do not begin at an edge, with noise.
        let sine = |time: f64| (std::f64::consts::TAU * (time + 0.1)).sin();
        let noise = |time: f64| ((time * 1e3).round() % 2.0 - 0.5) * 0.02;
        let features = of(&|time| 1.0 + 3.0 * sine(time) + noise(time));
        near(features.mean, 1.0);
        near(features.rms, 5.5_f64.sqrt());
        near(features.hertz.unwrap() / 1e3, 1.0);
        assert!((features.maximum - 4.0).abs() < 0.02 && (features.minimum + 2.0).abs() < 0.02);

        let features = of(&|_| -1.5);
        assert_eq!((features.minimum, features.maximum), (-1.5, -1.5));
        assert_eq!((features.mean, features.rms), (-1.5, 1.5));
        assert_eq!(features.hertz, None);
        // 1.5 periods with two falling edges, but only one rising edge.
        let features = of(&|time| (std::f64::consts::TAU * (time * 0.6 + 0.25)).sin());
        near(features.mean, 0.0);
        near(features.rms, 0.5_f64.sqrt());
        near(features.hertz.unwrap() / 600.0, 1.0);
        // Only one edge, so there is no whole period.
        assert_eq!(of(&|time| if time < 1.0 { 0.0 } else { 1.0 }).hertz, None);
    }

    #[test]
    fn capture_that_makes_no_sense_is_an_error() {
        type Change = fn(&mut Capture);
        assert_eq!(capture().check(), Ok(()));
        let wrong: [(&str, Change); 7] = [
            ("at least one", |c| c.channels.clear()),
            ("twice", |c| c.channels[0].number = 3),
            ("scale of channel 1", |c| c.channels[0].volt_per_div = 0.0),
            ("per division", |c| c.second_per_div = f64::NAN),
            ("not captured", |c| c.trigger.as_mut().unwrap().channel = 2),
            ("level", |c| {
                c.trigger.as_mut().unwrap().volt = f64::INFINITY
            }),
            ("at most", |c| {
                c.trigger.as_mut().unwrap().timeout_second = 11.0
            }),
        ];
        for (reason, change) in wrong {
            let mut capture = capture();
            change(&mut capture);
            let error = capture.check().unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }

    #[test]
    fn csv_counts_from_the_trigger() {
        let waveforms = Waveforms::new("scope", "now".into(), &capture(), answer()).unwrap();
        let mut csv = Vec::new();
        waveforms.write_csv(&mut csv).unwrap();
        assert_eq!(
            String::from_utf8(csv).unwrap(),
            "time_s,ch1_V,ch3_V\n-1.000000e-6,1,0\n0.000000e0,-1.25,0.5\n"
        );
    }

    #[test]
    fn wrong_answer_of_a_driver_is_an_error() {
        let wrong: [fn(&mut pb::Waveforms); 7] = [
            |a| a.waveforms.truncate(1),
            |a| a.waveforms[0].volt.truncate(1),
            |a| a.waveforms.iter_mut().for_each(|w| w.volt.clear()),
            |a| a.waveforms[1].volt[0] = f32::NAN,
            |a| a.sample_interval_second = 0.0,
            |a| a.trigger_sample = Some(2),
            |a| a.trigger_sample = None,
        ];
        for change in wrong {
            let mut answer = answer();
            change(&mut answer);
            Waveforms::new("scope", "now".into(), &capture(), answer).unwrap_err();
        }
    }
}
