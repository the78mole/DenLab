//! Signals of a function generator: what the user asks for and what the
//! instrument is set to.
//!
//! @relation(INS-029, INS-031, scope=file)

use std::f64::consts::TAU;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::protocol as pb;
use crate::ratings::above;
use crate::setup::Limits;
use crate::units::{Hertz, Ohm, Volt};

/// Highest number of samples that the service passes on.
pub const MAX_SAMPLES: usize = 100_000;

#[derive(
    Clone, Copy, Debug, PartialEq, Serialize, Deserialize, clap::ValueEnum, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Sine,
    Square,
    Triangle,
    /// Rises during the whole period.
    Ramp,
    /// An own waveform.
    #[value(skip)]
    #[schemars(skip)]
    Samples,
    /// One that DenLab does not know, selected on the instrument.
    #[value(skip)]
    #[schemars(skip)]
    Other,
}

impl fmt::Display for Shape {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Sine => "sine",
            Self::Square => "square",
            Self::Triangle => "triangle",
            Self::Ramp => "ramp",
            Self::Samples => "own waveform",
            Self::Other => "unknown shape",
        })
    }
}

impl From<pb::Shape> for Shape {
    fn from(shape: pb::Shape) -> Self {
        match shape {
            pb::Shape::Unspecified => Self::Other,
            pb::Shape::Sine => Self::Sine,
            pb::Shape::Square => Self::Square,
            pb::Shape::Triangle => Self::Triangle,
            pb::Shape::Ramp => Self::Ramp,
            pb::Shape::Samples => Self::Samples,
        }
    }
}

impl From<Shape> for pb::Shape {
    fn from(shape: Shape) -> Self {
        match shape {
            Shape::Other => Self::Unspecified,
            Shape::Sine => Self::Sine,
            Shape::Square => Self::Square,
            Shape::Triangle => Self::Triangle,
            Shape::Ramp => Self::Ramp,
            Shape::Samples => Self::Samples,
        }
    }
}

/// A signal without the samples of an own waveform.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    pub shape: Shape,
    pub hertz: f64,
    /// Amplitude: the peak value.
    pub peak_volt: f64,
    pub offset_volt: f64,
    /// Number of periods after switching on. `None`: continuous.
    pub periods: Option<u32>,
    /// Number of the samples of an own waveform, otherwise 0.
    #[serde(default)]
    pub sample_count: u32,
}

/// The signal that the user wants, in SI base units.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Generate {
    pub shape: Shape,
    pub hertz: f64,
    pub peak_volt: f64,
    #[serde(default)]
    pub offset_volt: f64,
    #[serde(default)]
    pub periods: Option<u32>,
    /// One period of an own waveform. 1 is the offset plus the amplitude, -1 the
    /// offset minus the amplitude.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub samples: Vec<f32>,
    /// The signal that somebody has seen who only wants to change a part of it. If
    /// the instrument has another one by now, nothing is set.
    #[serde(default, skip_serializing)]
    pub based_on: Option<Signal>,
}

impl Generate {
    /// Says what no function generator could do.
    pub fn check(&self) -> Result<(), String> {
        if !(self.hertz.is_finite() && self.hertz > 0.0) {
            return Err("the frequency must be above 0 Hz".into());
        }
        if !(self.peak_volt.is_finite() && self.peak_volt >= 0.0) {
            return Err("the amplitude must not be negative".into());
        }
        if !self.offset_volt.is_finite() {
            return Err("the offset is not a number".into());
        }
        if self.periods == Some(0) {
            return Err("the number of periods must be at least 1".into());
        }
        let samples = &self.samples;
        match self.shape {
            Shape::Other => Err("the shape of the signal is missing".into()),
            Shape::Samples if samples.len() < 2 => {
                Err("an own waveform needs at least two samples".into())
            }
            Shape::Samples if samples.len() > MAX_SAMPLES => Err(format!(
                "an own waveform can have at most {MAX_SAMPLES} samples"
            )),
            // Also those that are not a number. Otherwise the voltage could be
            // higher than the limits were checked for.
            Shape::Samples if !samples.iter().all(|sample| sample.abs() <= 1.0) => {
                Err("all samples must be between -1 and 1. The amplitude scales them".into())
            }
            Shape::Samples => Ok(()),
            _ if !samples.is_empty() => {
                Err("only a signal with the shape \"samples\" can have samples".into())
            }
            _ => Ok(()),
        }
    }

