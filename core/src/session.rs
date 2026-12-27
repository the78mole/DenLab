//! Makes a test of a recorded session.
//!
//! @relation(TST-005, scope=file)

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::recording::{header, Lines};
use crate::setup::{Setup, DUT};
use crate::test_file::{Event, Kind, Signal, Step, Test, Transition};
use crate::units::{Ampere, Second, Volt};

/// What a recording says about one instrument.
#[derive(Default)]
struct Session {
    /// Time and content of the first measurement.
    first: Option<(u64, Value)>,
    /// Actions that were carried out, by number.
    actions: BTreeMap<u64, Value>,
    tripped: Option<String>,
}

/// Makes a test with one step of a recording. It contains what was done, not
/// what was measured: only a person can say which values are expected. The
/// notes say what the test does not contain.
pub fn to_test(recording: File) -> Result<(Test, Vec<String>), String> {
    let mut reader = BufReader::new(recording);
    let header = header(&mut reader).map_err(|e| e.to_string())?;
    let started = millis(&header["started"])?;
    let setup = Setup::parse(header["setup"]["text"].as_str().unwrap_or_default())
        .map_err(|e| format!("the setup in the recording{e}"))?;
    // In milliseconds since the start. The recording may have begun during a
    // measurement.
    let since = |time: &Value| Ok::<_, String>(millis(time)?.saturating_sub(started));
    let seconds = |ms: u64| Second(ms as f64 / 1000.0);

    let mut sessions = BTreeMap::<String, Session>::new();
    let mut notes = Vec::new();
    let mut end = 0;
    let mut open = BTreeMap::new();
    for line in Lines(reader) {
        let mut line = line.map_err(|e: io::Error| e.to_string())?;
        if !line["measurement"].is_null() {
            let measurement = line["measurement"].take();
            let time = since(&measurement["time"])?;
            end = end.max(time);
            let session = sessions.entry(name(&measurement)).or_default();
            let tripped = measurement["tripped"].as_str().map(str::to_string);
            if let Some(protection) = tripped.as_ref().filter(|_| tripped != session.tripped) {
                notes.push(format!(
                    "{protection} of {} had switched off the output at {}, the test does not contain that",
                    name(&measurement),
                    seconds(time)
                ));
            }
            session.tripped = tripped;
            if session
                .first
                .as_ref()
                .is_none_or(|(first, _)| time < *first)
            {
                session.first = Some((time, measurement));
            }
        } else if let Some(number) = line["event"]["number"].as_u64() {
            let event = line["event"].take();
            end = end.max(since(&event["time"])?);
            open.insert(number, event);
        } else if let Some(number) = line["result"]["number"].as_u64() {
            // Otherwise it began before the recording.
            if let Some(event) = open.get_mut(&number) {
                event["result"] = line["result"]["result"].take();
                event["error"] = line["result"]["error"].take();
            }
        } else if !line["stopped"].is_null() {
            end = end.max(since(&line["stopped"])?);
        }
    }
    for (number, event) in open {
        let action = event["action"].as_str().unwrap_or_default();
        let (name, time) = (name(&event), seconds(since(&event["time"])?));
        let reason = event["error"].as_str().unwrap_or("the result is unknown");
        match action {
            "disconnected" => notes.push(format!(
                "the connection to {name} was lost at {time}, the test does not contain that: {reason}"
            )),
            "set" | "on" | "off" if event["result"] == "ok" => {
                let session = sessions.entry(name).or_default();
                session.actions.insert(number, event);
            }
            "set" | "on" | "off" => notes.push(format!(
                "\"{action}\" of {name} at {time} was left out, it was not carried out: {reason}"
            )),
            _ => {}
        }
    }

    let mut signals = BTreeMap::new();
    for (name, session) in &sessions {
        if !setup.instruments.contains_key(name) {
            return Err(format!("the setup in the recording has no {name}"));
        }
        let events = events(session, since)?;
        // One that was off all the time did nothing at the device under test.
        if events.iter().all(|e| e.output != Some(true)) {
            continue;
        }
        signals.insert(name.clone(), signal(name, events, &setup));
    }
    if signals.is_empty() {
        return Err("no output was on in the recording".into());
    }
    let id = header["id"].as_str().unwrap_or_default();
    let test = Test {
        name: format!("Recording {id}"),
        steps: vec![Step {
            name: "Recorded session".into(),
            duration: seconds(end.max(1)),
            signals,
        }],
    };
    if let Err(error) = test.check(&setup) {
        notes.push(format!("the test must still be changed: {error}"));
    }
    Ok((test, notes))
}

