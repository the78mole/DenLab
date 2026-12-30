//! Settings and samples of the oscilloscope, independent of the USB.

use std::time::Duration;

use denlab_core::driver::Failure;
use denlab_core::protocol as pb;
use hantek6xx4_lib::protocol::{channel_mode, parse_pcb_revision, sample_interval_ns};
use hantek6xx4_lib::{
    self as hantek, CaptureOptions, Channel, Config, Error, Frame, Slope, Sweep, TimeBase,
    Transport, TriggerConfig, VoltsPerDiv,
};

/// Code of the converter at 0 V, with the vertical position in the middle.
const ZERO: f64 = 128.0;
/// Codes of the converter per division, see [`counts_per_div`].
const COUNTS_PER_DIV: f64 = 25.0;
/// Highest code that the trigger accepts.
const HIGHEST_LEVEL: f64 = 228.0;
/// A longer capture would block the instrument for too long.
const LONGEST_CAPTURE: Duration = Duration::from_secs(4);
/// Time for a capture in addition to its samples and the wait for the trigger.
const OVERHEAD: Duration = Duration::from_millis(200);
/// Without a trigger, the instrument waits for one for a short time anyway.
const FREE_RUN: Duration = Duration::from_secs(1);
/// The instrument reports the trigger too late by this time, and it can be off
/// by some samples and nanoseconds more. Measured at 50 ns to 1 ms per division.
const TRIGGER_DELAY_NS: f64 = 230.0;
const TRIGGER_SAMPLES: f64 = 8.0;
const TRIGGER_JITTER_NS: f64 = 60.0;

pub struct Scope<T: Transport> {
    scope: hantek::Scope<T>,
    /// Settings that the instrument has. Applying them again would switch its
    /// relays.
    applied: Option<Config>,
    /// Why the connection was lost. Samples of an aborted capture may still be
    /// on their way, so only a new driver may talk to the instrument again.
    lost: Option<String>,
}

/// What an error means for the service.
pub fn failure(error: Error) -> Failure {
    match error {
        Error::InvalidParameter(_) | Error::Timeout(_) => Failure::Refused(error.to_string()),
        _ => Failure::Lost(error.to_string()),
    }
}

/// Codes of the converter per division.
///
/// The library has measured a unit with the PCB 1.06, where the scale depends on
/// the sampling rate. On all others, the gain of the converter makes up for
/// that, and the scale is the same at every rate. Measured on a unit with the PCB
/// 1.08: with the calibrator at 0.5, 1 and 2 V per division on all channels, and
/// with 1 to 12 V DC at 0.5 to 5 V per division on all channels.
fn counts_per_div(pcb: &str, library: f64) -> f64 {
    match parse_pcb_revision(pcb.as_bytes()) {
        106 => library,
        _ => COUNTS_PER_DIV,
    }
}

/// The step of the instrument with this value.
fn step<S: Copy>(
    steps: impl Iterator<Item = S>,
    value: impl Fn(S) -> f64,
    wanted: f64,
) -> Option<S> {
    let mut steps = steps;
    steps.find(|step| (value(*step) / wanted - 1.0).abs() < 1e-6)
}

fn volts_per_div(wanted: f64) -> Result<VoltsPerDiv, Failure> {
    let steps = (0..VoltsPerDiv::COUNT).filter_map(|i| VoltsPerDiv::from_index(i).ok());
    step(steps, VoltsPerDiv::volts, wanted).ok_or_else(|| {
        Failure::Refused(format!(
            "{wanted} V per division is not possible, only 2 mV, 5 mV, 10 mV and so on up to 10 V"
        ))
    })
}

fn time_base(wanted: f64) -> Result<TimeBase, Failure> {
    let steps = (0..TimeBase::COUNT).filter_map(|i| TimeBase::from_index(i).ok());
    step(steps, TimeBase::seconds_per_div, wanted).ok_or_else(|| {
        Failure::Refused(format!(
            "{wanted} s per division is not possible, only 2 ns, 5 ns, 10 ns and so on"
        ))
    })
}