    pub fn signal(&self) -> Signal {
        Signal {
            shape: self.shape,
            hertz: self.hertz,
            peak_volt: self.peak_volt,
            offset_volt: self.offset_volt,
            periods: self.periods,
            sample_count: self.samples.len() as u32,
        }
    }
}

impl From<&pb::Signal> for Signal {
    fn from(signal: &pb::Signal) -> Self {
        Self {
            shape: signal.shape().into(),
            hertz: signal.hertz,
            peak_volt: signal.peak_volt,
            offset_volt: signal.offset_volt,
            periods: Some(signal.periods).filter(|periods| *periods > 0),
            sample_count: signal.sample_count,
        }
    }
}

impl From<Signal> for pb::Signal {
    fn from(signal: Signal) -> Self {
        Self {
            shape: pb::Shape::from(signal.shape).into(),
            hertz: signal.hertz,
            peak_volt: signal.peak_volt,
            offset_volt: signal.offset_volt,
            periods: signal.periods.unwrap_or(0),
            sample_count: signal.sample_count,
        }
    }
}

impl Signal {
    pub fn volts_are_numbers(&self) -> bool {
        self.peak_volt.is_finite() && self.offset_volt.is_finite()
    }

    /// The same signal with all voltages multiplied, for another load.
    pub fn scaled(self, factor: f64) -> Self {
        Self {
            peak_volt: self.peak_volt * factor,
            offset_volt: self.offset_volt * factor,
            ..self
        }
    }

    /// A voltage that does not change.
    pub fn constant(volt: f64) -> Self {
        Self {
            shape: Shape::Sine,
            hertz: 1.0,
            peak_volt: 0.0,
            offset_volt: volt,
            periods: None,
            sample_count: 0,
        }
    }

    /// The instantaneous value of a continuous signal, with a shape that needs
    /// no samples.
    pub fn volt(&self, second: f64) -> f64 {
        // An edge must not depend on how a time was rounded.
        let phase = (second * self.hertz + 1e-9).rem_euclid(1.0);
        let value = match self.shape {
            Shape::Square if phase < 0.5 => 1.0,
            Shape::Square => -1.0,
            Shape::Triangle if phase < 0.25 => 4.0 * phase,
            Shape::Triangle if phase < 0.75 => 2.0 - 4.0 * phase,
            Shape::Triangle => 4.0 * phase - 4.0,
            Shape::Ramp => 2.0 * phase - 1.0,
            Shape::Sine | Shape::Samples | Shape::Other => (TAU * phase).sin(),
        };
        self.offset_volt + self.peak_volt * value
    }

    /// The first time from 0 s on at which the signal crosses a level, if it does.
    pub fn crossing(&self, volt: f64, falling: bool) -> Option<f64> {
        let level = (volt - self.offset_volt) / self.peak_volt;
        // An inverted signal rises where its shape falls.
        let falling = falling != (self.peak_volt < 0.0);
        // Not a number without an amplitude.
        if !(level > -1.0 && level <= 1.0) {
            return None;
        }
        let rising = match self.shape {
            Shape::Square => 0.0,
            Shape::Triangle => level / 4.0,
            Shape::Ramp if falling => 0.5,
            Shape::Ramp => (level + 1.0) / 2.0,
            Shape::Sine | Shape::Samples | Shape::Other => level.asin() / TAU,
        };
        let phase = if falling { 0.5 - rising } else { rising };
        Some(phase.rem_euclid(1.0) / self.hertz)
    }

    /// The instantaneous value that is furthest from 0 V. For an own waveform,
    /// it is the one that its samples can reach. `None` if it is unknown.
    ///
    /// @relation(INS-029, scope=function)
    pub fn extreme(&self) -> Option<f64> {
        let extreme = self.offset_volt + self.peak_volt.copysign(self.offset_volt);
        // The amplitude of noise, for example, does not say what it can reach.
        Some(extreme).filter(|volt| volt.is_finite() && self.shape != Shape::Other)
    }

    /// Whether it is the same signal, apart from the exactness of the numbers.
    /// Nobody knows whether two own waveforms have the same samples.
    pub fn is_like(&self, other: &Self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() <= 1e-6 * a.abs().max(b.abs());
        (self.shape, self.periods, self.sample_count)
            == (other.shape, other.periods, other.sample_count)
            && near(self.hertz, other.hertz)
            && near(self.peak_volt, other.peak_volt)
            && near(self.offset_volt, other.offset_volt)
    }