fn name(value: &Value) -> String {
    value["instrument"].as_str().unwrap_or_default().to_string()
}

fn millis(time: &Value) -> Result<u64, String> {
    let text = time.as_str().unwrap_or_default();
    let time = humantime::parse_rfc3339(text).map_err(|e| format!("\"{text}\": {e}"))?;
    let time = time.duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?;
    Ok(time.as_millis() as u64)
}

/// The state at the beginning, then every action. Those within the same
/// millisecond become one event.
fn events(
    session: &Session,
    since: impl Fn(&Value) -> Result<u64, String>,
) -> Result<Vec<Event>, String> {
    let mut events = BTreeMap::<u64, Event>::new();
    let mut actions = Vec::new();
    for action in session.actions.values() {
        actions.push((since(&action["time"])?, action));
    }
    // Numbers are given before the time, so two can be in the wrong order.
    actions.sort_by_key(|(time, _)| *time);
    if let Some((time, state)) = &session.first {
        let before = actions.first().is_none_or(|(first, _)| time < first);
        let output_on = match before {
            true => state["output_on"] == true,
            // It has only been measured after the first action.
            false => actions[0].1["action"] == "off",
        };
        events.insert(
            0,
            Event {
                voltage: state["set_volt"].as_f64().map(Volt),
                current_limit: state["set_ampere"].as_f64().map(Ampere),
                output: Some(output_on),
                ..Default::default()
            },
        );
    }
    for (time, action) in actions {
        let event = events.entry(time).or_default();
        event.at = Second(time as f64 / 1000.0);
        event.transition = Transition::Step;
        match action["action"].as_str() {
            Some("on") => event.output = Some(true),
            Some("off") => event.output = Some(false),
            _ => {
                let new = action["volt"].as_f64().map(Volt);
                event.voltage = new.or(event.voltage);
                let new = action["ampere"].as_f64().map(Ampere);
                event.current_limit = new.or(event.current_limit);
            }
        }
    }
    Ok(events.into_values().collect())
}

