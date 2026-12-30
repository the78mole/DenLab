//! Template of a DenLab driver for a power supply with a serial interface.
//!
//! The example speaks SCPI, one command per line. `CHANGE` marks what is
//! different on your instrument. `denlab_core::driver` takes care of everything
//! else: the driver protocol, the sign of life and the switch-off function.

mod link;
#[cfg(test)]
mod tests;

use std::process::ExitCode;
use std::time::Instant;

use denlab_core::driver::{Config, Failure, PowerSupply, Values};
use denlab_core::protocol::{Connected, PowerSupplyState, Protection, Ratings, Regulation};
use denlab_core::setup::{Class, Connection};

use link::{Link, ANSWER_TIMEOUT};

/// CHANGE: how the answer to `*IDN?` starts.
const IDENTITY: &str = "ExampleCorp,PS-3005";
const BAUD_RATE: u32 = 115_200;

/// CHANGE: lowest set voltage of the instrument. Remove it and `min_volt` below if
/// you do not know it.
const LOWEST_VOLT: f64 = 0.0;
/// CHANGE: highest set values of the instrument.
const HIGHEST_VOLT: f64 = 30.0;
const HIGHEST_AMPERE: f64 = 5.0;
/// CHANGE: highest power in watts. Remove it and `max_watt` below if you do not
/// know it.
const HIGHEST_WATT: f64 = 150.0;

/// CHANGE: highest thresholds of the instrument for OVP and OCP.
const HIGHEST_OVP: f64 = 33.0;
const HIGHEST_OCP: f64 = 5.5;

type Outcome<T> = Result<T, Failure>;

struct MySupply {
    link: Link,
    locked: bool,
}

impl PowerSupply for MySupply {
    /// CHANGE: smallest step of the set values in volts and amperes.
    const RESOLUTION: (f64, f64) = (0.01, 0.001);

    /// CHANGE: remove this and `check` if you do not know what the instrument
    /// accepts.
    const CHECKS_VALUES: bool = true;

    /// Checks set values without the instrument, while a test is edited.
    fn check(_config: &Config, values: Values) -> Result<(), String> {
        for (value, highest, unit) in [
            (values.volt, HIGHEST_VOLT, "V"),
            (values.ampere, HIGHEST_AMPERE, "A"),
        ] {
            if let Some(value) = value.filter(|value| *value > highest) {
                return Err(format!(
                    "{value} {unit} is more than the {highest} {unit} of the instrument"
                ));
            }
        }
        Ok(())
    }

    /// States what the output can do. DenLab rejects everything beyond it.
    ///
    /// CHANGE: `limits_power: true` if the instrument lowers the voltage or the
    /// current by itself at its highest power. Switching off does not count.
    fn ratings(_config: &Config) -> Option<Ratings> {
        Some(Ratings {
            min_volt: Some(LOWEST_VOLT),
            max_volt: Some(HIGHEST_VOLT),
            max_ampere: Some(HIGHEST_AMPERE),
            max_watt: Some(HIGHEST_WATT),
            ..Ratings::default()
        })
    }

    /// Opens the connection. This must not change anything on the instrument.
    fn connect(config: &Config) -> Outcome<(Self, Connected)> {
        // CHANGE: to support `serial_number` and `usb_slot` too, search the USB
        // devices for them.
        let Some(Connection::Port(port)) = &config.connection else {
            return Err(Failure::Refused(
                "the setup must name the port of the instrument".into(),
            ));
        };
        let mut link = Link::open(port, BAUD_RATE)?;
        link.send("*IDN?")?;
        // A driver that ran before may have left answers behind. After this
        // loop, every answer belongs to the last question.
        let started = Instant::now();
        let identity = loop {
            let line = link.receive()?;
            if line.starts_with(IDENTITY) {
                break line;
            }
            if line.contains(',') || started.elapsed() > ANSWER_TIMEOUT {
                return Err(Failure::Lost(format!(
                    "the instrument is {line:?} and not {IDENTITY:?}"
                )));
            }
        };
        let mut parts = identity.split(',').map(str::to_string);
        let mut next = || parts.next().unwrap_or_default();
        let info = Connected {
            manufacturer: next(),
            model: next(),
            serial_number: next(),
            // CHANGE: does the output stay on if the cable is pulled? Try it.
            // Say true as long as you do not know.
            output_stays_on: true,
            ..Connected::default()
        };
        let locked = false;
        Ok((Self { link, locked }, info))
    }