    /// Checks the highest and the lowest instantaneous value.
    ///
    /// @relation(SAF-001, INS-029, scope=function)
    pub fn check(&self, limits: &Limits) -> Result<(), String> {
        let Some(extreme) = self.extreme() else {
            return Err(UNKNOWN.into());
        };
        match above(extreme.abs(), limits.voltage.0) {
            true => Err(format!(
                "the signal reaches {}, which is above the limit of {}",
                Volt(extreme),
                limits.voltage
            )),
            false => Ok(()),
        }
    }
}

/// Why an output with a signal that DenLab does not know may not be on.
pub const UNKNOWN: &str = "the signal is unknown, so it counts as above the limit";

/// Such as "sine, 1 kHz, amplitude 1 V, offset 0 V, continuous".
impl fmt::Display for Signal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}", self.shape)?;
        if self.shape == Shape::Samples {
            write!(f, " with {} samples", self.sample_count)?;
        }
        write!(
            f,
            ", {}, amplitude {}, offset {}, ",
            Hertz(self.hertz),
            Volt(self.peak_volt),
            Volt(self.offset_volt)
        )?;
        match self.periods {
            None => f.write_str("continuous"),
            Some(1) => f.write_str("1 period"),
            Some(periods) => write!(f, "{periods} periods"),
        }
    }
}

/// What an output can generate. All voltages are those without a load. `None`
/// means unknown, so nothing is rejected for it.
///
/// @relation(INS-019, INS-031, scope=class)
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SignalRatings {
    /// Empty if they are unknown.
    pub shapes: Vec<Shape>,
    pub min_hertz: Option<f64>,
    pub max_hertz: Option<f64>,
    /// Highest instantaneous value, for both polarities.
    pub max_volt: Option<f64>,
    pub max_samples: Option<u32>,
    /// 0: only continuous signals.
    pub max_periods: Option<u32>,
    pub output_ohm: Option<f64>,
}

impl TryFrom<pb::SignalRatings> for SignalRatings {
    type Error = String;

    fn try_from(ratings: pb::SignalRatings) -> Result<Self, String> {
        for (name, value) in [
            ("min_hertz", ratings.min_hertz),
            ("max_hertz", ratings.max_hertz),
            ("max_volt", ratings.max_volt),
            ("output_ohm", ratings.output_ohm),
        ] {
            if let Some(value) = value.filter(|value| !value.is_finite() || *value < 0.0) {
                return Err(format!("the driver states {value} as rating {name}"));
            }
        }
        let shapes = ratings.shapes().map(Shape::from).collect();
        Ok(Self {
            shapes,
            min_hertz: ratings.min_hertz,
            max_hertz: ratings.max_hertz,
            max_volt: ratings.max_volt,
            max_samples: ratings.max_samples,
            max_periods: ratings.max_periods,
            output_ohm: ratings.output_ohm,
        })
    }
}

impl SignalRatings {
    /// See [`crate::ratings::Ratings::or_model`].
    pub fn or_model(self, model: &Self) -> Self {
        Self {
            shapes: match self.shapes.is_empty() {
                true => model.shapes.clone(),
                false => self.shapes,
            },
            min_hertz: self.min_hertz.or(model.min_hertz),
            max_hertz: self.max_hertz.or(model.max_hertz),
            max_volt: self.max_volt.or(model.max_volt),
            max_samples: self.max_samples.or(model.max_samples),
            max_periods: self.max_periods.or(model.max_periods),
            output_ohm: self.output_ohm.or(model.output_ohm),
        }
    }

    /// Checks a signal with the voltages that it has without a load.
    pub fn check(&self, signal: &Signal) -> Result<(), String> {
        if !self.shapes.is_empty() && !self.shapes.contains(&signal.shape) {
            return Err(format!(
                "the instrument cannot generate this shape: {}",
                signal.shape
            ));
        }
        let hertz = Hertz(signal.hertz);
        if let Some(min) = self.min_hertz.filter(|min| above(*min, hertz.0)) {
            let min = Hertz(min);
            return Err(format!("{hertz} is less than the {min} of the instrument"));
        }
        if let Some(max) = self.max_hertz.filter(|max| above(hertz.0, *max)) {
            let max = Hertz(max);
            return Err(format!("{hertz} is more than the {max} of the instrument"));
        }
        let extreme = signal.extreme().ok_or(UNKNOWN)?;
        if let Some(max) = self.max_volt.filter(|max| above(extreme.abs(), *max)) {
            return Err(format!(
                "without a load, the signal reaches {}, which is more than the {} of the \
                 instrument",
                Volt(extreme),
                Volt(max)
            ));
        }
        let samples = signal.sample_count;
        if let Some(max) = self.max_samples.filter(|max| samples > *max) {
            return Err(format!(
                "{samples} samples are more than the {max} of the instrument"
            ));
        }
        match (signal.periods, self.max_periods) {
            (Some(_), Some(0)) => Err("the instrument can only generate continuous signals".into()),
            (Some(periods), Some(max)) if periods > max => Err(format!(
                "{periods} periods are more than the {max} of the instrument"
            )),
            _ => Ok(()),
        }
    }