/// Settings for the instrument, and how long the capture may take.
fn translate(
    capture: &pb::Capture,
    scale: impl Fn(f64) -> f64,
) -> Result<(Config, Duration), Failure> {
    let refused = |reason: String| Err(Failure::Refused(reason));
    let channel = |number: u32| {
        let index = (number as usize).wrapping_sub(1);
        Channel::from_index(index)
            .map_err(|_| Failure::Refused(format!("there is no channel {number}, only 1 to 4")))
    };
    let mut config = Config {
        timebase: time_base(capture.second_per_div)?,
        ..Default::default()
    };
    config.channels.iter_mut().for_each(|c| c.enabled = false);
    for wanted in &capture.channels {
        let settings = &mut config.channels[channel(wanted.number)?.index()];
        settings.enabled = true;
        settings.volts_per_div = volts_per_div(wanted.volt_per_div)?;
    }
    let Some(first) = capture.channels.first() else {
        return refused("a capture needs at least one channel".into());
    };
    let mode = channel_mode(config.enabled_count(), config.timebase);
    let interval = sample_interval_ns(config.timebase, mode) * 1e-9;
    let window = Duration::from_secs_f64(interval * f64::from(config.buffer_len));
    if window > LONGEST_CAPTURE {
        return refused(format!(
            "the capture would take {:.0} s, at most {} s are possible",
            window.as_secs_f64(),
            LONGEST_CAPTURE.as_secs()
        ));
    }
    let mut wait = FREE_RUN;
    config.trigger.source = channel(first.number)?;
    config.trigger.sweep = Sweep::Auto;
    if let Some(trigger) = &capture.trigger {
        let source = channel(trigger.channel)?;
        let volt = config.channels[source.index()].volts_per_div.volts();
        let counts = scale(hantek::counts_per_div(mode));
        let level = (ZERO + trigger.volt * counts / volt).round();
        if !(0.0..=HIGHEST_LEVEL).contains(&level) {
            return refused(format!(
                "the level of the trigger must be between {:.2} V and {:.2} V at {volt} V per division",
                -ZERO * volt / counts,
                (HIGHEST_LEVEL - ZERO) * volt / counts
            ));
        }
        config.trigger.source = source;
        config.trigger.sweep = Sweep::Normal;
        config.trigger.level = level as u8;
        if trigger.falling {
            config.trigger.slope = Slope::Falling;
        }
        wait = Duration::try_from_secs_f64(trigger.timeout_second)
            .map_err(|e| Failure::Refused(e.to_string()))?;
    }
    Ok((config, window + wait + OVERHEAD))
}

/// Index of the sample at which the signal has crossed the level of the trigger.
///
/// The instrument does not say it exactly, so this looks for the edge near the
/// place where it should be.
fn trigger_sample(frame: &Frame, trigger: &TriggerConfig) -> Option<usize> {
    let codes = frame.channel(trigger.source)?;
    let interval = frame.sample_interval_ns;
    let expected = frame.trigger_sample? as f64 - TRIGGER_DELAY_NS / interval;
    let distance = |index: usize| (index as f64 - expected).abs();
    let above = |index: usize| codes[index] >= trigger.level;
    let rising = trigger.slope == Slope::Rising;
    (1..codes.len())
        .filter(|&i| distance(i) <= TRIGGER_SAMPLES + TRIGGER_JITTER_NS / interval)
        .filter(|&i| above(i) == rising && above(i - 1) != rising)
        .min_by(|a, b| distance(*a).total_cmp(&distance(*b)))
        .or(Some(expected.round().max(0.0) as usize))
}

