//! Driver "simulated": a simulated power supply with an ohmic load.
//! [`crate::mock_scope`] is the one for an oscilloscope.
//!
//! The simulated instrument is a file. It keeps its state when the driver
//! ends, like a real power supply keeps its output on. A second file makes the
//! instrument fail, see [`fault`].
//!
//! @relation(INS-011, scope=file)

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::driver::{self, Config, Failure, PowerSupply};
use crate::mock_scope;
use crate::protocol as pb;
use crate::setup::Class;

/// Runs the driver for the class of the instrument.
pub fn main(mode: &str) -> ExitCode {
    match driver::config() {
        Ok(config) if config.class == Class::Oscilloscope => {
            driver::oscilloscope::<mock_scope::Simulated>(mode)
        }
        // It also says what is wrong with the configuration.
        _ => driver::main::<Simulated>(Class::PowerSupply, mode),
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Instrument {
    pub output_on: bool,
    pub set_volt: f64,
    pub set_ampere: f64,
    pub ovp_volt: Option<f64>,
    pub ocp_ampere: Option<f64>,
    pub opp_watt: Option<f64>,
    pub tripped: Option<Trip>,
    pub controls_locked: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub enum Trip {
    Ovp,
    Ocp,
    Opp,
}

/// File of the simulated instrument `name`.
pub fn file(state_dir: &Path, name: &str) -> PathBuf {
    state_dir.join("simulated").join(format!("{name}.json"))
}

/// File that makes the instrument `name` fail while it exists. It contains
/// `hang` (does not answer), `lost` (connection lost), `ignore-set` (accepts
/// set values, but does not apply them) or `crash` (the driver crashes).
pub fn fault(state_dir: &Path, name: &str) -> PathBuf {
    file(state_dir, name).with_extension("fault")
}

/// Fails as the file says, see [`fault`].
pub(crate) fn fail(fault: &Path) -> Result<(), Failure> {
    match std::fs::read_to_string(fault).as_deref().map(str::trim) {
        Ok("hang") => loop {
            std::thread::sleep(Duration::from_secs(60));
        },
        Ok("crash") => std::process::abort(),
        Ok("lost") => Err(Failure::Lost("the instrument does not answer".into())),
        _ => Ok(()),
    }
}

impl Instrument {
    /// State of the instrument. One that was never used is switched off.
    pub fn load(path: &Path) -> Result<Self, String> {
        match std::fs::read(path) {
            Ok(json) => serde_json::from_slice(&json).map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.to_string()),
        }
    }

    pub fn store(&self, path: &Path) -> Result<(), String> {
        std::fs::create_dir_all(path.parent().expect("the file is in a folder"))
            .map_err(|e| e.to_string())?;
        let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&temporary, serde_json::to_vec(self).unwrap()).map_err(|e| e.to_string())?;
        // On Windows, this fails while another process reads the file.
        for _ in 0..100 {
            if std::fs::rename(&temporary, path).is_ok() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Err(format!("cannot write {}", path.display()))
    }

    /// Voltage and current at the output with a load of `ohm`, and whether the
    /// current is limited. Trips OVP, OCP and OPP.
    fn measure(&mut self, ohm: Option<f64>) -> (f64, f64, bool) {
        if !self.output_on {
            return (0.0, 0.0, false);
        }
        let wanted = ohm.map_or(0.0, |ohm| self.set_volt / ohm);
        // A set voltage of 0 V at 0 Ohm would be NaN.
        let limited = wanted > self.set_ampere;
        let (volt, ampere) = match ohm {
            Some(ohm) if limited => (self.set_ampere * ohm, self.set_ampere),
            _ => (self.set_volt, if wanted.is_finite() { wanted } else { 0.0 }),
        };
        if self.ovp_volt.is_some_and(|limit| volt > limit) {
            self.tripped = Some(Trip::Ovp);
        } else if self.ocp_ampere.is_some_and(|limit| ampere > limit) {
            self.tripped = Some(Trip::Ocp);
        } else if self.opp_watt.is_some_and(|limit| volt * ampere > limit) {
            self.tripped = Some(Trip::Opp);
        } else {
            return (volt, ampere, limited);
        }
        self.output_on = false;
        (0.0, 0.0, false)
    }
}

pub struct Simulated {
    path: PathBuf,
    fault: PathBuf,
    load: Option<f64>,
}

impl Simulated {
    fn access(&self) -> Result<Instrument, Failure> {
        fail(&self.fault)?;
        Instrument::load(&self.path).map_err(Failure::Lost)
    }

    fn change(&self, change: impl FnOnce(&mut Instrument)) -> Result<(), Failure> {
        let mut instrument = self.access()?;
        instrument.controls_locked = true;
        change(&mut instrument);
        instrument.store(&self.path).map_err(Failure::Lost)
    }
}

impl PowerSupply for Simulated {
    const RESOLUTION: (f64, f64) = (0.001, 0.0001);
    /// It accepts every value.
    const CHECKS_VALUES: bool = true;

    fn connect(config: &Config) -> Result<(Self, pb::Connected), Failure> {
        let simulated = Self {
            path: file(&config.state_dir, &config.name),
            fault: fault(&config.state_dir, &config.name),
            load: config.simulation.load.map(|load| load.0),
        };
        // The switch-off function opens a connection of its own, which works
        // although the driver hangs or has crashed.
        let fault = std::fs::read_to_string(&simulated.fault).unwrap_or_default();
        if matches!(fault.trim(), "hang" | "crash") {
            return Ok((
                Self {
                    fault: PathBuf::new(),
                    ..simulated
                },
                info(),
            ));
        }
        simulated.access()?;
        Ok((simulated, info()))
    }

    fn read(&mut self) -> Result<pb::PowerSupplyState, Failure> {
        let mut instrument = self.access()?;
        let before = instrument.clone();
        let (volt, ampere, limited) = instrument.measure(self.load);
        if instrument != before {
            instrument.store(&self.path).map_err(Failure::Lost)?;
        }
        let regulation = match (instrument.output_on, limited) {
            (false, _) => pb::Regulation::Unspecified,
            (true, false) => pb::Regulation::ConstantVoltage,
            (true, true) => pb::Regulation::ConstantCurrent,
        };
        let tripped = match instrument.tripped {
            None => pb::Protection::Unspecified,
            Some(Trip::Ovp) => pb::Protection::OverVoltage,
            Some(Trip::Ocp) => pb::Protection::OverCurrent,
            Some(Trip::Opp) => pb::Protection::OverPower,
        };
        Ok(pb::PowerSupplyState {
            output_on: instrument.output_on,
            set_volt: instrument.set_volt,
            set_ampere: instrument.set_ampere,
            volt,
            ampere,
            regulation: regulation.into(),
            tripped: tripped.into(),
            controls_locked: instrument.controls_locked,
        })
    }

    fn set(&mut self, volt: Option<f64>, ampere: Option<f64>) -> Result<(), Failure> {
        if std::fs::read_to_string(&self.fault).is_ok_and(|f| f.trim() == "ignore-set") {
            return Ok(());
        }
        self.change(|instrument| {
            instrument.set_volt = volt.unwrap_or(instrument.set_volt);
            instrument.set_ampere = ampere.unwrap_or(instrument.set_ampere);
        })
    }

    fn set_protection(
        &mut self,
        volt: Option<f64>,
        ampere: Option<f64>,
        watt: Option<f64>,
    ) -> Result<(), Failure> {
        self.change(|instrument| {
            instrument.ovp_volt = volt.or(instrument.ovp_volt);
            instrument.ocp_ampere = ampere.or(instrument.ocp_ampere);
            instrument.opp_watt = watt.or(instrument.opp_watt);
        })
    }

    fn switch(&mut self, on: bool) -> Result<(), Failure> {
        self.change(|instrument| {
            instrument.output_on = on;
            if on {
                instrument.tripped = None;
            }
        })
    }

    fn release(&mut self) -> Result<(), Failure> {
        self.change(|instrument| instrument.controls_locked = false)
    }

    /// @relation(TST-016, scope=function)
    fn simulate(&mut self, load_ohm: Option<f64>) -> Result<(), Failure> {
        self.load = load_ohm;
        Ok(())
    }
}

fn info() -> pb::Connected {
    pb::Connected {
        manufacturer: "DenLab".into(),
        model: "Simulated power supply".into(),
        serial_number: String::new(),
        output_stays_on: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(set_volt: f64, set_ampere: f64) -> Instrument {
        Instrument {
            output_on: true,
            set_volt,
            set_ampere,
            ..Default::default()
        }
    }

    #[test]
    fn load_determines_the_current() {
        assert_eq!(on(5.0, 1.0).measure(Some(10.0)), (5.0, 0.5, false));
        assert_eq!(on(5.0, 0.1).measure(Some(10.0)), (1.0, 0.1, true));
        assert_eq!(on(5.0, 1.0).measure(None), (5.0, 0.0, false));
        assert_eq!(on(0.0, 1.0).measure(Some(0.0)), (0.0, 0.0, false));
        assert_eq!(Instrument::default().measure(Some(10.0)), (0.0, 0.0, false));
    }

    #[test]
    fn protection_switches_off() {
        let mut instrument = on(5.0, 1.0);
        instrument.ovp_volt = Some(4.0);
        assert_eq!(instrument.measure(None), (0.0, 0.0, false));
        assert_eq!(instrument.tripped, Some(Trip::Ovp));
        assert!(!instrument.output_on);
    }
}
