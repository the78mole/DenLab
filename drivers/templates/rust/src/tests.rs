//! Tests of the driver with a simulated instrument. CHANGE: let it behave the
//! way you have measured your instrument, including its quirks.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use super::*;

/// Resistance of the simulated load in ohms.
const LOAD: f64 = 10.0;

#[derive(Default)]
struct Instrument {
    values: HashMap<String, f64>,
    on: bool,
    /// "VOLT" or "CURR", empty if no protection has tripped.
    tripped: &'static str,
    locked: bool,
    /// Every line that arrived.
    received: Vec<String>,
    silent: bool,
    /// Command that has no effect.
    ignore: &'static str,
}

impl Instrument {
    fn ampere(&self) -> f64 {
        match self.on {
            true => (self.values["VOLT"] / LOAD).min(self.values["CURR"]),
            false => 0.0,
        }
    }

    fn answer(&mut self, line: &str) -> Option<String> {
        self.received.push(line.to_string());
        let (command, value) = line.split_once(' ').unwrap_or((line, ""));
        if self.silent || command == self.ignore {
            return None;
        }
        let ampere = self.ampere();
        match command {
            "*IDN?" => return Some("ExampleCorp,PS-3005,0123456789,1.0".into()),
            "OUTP?" => return Some(u8::from(self.on).to_string()),
            "MEAS:VOLT?" => return Some(format!("{:.3}", ampere * LOAD)),
            "MEAS:CURR?" => return Some(format!("{ampere:.4}")),
            "VOLT:PROT:TRIP?" => return Some(u8::from(self.tripped == "VOLT").to_string()),
            "CURR:PROT:TRIP?" => return Some(u8::from(self.tripped == "CURR").to_string()),
            "OUTP" => self.on = value == "ON",
            "OUTP:PROT:CLE" => self.tripped = "",
            "SYST:REM" => self.locked = true,
            "SYST:LOC" => self.locked = false,
            _ => match command.strip_suffix('?') {
                Some(name) => return Some(format!("{:.4}", self.values[name])),
                None => drop(self.values.insert(command.into(), value.parse().unwrap())),
            },
        }
        if self.ampere() * LOAD > self.values["VOLT:PROT"] {
            (self.on, self.tripped) = (false, "VOLT");
        } else if self.ampere() > self.values["CURR:PROT"] {
            (self.on, self.tripped) = (false, "CURR");
        }
        None
    }
}

fn serve(instrument: &Mutex<Instrument>, stream: TcpStream) -> std::io::Result<()> {
    for line in BufReader::new(stream.try_clone()?).lines() {
        let answer = instrument.lock().unwrap().answer(line?.trim());
        if let Some(answer) = answer {
            writeln!(&stream, "{answer}")?;
        }
    }
    Ok(())
}

fn config(port: &str) -> Config {
    // As the service sends it, so it also fits the next version of DenLab.
    let config = serde_json::json!({
        "name": "supply",
        "class": "PowerSupply",
        "state_dir": std::env::temp_dir(),
        "simulation": {},
        "connection": {"port": port},
    });
    serde_json::from_value(config).unwrap()
}

fn connect(instrument: Instrument) -> (Arc<Mutex<Instrument>>, MySupply, Connected) {
    let instrument = Arc::new(Mutex::new(instrument));
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = config(&format!("socket://{}", listener.local_addr().unwrap()));
    let simulated = instrument.clone();
    std::thread::spawn(move || {
        // An error only means that the driver has ended.
        let _ = serve(&simulated, listener.accept().unwrap().0);
    });
    let Ok((driver, info)) = MySupply::connect(&config) else {
        panic!("the driver does not connect");
    };
    (instrument, driver, info)
}

fn new() -> Instrument {
    let values = [
        ("VOLT", 20.0),
        ("CURR", 1.0),
        ("VOLT:PROT", 33.0),
        ("CURR:PROT", 5.5),
    ];
    Instrument {
        values: values.map(|(name, value)| (name.into(), value)).into(),
        ..Default::default()
    }
}