    /// The part of the voltage without a load that is left with this one.
    /// `None` if the impedance of the output is unknown.
    ///
    /// @relation(INS-031, scope=function)
    pub fn share(&self, load: Option<Ohm>) -> Option<f64> {
        match load {
            None => Some(1.0),
            Some(Ohm(load)) => Some(load / (load + self.output_ohm?)),
        }
    }

    /// The highest power that any load can get from a signal, with the voltages
    /// that it has without a load.
    ///
    /// @relation(INS-019, scope=function)
    pub fn highest_power(&self, signal: &Signal) -> Option<f64> {
        let ohm = self.output_ohm.filter(|ohm| *ohm > 0.0)?;
        Some(signal.extreme()?.powi(2) / (4.0 * ohm))
    }
}

/// Such as "sine, square, up to 25 MHz, 10 V without a load, 50 Ohm".
impl fmt::Display for SignalRatings {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let mut known = Vec::from_iter(self.shapes.iter().map(Shape::to_string));
        known.extend(match (self.min_hertz, self.max_hertz) {
            (Some(min), Some(max)) => Some(format!("{} to {}", Hertz(min), Hertz(max))),
            (Some(min), None) => Some(format!("from {}", Hertz(min))),
            (None, Some(max)) => Some(format!("up to {}", Hertz(max))),
            (None, None) => None,
        });
        known.extend(
            self.max_volt
                .map(|max| format!("{} without a load", Volt(max))),
        );
        known.extend(
            self.output_ohm
                .map(|ohm| format!("output impedance {}", Ohm(ohm))),
        );
        match known.is_empty() {
            true => f.write_str("unknown"),
            false => f.write_str(&known.join(", ")),
        }
    }
}