fn waveforms(
    frame: &Frame,
    trigger: Option<&TriggerConfig>,
    scale: impl Fn(f64) -> f64,
) -> pb::Waveforms {
    let counts = scale(frame.counts_per_div);
    let channels = Channel::ALL.into_iter();
    let waveforms = channels.filter_map(|channel| {
        let codes = frame.channel(channel)?;
        let volt = frame.volts_per_div[channel.index()] / counts;
        Some(pb::Waveform {
            channel: channel.index() as u32 + 1,
            volt: codes
                .iter()
                .map(|code| ((f64::from(*code) - ZERO) * volt) as f32)
                .collect(),
            clipped: codes.iter().any(|code| [0, u8::MAX].contains(code)),
        })
    });
    pb::Waveforms {
        sample_interval_second: frame.sample_interval_ns * 1e-9,
        waveforms: waveforms.collect(),
        trigger_sample: trigger
            .and_then(|trigger| trigger_sample(frame, trigger))
            .map(|sample| sample as u32),
    }
}

impl<T: Transport> Scope<T> {
    pub fn new(transport: T) -> Result<Self, Failure> {
        Ok(Self {
            scope: hantek::Scope::new(transport).map_err(failure)?,
            applied: None,
            lost: None,
        })
    }

    pub fn info(&self) -> pb::Connected {
        let info = self.scope.info();
        pb::Connected {
            manufacturer: "Hantek".into(),
            model: format!("6254BC (PCB {})", info.pcb_version),
            serial_number: info.serial.clone(),
            ..Default::default()
        }
    }

    pub fn read(&mut self) -> Result<(), Failure> {
        self.unless_lost(|scope| scope.scope.state().map(drop).map_err(failure))
    }

    pub fn capture(&mut self, settings: &pb::Capture) -> Result<pb::Waveforms, Failure> {
        self.unless_lost(|scope| scope.capture_now(settings))
    }

    fn unless_lost<R>(
        &mut self,
        action: impl FnOnce(&mut Self) -> Result<R, Failure>,
    ) -> Result<R, Failure> {
        if let Some(reason) = &self.lost {
            return Err(Failure::Lost(reason.clone()));
        }
        let result = action(self);
        if let Err(Failure::Lost(reason)) = &result {
            self.lost = Some(reason.clone());
        }
        result
    }