#[test]
fn values_are_checked_without_the_instrument() {
    let check = |volt, ampere| {
        MySupply::check(
            &config("missing"),
            Values {
                volt,
                ampere,
                ..Values::default()
            },
        )
    };
    assert_eq!(check(Some(30.0), Some(5.0)), Ok(()));
    assert_eq!(check(None, None), Ok(()));
    let error = check(Some(31.0), None).unwrap_err();
    assert_eq!(error, "31 V is more than the 30 V of the instrument");
    let error = check(None, Some(5.5)).unwrap_err();
    assert_eq!(error, "5.5 A is more than the 5 A of the instrument");
}

#[test]
fn ratings_are_known_without_the_instrument() {
    let ratings = MySupply::ratings(&config("missing")).unwrap();
    assert_eq!(
        (ratings.min_volt, ratings.max_volt),
        (Some(0.0), Some(30.0))
    );
    assert_eq!(
        (ratings.max_ampere, ratings.max_watt),
        (Some(5.0), Some(150.0))
    );
}

#[test]
fn connecting_and_reading_change_nothing() {
    let (instrument, mut driver, info) = connect(Instrument { on: true, ..new() });
    assert_eq!(info.model, "PS-3005");
    assert_eq!(info.serial_number, "0123456789");
    let state = driver.read().unwrap();
    assert!(state.output_on && !state.controls_locked);
    assert_eq!((state.set_volt, state.set_ampere), (20.0, 1.0));
    assert_eq!((state.volt, state.ampere), (10.0, 1.0));
    let received = &instrument.lock().unwrap().received;
    assert!(received.iter().all(|line| line.ends_with('?')));
}

#[test]
fn set_and_switch() {
    let (instrument, mut driver, _) = connect(new());
    driver.set(Some(5.0), Some(1.0)).unwrap();
    driver.set(Some(6.0), None).unwrap();
    driver.switch(true).unwrap();
    let state = driver.read().unwrap();
    assert!(state.output_on && state.controls_locked);
    assert_eq!((state.volt, state.ampere), (6.0, 0.6));
    assert!(instrument.lock().unwrap().locked);
    driver.switch(false).unwrap();
    assert!(!instrument.lock().unwrap().on);
    driver.release().unwrap();
    assert!(!driver.read().unwrap().controls_locked);
    assert!(!instrument.lock().unwrap().locked);
}

#[test]
fn protection_is_set_and_read_back() {
    let (instrument, mut driver, _) = connect(new());
    driver
        .set_protection(Some(12.0), Some(100.0), Some(10.0))
        .unwrap();
    assert_eq!(instrument.lock().unwrap().values["VOLT:PROT"], 12.0);
    assert_eq!(instrument.lock().unwrap().values["CURR:PROT"], 5.5);
    instrument.lock().unwrap().ignore = "VOLT:PROT";
    let result = driver.set_protection(Some(10.0), None, None);
    assert!(matches!(result, Err(Failure::Refused(_))));
}

#[test]
fn tripped_protection_is_reported_and_reset() {
    for (ovp, ocp, tripped) in [
        (4.0, 1.0, Protection::OverVoltage),
        (6.0, 0.4, Protection::OverCurrent),
    ] {
        let (_instrument, mut driver, _) = connect(new());
        driver.set(Some(5.0), None).unwrap();
        driver.set_protection(Some(ovp), Some(ocp), None).unwrap();
        assert!(matches!(driver.switch(true), Err(Failure::Refused(_))));
        assert_eq!(driver.read().unwrap().tripped(), tripped);
        driver.set_protection(Some(6.0), Some(1.0), None).unwrap();
        driver.switch(true).unwrap();
        assert_eq!(driver.read().unwrap().tripped(), Protection::Unspecified);
    }
}

#[test]
fn output_that_does_not_switch_is_reported() {
    for on in [true, false] {
        let (_instrument, mut driver, _) = connect(Instrument {
            on: !on,
            ignore: "OUTP",
            ..new()
        });
        assert!(matches!(driver.switch(on), Err(Failure::Refused(_))));
    }
}

#[test]
fn silent_instrument_counts_as_lost() {
    let (instrument, mut driver, _) = connect(new());
    instrument.lock().unwrap().silent = true;
    assert!(matches!(driver.read(), Err(Failure::Lost(_))));
}