/// The signal at the device under test, or at the instrument if the setup does
/// not say what is connected.
fn signal(name: &str, events: Vec<Event>, setup: &Setup) -> Signal {
    let at_dut = |own: &str| {
        let own = format!("{name}.{own}");
        let net = setup.connections.values().find(|net| net.contains(&own))?;
        let dut = format!("{DUT}.");
        net.iter().find(|t| t.starts_with(&dut)).cloned()
    };
    let (hi, lo) = match (at_dut("+"), at_dut("-")) {
        (Some(hi), Some(lo)) => (hi, lo),
        _ => (format!("{name}.+"), format!("{name}.-")),
    };
    let mut signal = Signal {
        kind: Kind::DcSupply,
        hi,
        lo,
        instrument: None,
        events,
    };
    if signal.instrument(setup).is_err() {
        signal.instrument = Some(name.to_string());
    }
    signal
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SETUP: &str = "
instruments:
  main: {class: PowerSupply, driver: simulated}
  relay: {class: PowerSupply, driver: simulated}
  idle: {class: PowerSupply, driver: simulated}
connections:
  vin: [main.+, dut.VIN]
  ground: [main.-, relay.-, dut.GND]
";

    fn time(ms: u32) -> String {
        format!("2026-12-27T00:00:{:02}.{:03}Z", ms / 1000, ms % 1000)
    }

    fn measured(ms: u32, name: &str, on: bool, volt: f64, tripped: Option<&str>) -> Value {
        json!({"measurement": {"instrument": name, "time": time(ms), "output_on": on,
            "set_volt": volt, "set_ampere": 0.5, "tripped": tripped}})
    }

    fn done(number: u32, ms: u32, name: &str, action: &str, volt: Option<f64>) -> Value {
        json!({"event": {"number": number, "time": time(ms), "instrument": name,
            "action": action, "volt": volt, "result": "unknown", "error": null}})
    }

    fn converted(lines: &[Value]) -> Result<(Test, Vec<String>), String> {
        let header = json!({"format": "denlab-recording", "version": 1, "id": "7",
            "started": time(0), "setup": {"text": SETUP}});
        let mut text = format!("{header}\n");
        for line in lines {
            text += &format!("{line}\n");
            if line["event"]["result"] == "unknown" {
                let result = json!({"number": line["event"]["number"], "result": "ok"});
                text += &format!("{}\n", json!({ "result": result }));
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("7.jsonl");
        std::fs::write(&path, text).unwrap();
        to_test(File::open(path).unwrap())
    }

    /// @relation(TST-005, scope=function)
    #[test]
    fn actions_become_events_at_the_device_under_test() {
        let (test, notes) = converted(&[
            measured(50, "main", false, 3.0, None),
            measured(60, "relay", true, 24.0, None),
            measured(70, "idle", false, 1.0, None),
            done(1, 1000, "main", "set", Some(5.0)),
            done(2, 2000, "main", "on", None),
            done(3, 2000, "main", "set", Some(6.0)),
            measured(3000, "main", true, 6.0, None),
            done(4, 4500, "main", "off", None),
            json!({"stopped": time(5250)}),
        ])
        .unwrap();
        assert_eq!(notes, [] as [String; 0]);
        let step = &test.steps[0];
        assert_eq!(step.duration, Second(5.25));
        let names: Vec<_> = step.signals.keys().collect();
        assert_eq!(names, ["main", "relay"]);
        let main = &step.signals["main"];
        assert_eq!((&*main.hi, &*main.lo), ("dut.VIN", "dut.GND"));
        assert_eq!(main.instrument, None);
        // The setup does not say where its positive terminal is connected.
        assert_eq!(step.signals["relay"].hi, "relay.+");
        let settings = |time| {
            let now = main.settings(time);
            (now.volt.unwrap(), now.ampere.unwrap(), now.output_on)
        };
        assert_eq!(settings(0.5), (3.0, 0.5, false));
        assert_eq!(settings(1.0), (5.0, 0.5, false));
        assert_eq!(settings(2.0), (6.0, 0.5, true));
        assert_eq!(settings(4.5), (6.0, 0.5, false));
        assert_eq!(main.events.len(), 4);
    }

    #[test]
    fn what_the_test_does_not_contain_is_noted() {
        let mut failed = done(1, 1000, "main", "set", Some(90.0));
        failed["event"]["result"] = "failed".into();
        failed["event"]["error"] = "above the limit".into();
        let (test, notes) = converted(&[
            measured(50, "main", true, 5.0, None),
            failed,
            measured(2000, "main", false, 5.0, Some("OVP")),
            measured(2100, "main", false, 5.0, Some("OVP")),
            done(2, 3000, "main", "disconnected", None),
        ])
        .unwrap();
        assert_eq!(test.steps[0].signals["main"].events.len(), 1);
        assert_eq!(notes.len(), 3, "{notes:?}");
        assert!(notes[0].contains("OVP of main") && notes[0].contains("2 s"));
        assert!(notes[1].contains("above the limit"));
        assert!(notes[2].contains("connection to main was lost"));
    }

    #[test]
    fn output_that_was_measured_late_was_on_before_it_was_switched_off() {
        let (test, _) = converted(&[
            done(1, 20, "main", "off", None),
            measured(90, "main", false, 5.0, None),
        ])
        .unwrap();
        let main = &test.steps[0].signals["main"];
        assert!(main.settings(0.0).output_on);
        assert!(!main.settings(0.02).output_on);
    }

    #[test]
    fn recording_without_use_is_an_error() {
        let error = converted(&[measured(0, "main", false, 1.0, None)]).unwrap_err();
        assert!(error.contains("no output was on"), "{error}");
    }
}