    fn capture_now(&mut self, settings: &pb::Capture) -> Result<pb::Waveforms, Failure> {
        let pcb = self.scope.info().pcb_version.clone();
        let scale = |library| counts_per_div(&pcb, library);
        let (config, timeout) = translate(settings, scale)?;
        if self.applied.as_ref() != Some(&config) {
            self.applied = None;
            self.scope.configure(&config).map_err(failure)?;
            self.applied = Some(config);
        }
        let options = CaptureOptions { timeout };
        let frame = self.scope.capture(options).map_err(|error| match error {
            Error::Timeout(_) => Failure::Refused(match &settings.trigger {
                Some(trigger) => format!("no trigger within {} s", trigger.timeout_second),
                None => "the instrument has not finished the capture".into(),
            }),
            error => failure(error),
        })?;
        let trigger = &self.scope.config().trigger;
        let trigger = settings.trigger.as_ref().map(|_| trigger);
        Ok(waveforms(&frame, trigger, scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hantek6xx4_lib::protocol::{CAL_FLAG, CAL_WORDS};
    use hantek6xx4_lib::MockTransport;

    fn settings(numbers: &[u32], volt_per_div: f64, second_per_div: f64) -> pb::Capture {
        let channel = |number: &u32| pb::CaptureChannel {
            number: *number,
            volt_per_div,
        };
        pb::Capture {
            channels: numbers.iter().map(channel).collect(),
            second_per_div,
            trigger: None,
            function: String::new(),
        }
    }

    fn with_trigger(volt: f64, falling: bool) -> pb::Capture {
        pb::Capture {
            trigger: Some(pb::Trigger {
                channel: 2,
                volt,
                falling,
                timeout_second: 1.5,
            }),
            ..settings(&[1, 2], 0.5, 5e-4)
        }
    }

    #[track_caller]
    fn refused<R: std::fmt::Debug>(result: Result<R, Failure>, reason: &str) {
        match result {
            Err(Failure::Refused(text)) if text.contains(reason) => {}
            other => panic!("{other:?} instead of \"{reason}\""),
        }
    }

    const NEW: fn(f64) -> f64 = |_| COUNTS_PER_DIV;

    #[test]
    fn settings_become_those_of_the_instrument() {
        let (config, timeout) = translate(&with_trigger(1.0, true), NEW).unwrap();
        assert_eq!(config.channel_mask(), 0b0011);
        assert_eq!(config.timebase.label(), "500us");
        assert_eq!(config.channels[1].volts_per_div.label(), "500mV");
        let trigger = config.trigger;
        assert_eq!(
            (trigger.source, trigger.slope),
            (Channel::Ch2, Slope::Falling)
        );
        assert_eq!((trigger.sweep, trigger.level), (Sweep::Normal, 178));
        // 4096 samples of 2 us, the wait for the trigger and the overhead.
        assert_eq!(timeout, Duration::from_micros(8192 + 1_500_000 + 200_000));
        let (config, _) = translate(&settings(&[4], 1.0, 2e-7), NEW).unwrap();
        assert_eq!(config.trigger.source, Channel::Ch4);
        assert_eq!(config.trigger.sweep, Sweep::Auto);
    }

    #[test]
    fn every_step_of_the_instrument_is_found() {
        for index in 0..VoltsPerDiv::COUNT {
            let step = VoltsPerDiv::from_index(index).unwrap();
            assert_eq!(volts_per_div(step.volts()).unwrap(), step);
        }
        for index in 0..TimeBase::COUNT {
            let step = TimeBase::from_index(index).unwrap();
            assert_eq!(time_base(step.seconds_per_div()).unwrap(), step);
        }
    }

    #[test]
    fn what_the_instrument_cannot_do_is_refused() {
        refused(translate(&settings(&[5], 1.0, 1e-3), NEW), "no channel 5");
        refused(translate(&settings(&[0], 1.0, 1e-3), NEW), "no channel 0");
        refused(translate(&settings(&[], 1.0, 1e-3), NEW), "at least one");
        refused(translate(&settings(&[1], 0.3, 1e-3), NEW), "0.3 V per");
        refused(translate(&settings(&[1], 1.0, 3e-3), NEW), "0.003 s per");
        refused(translate(&settings(&[1], 1.0, 1.0), NEW), "16 s");
        refused(
            translate(&with_trigger(2.5, false), NEW),
            "between -2.56 V and 2.00 V",
        );
        refused(translate(&with_trigger(f64::NAN, false), NEW), "between");
    }

    /// The trigger is reported at sample 500, with an edge at `edge`.
    fn reported(edge: usize, sample_interval_ns: f64, slope: Slope) -> Option<usize> {
        let (before, after) = match slope {
            Slope::Rising => (104, 152),
            Slope::Falling => (152, 104),
        };
        let mut codes = vec![before; edge];
        codes.resize(1000, after);
        let frame = Frame {
            samples: [codes, vec![], vec![], vec![]],
            volts_per_div: [1.0; 4],
            zero_code: [ZERO; 4],
            counts_per_div: COUNTS_PER_DIV,
            sample_interval_ns,
            triggered: true,
            trigger_sample: Some(500),
        };
        let trigger = TriggerConfig {
            slope,
            ..Default::default()
        };
        trigger_sample(&frame, &trigger)
    }

    #[test]
    fn trigger_is_moved_to_the_edge() {
        for slope in [Slope::Rising, Slope::Falling] {
            // Distances that were measured on the instrument.
            assert_eq!(reported(500 - 244, 1.0, slope), Some(500 - 244));
            assert_eq!(reported(500 - 51, 4.0, slope), Some(500 - 51));
            assert_eq!(reported(500 + 7, 2000.0, slope), Some(500 + 7));
            // This edge is too far away to be the trigger.
            assert_eq!(reported(900, 1.0, slope), Some(500 - 230));
        }
    }

    #[test]
    fn scale_depends_on_the_revision_of_the_board() {
        assert_eq!(counts_per_div("V1.08", 21.1), COUNTS_PER_DIV);
        assert_eq!(counts_per_div("P1.06", 21.1), 21.1);
        assert_eq!(counts_per_div("", 21.1), COUNTS_PER_DIV);
    }

    /// An instrument with the PCB 1.08 whose samples are `codes`, again and
    /// again.
    fn mock(codes: &'static [u8]) -> MockTransport {
        let mut mock = MockTransport::new();
        mock.on_control_in(|request, value, length| {
            let words = |words: Vec<u16>| words.iter().flat_map(|w| w.to_le_bytes()).collect();
            match (request, value) {
                (0xB2, _) => vec![1; length],
                (0xA2, 0x1580) => {
                    let mut info = vec![0xff; length];
                    info[6..10].copy_from_slice(b"6000");
                    info[14..19].copy_from_slice(b"V1.08");
                    info[34..38].copy_from_slice(b"T123");
                    info
                }
                (0xA2, 0x1B00) => {
                    let mut table = vec![0x400; 289];
                    table[288] = 0xFACF;
                    words(table)
                }
                (0xA2, 0x1600) => {
                    let mut table = vec![0; CAL_WORDS];
                    table[CAL_WORDS - 1] = CAL_FLAG;
                    words(table)
                }
                _ => vec![0; length],
            }
        });
        mock.push_bulk_in([0x01, 0xd0].repeat(256));
        mock.on_bulk_in(move |_, length| match length {
            // The state says that everything is done, also the trigger.
            ..=512 => vec![0xff; length],
            _ => codes.iter().copied().cycle().take(length).collect(),
        });
        mock
    }

    #[test]
    fn samples_become_volts() {
        // One division above 0 V at 1 V per division, and one below.
        let mut scope = Scope::new(mock(&[152, 104])).unwrap();
        assert_eq!(scope.info().model, "6254BC (PCB V1.08)");
        assert_eq!(scope.info().serial_number, "T123");
        // 1 GSa/s, where the library would use another scale.
        let result = scope.capture(&settings(&[1], 1.0, 2e-7)).unwrap();
        assert_eq!(result.sample_interval_second, 1e-9);
        assert_eq!(result.trigger_sample, None);
        let [waveform] = &result.waveforms[..] else {
            panic!("{} channels", result.waveforms.len());
        };
        assert_eq!((waveform.channel, waveform.clipped), (1, false));
        for volt in &waveform.volt {
            assert!((volt.abs() - 24.0 / 25.0).abs() < 1e-6, "{volt}");
        }
    }

    #[test]
    fn clipped_signal_is_reported() {
        let mut scope = Scope::new(mock(&[128, 255])).unwrap();
        let result = scope.capture(&settings(&[1], 1.0, 1e-3)).unwrap();
        assert!(result.waveforms[0].clipped);
    }

    #[test]
    fn nothing_is_read_after_an_aborted_capture() {
        let mut mock = mock(&[128]);
        mock.on_bulk_in(|_, length| match length {
            ..=512 => vec![0xff; length],
            _ => vec![],
        });
        let mut scope = Scope::new(mock).unwrap();
        assert!(scope.read().is_ok());
        let result = scope.capture(&settings(&[1], 1.0, 1e-3));
        assert!(matches!(result, Err(Failure::Lost(_))), "{result:?}");
        // The instrument answers again, but the samples may be old.
        assert!(matches!(scope.read(), Err(Failure::Lost(_))));
        let result = scope.capture(&settings(&[1], 1.0, 1e-3));
        assert!(matches!(result, Err(Failure::Lost(_))), "{result:?}");
    }

    #[test]
    fn settings_are_only_applied_after_a_change() {
        let mut scope = Scope::new(mock(&[128])).unwrap();
        let mut writes = |second_per_div| {
            let before = scope.scope.transport().bulk_writes().len();
            scope.capture(&settings(&[1], 1.0, second_per_div)).unwrap();
            scope.scope.transport().bulk_writes().len() - before
        };
        let first = writes(1e-3);
        let same = writes(1e-3);
        assert!(same < first, "{same} instead of less than {first}");
        assert_eq!(writes(2e-3), first);
    }
}