/// Reads the samples of an own waveform: one number per line. A file of another
/// program may have commas or semicolons between them.
pub fn parse_samples(text: &str) -> Result<Vec<f32>, String> {
    let separator = |c: char| c.is_whitespace() || matches!(c, ',' | ';');
    let words = text.split(separator).filter(|word| !word.is_empty());
    let number = |word: &str| {
        let number = word.parse::<f32>().ok().filter(|number| number.is_finite());
        number.ok_or_else(|| format!("\"{word}\" is not a number"))
    };
    words.map(number).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generate() -> Generate {
        Generate {
            shape: Shape::Sine,
            hertz: 1000.0,
            peak_volt: 5.0,
            offset_volt: 10.0,
            periods: None,
            samples: Vec::new(),
            based_on: None,
        }
    }

    /// The example of the requirement.
    ///
    /// @relation(INS-029, scope=function)
    #[test]
    fn limit_applies_to_the_highest_and_the_lowest_value() {
        let limits = |volt| Limits {
            voltage: Volt(volt),
            ..Limits::default()
        };
        let signal = generate().signal();
        assert_eq!(signal.check(&limits(15.0)), Ok(()));
        let error = signal.check(&limits(14.9)).unwrap_err();
        assert!(error.contains("reaches 15 V"), "{error}");
        let negative = signal.scaled(-1.0);
        let negative = Signal {
            peak_volt: 5.0,
            ..negative
        };
        assert_eq!(negative.check(&limits(15.0)), Ok(()));
        let error = negative.check(&limits(14.9)).unwrap_err();
        assert!(error.contains("reaches -15 V"), "{error}");
        for unknown in [
            Signal {
                shape: Shape::Other,
                ..signal
            },
            Signal {
                peak_volt: f64::NAN,
                ..signal
            },
        ] {
            assert_eq!(unknown.check(&limits(60.0)), Err(UNKNOWN.into()));
        }
    }

    #[test]
    fn signal_crosses_a_level_with_the_right_edge() {
        let shapes = [Shape::Sine, Shape::Square, Shape::Triangle, Shape::Ramp];
        let cases = shapes.into_iter().flat_map(|s| [(s, 5.0), (s, -5.0)]);
        let cases = cases.flat_map(|(s, peak)| [(s, peak, false), (s, peak, true)]);
        for (shape, peak_volt, falling) in cases {
            let signal = Signal {
                shape,
                peak_volt,
                ..generate().signal()
            };
            // Between 5 V and 15 V.
            for level in [5.5, 10.0, 14.5] {
                let at = signal.crossing(level, falling).unwrap();
                let (before, after) = (signal.volt(at - 1e-8), signal.volt(at + 1e-8));
                let (low, high) = if falling {
                    (after, before)
                } else {
                    (before, after)
                };
                assert!(low < level && level < high, "{shape}: {low} {level} {high}");
            }
            assert_eq!(signal.crossing(4.9, falling), None);
            assert_eq!(signal.crossing(15.1, falling), None);
        }
        assert_eq!(Signal::constant(1.0).crossing(1.0, false), None);
        assert_eq!(Signal::constant(1.0).volt(0.3), 1.0);
    }

    #[test]
    fn signal_that_makes_no_sense_is_an_error() {
        type Change = fn(&mut Generate);
        assert_eq!(generate().check(), Ok(()));
        let own = |g: &mut Generate, samples: &[f32]| {
            g.shape = Shape::Samples;
            g.samples = samples.to_vec();
        };
        let mut waveform = generate();
        own(&mut waveform, &[-1.0, 0.5, 1.0]);
        assert_eq!(waveform.check(), Ok(()));
        let wrong: [(&str, Change); 10] = [
            ("frequency", |g| g.hertz = 0.0),
            ("frequency", |g| g.hertz = f64::NAN),
            ("amplitude", |g| g.peak_volt = -1.0),
            ("offset", |g| g.offset_volt = f64::INFINITY),
            ("periods", |g| g.periods = Some(0)),
            ("shape", |g| g.shape = Shape::Other),
            ("at least two", |g| g.shape = Shape::Samples),
            ("shape \"samples\"", |g| g.samples = vec![0.0, 1.0]),
            ("between -1 and 1", |g| {
                g.shape = Shape::Samples;
                g.samples = vec![0.0, 1.1];
            }),
            ("between -1 and 1", |g| {
                g.shape = Shape::Samples;
                g.samples = vec![0.0, f32::NAN];
            }),
        ];
        for (reason, change) in wrong {
            let mut wrong = generate();
            change(&mut wrong);
            let error = wrong.check().unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }

    /// @relation(INS-019, INS-031, scope=function)
    #[test]
    fn signal_must_be_within_the_ratings() {
        let ratings = SignalRatings {
            shapes: vec![Shape::Sine],
            min_hertz: Some(1.0),
            max_hertz: Some(25e6),
            max_volt: Some(20.0),
            max_samples: Some(100),
            max_periods: Some(10),
            output_ohm: Some(50.0),
        };
        let signal = generate().signal();
        assert_eq!(ratings.check(&signal), Ok(()));
        assert_eq!(SignalRatings::default().check(&signal), Ok(()));
        type Change = fn(&mut Signal);
        let wrong: [(&str, Change); 6] = [
            ("this shape: square", |s| s.shape = Shape::Square),
            ("less than the 1 Hz", |s| s.hertz = 0.9),
            ("more than the 25 MHz", |s| s.hertz = 26e6),
            ("reaches 21 V", |s| s.peak_volt = 11.0),
            ("more than the 100", |s| s.sample_count = 101),
            ("more than the 10 ", |s| s.periods = Some(11)),
        ];
        for (reason, change) in wrong {
            let mut wrong = signal;
            change(&mut wrong);
            let error = ratings.check(&wrong).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        // Half of the voltage is left with a load of 50 Ohm.
        assert_eq!(ratings.share(Some(Ohm(50.0))), Some(0.5));
        assert_eq!(ratings.share(None), Some(1.0));
        assert_eq!(SignalRatings::default().share(Some(Ohm(50.0))), None);
        // 15 V without a load are 7.5 V at 50 Ohm.
        assert_eq!(ratings.highest_power(&signal), Some(7.5 * 7.5 / 50.0));
    }

    #[test]
    fn samples_are_numbers() {
        assert_eq!(parse_samples("0\n0.5\n-1\n"), Ok(vec![0.0, 0.5, -1.0]));
        assert_eq!(parse_samples("0, 0.5;1"), Ok(vec![0.0, 0.5, 1.0]));
        assert!(parse_samples("0\nx").is_err() && parse_samples("NaN").is_err());
    }
}
