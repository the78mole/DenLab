//! Makes a test of a recorded session.
//!
//! @relation(TST-005, scope=file)

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{self, BufReader};
use std::time::UNIX_EPOCH;

use serde_json::Value;

use crate::recording::{header, read_lines, Events, Lines};
use crate::setup::{Class, Setup, DUT};
use crate::test_file::{Event, Kind, Signal, Step, Test, Transition};
use crate::units::{Ampere, Second, Volt};

/// What a recording says about one instrument.
#[derive(Default)]
struct Session {
    /// Time and content of the first measurement.
    first: Option<(u64, Value)>,
    /// Actions that were carried out, in their order.
    actions: Vec<(u64, Value)>,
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
    let mut holding = BTreeSet::new();
    let measured = |measurement: Value| {
        let time = since(&measurement["time"]).map_err(io::Error::other)?;
        end = end.max(time);
        if measurement["held"].is_object() {
            holding.insert(name(&measurement));
        }
        let session = sessions.entry(name(&measurement)).or_default();
        let tripped = measurement["tripped"].as_str().map(str::to_string);
        // Instruments still report what happened before the recording.
        let new = session.first.is_some() && tripped != session.tripped;
        if let Some(protection) = tripped.as_ref().filter(|_| new) {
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
        Ok(())
    };
    // The lines are in the order of time. Numbers may not be.
    let Events { events, stopped } =
        read_lines(Lines(reader), measured).map_err(|e| e.to_string())?;
    for event in &events {
        end = end.max(since(&event["time"])?);
    }
    if !stopped.is_null() {
        end = end.max(since(&stopped)?);
    }
    if stopped.is_null() {
        notes.push(format!(
            "the recording has no end, it is still running or was interrupted. The test ends at {}",
            seconds(end)
        ));
    }
    for event in events {
        let action = event["action"].as_str().unwrap_or_default();
        let at = since(&event["time"])?;
        let (name, time) = (name(&event), seconds(at));
        let reason = event["error"].as_str().unwrap_or("the result is unknown");
        match action {
            "disconnected" => notes.push(format!(
                "the connection to {name} was lost at {time}, the test does not contain that: {reason}"
            )),
            // @relation(INS-023, scope=line)
            "hold" if event["result"] == "ok" => {
                holding.insert(name);
            }
            "set" | "on" | "off" if event["result"] == "ok" => {
                let session = sessions.entry(name).or_default();
                session.actions.push((at, event));
            }
            "set" | "hold" | "on" | "off" => notes.push(format!(
                "\"{action}\" of {name} at {time} was left out, it was not carried out: {reason}"
            )),
            _ => {}
        }
    }

    let mut signals = BTreeMap::new();
    for (name, session) in &sessions {
        let Some(output) = setup.outputs.get(name) else {
            return Err(format!("the setup in the recording has no {name}"));
        };
        if !output.class.is_a(Class::PowerSupply) {
            notes.push(format!(
                "{name} is a {}. Tests cannot use it yet, so its signals are missing in the test",
                output.class
            ));
            continue;
        }
        if holding.contains(name) {
            notes.push(format!(
                "{name} was set to hold a current. Tests cannot do that yet, so its signals are missing in the test"
            ));
            continue;
        }
        if switched_off_unseen(session) {
            notes.push(format!(
                "{name} was switched off before it was measured, it may have been on until then, the test does not contain that"
            ));
        }
        let (events, guessed) = events_of(session);
        // One that was off all the time did nothing at the device under test.
        if events.iter().all(|e| e.output != Some(true)) {
            continue;
        }
        if guessed {
            notes.push(format!(
                "{name} was already on and was set before it was measured, so its values at the beginning are not known"
            ));
        }
        signals.insert(name.clone(), signal(name, events, &setup));
    }
    if signals.is_empty() {
        let reason = "no output was on in the recording that a test can use";
        return Err([&[reason.to_string()], &notes[..]].concat().join("; "));
    }
    let id = header["id"].as_str().unwrap_or_default();
    let test = Test {
        name: format!("Recording {id}"),
        steps: vec![Step {
            name: "Recorded session".into(),
            duration: seconds(end.max(1)),
            signals,
            wait_until: Vec::new(),
            captures: BTreeMap::new(),
            expected: Vec::new(),
            model: None,
            variants: Default::default(),
        }],
    };
    if let Err(error) = test.check(&setup) {
        notes.push(format!("the test must still be changed: {error}"));
    }
    // They contain texts of drivers, which must not control the terminal.
    let notes = notes.iter().map(|n| n.replace(char::is_control, " "));
    Ok((test, notes.collect()))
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
/// millisecond become one event. Also returns whether the output was on at the
/// beginning with values that are not known.
fn events_of(session: &Session) -> (Vec<Event>, bool) {
    let mut events = BTreeMap::<u64, Event>::new();
    let mut guessed = false;
    if let Some((measured, state)) = &session.first {
        // What was done before the first measurement has already changed it.
        let before = || {
            let actions = session.actions.iter();
            actions
                .take_while(|(time, _)| time <= measured)
                .map(|(_, action)| action)
        };
        // Nobody knows whether one was on that was switched off before the
        // first measurement. The test must not switch on what may have been off.
        let output_on = match before().find(|action| action["action"] != "set") {
            Some(_) => false,
            None => state["output_on"] == true,
        };
        let was_set = |what: &str| before().any(|action| !action[what].is_null());
        let (volt_set, ampere_set) = (was_set("volt"), was_set("ampere"));
        guessed = output_on && (volt_set || ampere_set);
        // While the output is off, the values do not matter.
        let value = |what: &str, was_set: bool| match was_set && !output_on {
            true => None,
            false => state[what].as_f64(),
        };
        events.insert(
            0,
            Event {
                voltage: value("set_volt", volt_set).map(Volt),
                current_limit: value("set_ampere", ampere_set).map(Ampere),
                output: Some(output_on),
                ..Default::default()
            },
        );
    }
    for (time, action) in &session.actions {
        let event = events.entry(*time).or_default();
        event.at = Second(*time as f64 / 1000.0);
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
    let mut events: Vec<Event> = events.into_values().collect();
    without_unused(&mut events);
    (events, guessed)
}

/// Whether the first thing that switched the output was "off", before anything
/// was measured.
fn switched_off_unseen(session: &Session) -> bool {
    let Some((measured, _)) = &session.first else {
        return false;
    };
    let mut before = session
        .actions
        .iter()
        .take_while(|(time, _)| time <= measured);
    before
        .find(|(_, action)| action["action"] != "set")
        .is_some_and(|(_, action)| action["action"] == "off")
}

/// Removes values at the beginning that were changed again before the output was
/// on. They never reached the device under test, and they may be above a limit:
/// nobody has checked what an instrument was set to before.
fn without_unused(events: &mut [Event]) {
    let Some(on) = events.iter().position(|e| e.output == Some(true)) else {
        return;
    };
    let is_set = |events: &[Event], get: fn(&Event) -> bool| events.iter().any(get);
    if let [first, rest @ ..] = &mut events[..=on] {
        if is_set(rest, |e| e.voltage.is_some()) {
            first.voltage = None;
        }
        if is_set(rest, |e| e.current_limit.is_some()) {
            first.current_limit = None;
        }
    }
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
        sync: None,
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

    /// @relation(TST-005, INS-023, scope=function)
    #[test]
    fn set_currents_are_left_out_with_a_note() {
        let mut held = measured(0, "relay", true, 0.0, None);
        held["measurement"]["held"] = json!({"ampere": 1.0});
        let lines = [
            measured(0, "main", false, 5.0, None),
            held,
            done(1, 100, "main", "on", None),
            measured(0, "idle", false, 5.0, None),
            done(2, 100, "idle", "hold", None),
            done(3, 200, "idle", "on", None),
        ];
        let (test, notes) = converted(&lines).unwrap();
        let error = converted(&lines[3..]).unwrap_err();
        assert!(error.contains("idle was set to hold"), "{error}");
        assert_eq!(test.steps[0].signals.keys().collect::<Vec<_>>(), ["main"]);
        assert!(
            notes.iter().any(|n| n.contains("relay was set to hold")),
            "{notes:?}"
        );
    }

    /// @relation(TST-005, INS-022, scope=function)
    #[test]
    fn negative_voltage_is_reported() {
        let (_, notes) = converted(&[
            measured(100, "main", false, 5.0, None),
            done(1, 200, "main", "set", Some(-5.0)),
            done(2, 300, "main", "on", None),
        ])
        .unwrap();
        assert!(
            notes.iter().any(|note| note.contains("negative voltages")),
            "{notes:?}"
        );
    }

    /// @relation(TST-005, scope=function)
    #[test]
    fn actions_become_events_at_the_device_under_test() {
        let (test, notes) = converted(&[
            measured(50, "main", false, 3.0, Some("OVP")),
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
        // Nobody has used the 3 V from before.
        assert_eq!(main.events[0].voltage, None);
        assert_eq!(settings(1.0), (5.0, 0.5, false));
        assert_eq!(settings(2.0), (6.0, 0.5, true));
        assert_eq!(settings(4.5), (6.0, 0.5, false));
        assert_eq!(main.events.len(), 4);
    }

    #[test]
    fn what_the_test_does_not_contain_is_noted() {
        // The error has a line of its own, and its text comes from a driver.
        let error = "above\u{1b}[2J the limit";
        let failed = json!({"result": {"number": 1, "result": "failed", "error": error}});
        let (test, notes) = converted(&[
            measured(50, "main", true, 5.0, None),
            done(1, 1000, "main", "set", Some(90.0)),
            failed,
            measured(2000, "main", false, 5.0, Some("OVP")),
            measured(2100, "main", false, 5.0, Some("OVP")),
            done(2, 3000, "main", "disconnected", None),
        ])
        .unwrap();
        assert_eq!(test.steps[0].signals["main"].events.len(), 1);
        assert_eq!(notes.len(), 4, "{notes:?}");
        assert!(notes[0].contains("OVP of main") && notes[0].contains("2 s"));
        assert!(notes[1].contains("has no end") && notes[1].contains("3 s"));
        assert!(notes[2].contains("above [2J the limit"), "{notes:?}");
        assert!(notes[3].contains("connection to main was lost"));
    }

    #[test]
    fn output_that_was_on_before_it_was_set_stays_on() {
        let (test, notes) = converted(&[
            done(1, 20, "main", "set", Some(6.0)),
            measured(90, "main", true, 6.0, None),
            json!({"stopped": time(1000)}),
        ])
        .unwrap();
        assert!(test.steps[0].signals["main"].settings(0.0).output_on);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("not known"), "{notes:?}");
    }

    #[test]
    fn actions_at_the_same_time_stay_in_the_order_of_their_lines() {
        let (test, notes) = converted(&[
            done(2, 20, "main", "set", Some(6.0)),
            done(3, 20, "main", "on", None),
            measured(90, "main", true, 6.0, None),
            done(5, 500, "main", "off", None),
            done(4, 500, "main", "on", None),
            json!({"stopped": time(1000)}),
        ])
        .unwrap();
        assert_eq!(notes, [] as [String; 0]);
        let main = &test.steps[0].signals["main"];
        assert_eq!(main.events[0].voltage, None);
        assert!(!main.settings(0.0).output_on);
        assert!(main.settings(0.5).output_on);
    }

    #[test]
    fn output_that_was_switched_off_before_a_measurement_is_not_switched_on() {
        let (test, notes) = converted(&[
            done(1, 20, "main", "off", None),
            measured(90, "main", false, 5.0, None),
            done(2, 1000, "main", "on", None),
            json!({"stopped": time(2000)}),
        ])
        .unwrap();
        let main = &test.steps[0].signals["main"];
        assert!(!main.settings(0.0).output_on);
        assert!(!main.settings(0.9).output_on);
        assert!(main.settings(1.0).output_on);
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("may have been on"), "{}", notes[0]);
    }

    #[test]
    fn recording_without_use_is_an_error() {
        let error = converted(&[measured(0, "main", false, 1.0, None)]).unwrap_err();
        assert!(error.contains("no output was on"), "{error}");
    }
}