    /// Reads everything. The service calls this about 10 times per second.
    fn read(&mut self) -> Outcome<PowerSupplyState> {
        let output_on = self.flag("OUTP?")?;
        let tripped = if self.flag("VOLT:PROT:TRIP?")? {
            Protection::OverVoltage
        } else if self.flag("CURR:PROT:TRIP?")? {
            Protection::OverCurrent
        } else {
            Protection::Unspecified
        };
        Ok(PowerSupplyState {
            output_on,
            set_volt: self.number("VOLT?")?,
            set_ampere: self.number("CURR?")?,
            volt: self.number("MEAS:VOLT?")?,
            ampere: self.number("MEAS:CURR?")?,
            // CHANGE: constant voltage or current, if the instrument can tell it.
            regulation: Regulation::Unspecified.into(),
            tripped: tripped.into(),
            controls_locked: self.locked,
            ..PowerSupplyState::default()
        })
    }

    /// Sets the given values. DenLab then reads them back and compares.
    fn set(&mut self, volt: Option<f64>, ampere: Option<f64>) -> Outcome<()> {
        self.lock()?;
        if let Some(volt) = volt {
            self.link.send(&format!("VOLT {volt:.3}"))?;
        }
        if let Some(ampere) = ampere {
            self.link.send(&format!("CURR {ampere:.4}"))?;
        }
        Ok(())
    }

    /// Sets OVP, OCP and OPP. DenLab calls this before switching on.
    ///
    /// DenLab does not read them back, so this has to. The example has no OPP
    /// and ignores it.
    fn set_protection(
        &mut self,
        volt: Option<f64>,
        ampere: Option<f64>,
        _watt: Option<f64>,
    ) -> Outcome<()> {
        self.lock()?;
        if let Some(volt) = volt {
            self.set_threshold("VOLT:PROT", volt.min(HIGHEST_OVP), Self::RESOLUTION.0)?;
        }
        if let Some(ampere) = ampere {
            self.set_threshold("CURR:PROT", ampere.min(HIGHEST_OCP), Self::RESOLUTION.1)?;
        }
        Ok(())
    }

    /// Switches the output and only returns when the instrument confirms it.
    fn switch(&mut self, on: bool) -> Outcome<()> {
        // Switching off comes first. It does not wait for anything else.
        if on {
            self.lock()?;
            // CHANGE: does a protection work again after it has tripped? Try it.
            self.link.send("OUTP:PROT:CLE")?;
        }
        let state = if on { "ON" } else { "OFF" };
        self.link.send(&format!("OUTP {state}"))?;
        if self.flag("OUTP?")? != on {
            let reason = format!("the output did not switch {}", state.to_lowercase());
            return Err(Failure::Refused(reason));
        }
        Ok(())
    }

    /// Unlocks the controls on the instrument.
    fn release(&mut self) -> Outcome<()> {
        self.link.send("SYST:LOC")?;
        self.locked = false;
        Ok(())
    }
}

impl MySupply {
    fn lock(&mut self) -> Outcome<()> {
        if !self.locked {
            self.link.send("SYST:REM")?;
            self.locked = true;
        }
        Ok(())
    }

    fn set_threshold(&mut self, command: &str, value: f64, resolution: f64) -> Outcome<()> {
        self.link.send(&format!("{command} {value:.3}"))?;
        let actual = self.number(&format!("{command}?"))?;
        if (actual - value).abs() > resolution * 0.51 {
            return Err(Failure::Refused(format!(
                "{command} is {actual} instead of {value}"
            )));
        }
        Ok(())
    }

    fn flag(&mut self, question: &str) -> Outcome<bool> {
        match self.link.ask(question)?.as_str() {
            "0" => Ok(false),
            "1" => Ok(true),
            answer => Err(unexpected(answer, question)),
        }
    }

    fn number(&mut self, question: &str) -> Outcome<f64> {
        let answer = self.link.ask(question)?;
        match answer.parse::<f64>() {
            Ok(number) if number.is_finite() => Ok(number),
            _ => Err(unexpected(&answer, question)),
        }
    }
}

fn unexpected(answer: &str, question: &str) -> Failure {
    Failure::Lost(format!("unexpected answer {answer:?} to {question}"))
}

fn main() -> ExitCode {
    match std::env::args().next_back().as_deref() {
        Some(mode @ ("run" | "switch-off" | "check")) => {
            denlab_core::driver::main::<MySupply>(Class::PowerSupply, mode)
        }
        _ => {
            eprintln!("Usage: run | switch-off | check. The service of DenLab starts the drivers.");
            ExitCode::FAILURE
        }
    }
}
