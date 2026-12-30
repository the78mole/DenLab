//! Starts service and driver the way a user does and checks what arrives at
//! the simulated instruments. These are files, so they show the truth and not
//! only what the service believes.
//!
//! @relation(INS-011, scope=file)

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use denlab_core::mock;
use serde_json::{json, Value};
use tungstenite::client::IntoClientRequest;

const ONE: &str = "instruments:
  supply:
    class: PowerSupply
    driver: simulated
    limits: {voltage: 12 V, current: 1 A, power: 10 W}
    simulation: {load: 10 Ohm}
";
const THREE: &str = "instruments:
  first: {class: PowerSupply, driver: simulated}
  second: {class: PowerSupply, driver: simulated}
  third: {class: PowerSupply, driver: simulated}
";

/// A port for the service. The operating system must not choose it: it could
/// give the same port to a driver of another test before the service starts. It
/// chooses from 32768 on Linux and from 49152 on Windows and macOS.
fn free_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    for _ in 0..1000 {
        // Other processes run tests at the same time.
        let next = std::process::id().wrapping_mul(8) + NEXT.fetch_add(1, Ordering::Relaxed);
        let port = 20_000 + (next % 12_000) as u16;
        // Not with a listener of our own: macOS cannot create one that a
        // process started at the same moment does not inherit. That process
        // would keep the port open, but never answer.
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        if TcpStream::connect_timeout(&address, Duration::from_millis(200)).is_err() {
            return port;
        }
    }
    panic!("no free port");
}

struct Lab {
    directory: tempfile::TempDir,
    port: u16,
}

impl Lab {
    fn new(setup: &str) -> Self {
        // The simulated instruments are files. Right after compiling, Linux can
        // stop for a second to write to the disk, and the drivers would answer
        // too late. So the files are only in memory there.
        let memory = Path::new("/dev/shm");
        let directory = match cfg!(target_os = "linux") && memory.is_dir() {
            true => tempfile::tempdir_in(memory),
            false => tempfile::tempdir(),
        };
        let directory = directory.unwrap();
        std::fs::write(directory.path().join("denlab.yaml"), setup).unwrap();
        Self {
            directory,
            port: free_port(),
        }
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_denlab"));
        command
            .args(arguments)
            .current_dir(self.directory.path())
            .env("DENLAB_STATE_DIR", self.state())
            .env("DENLAB_PORT", self.port.to_string())
            .env_remove("DENLAB_SETUP");
        command
    }

    /// Shows what the service says and does. Rarely, one does not answer on the
    /// computers of GitHub, and nothing else would tell why.
    fn explain(&self) {
        let log = self.state().join(format!("service-{}.log", self.port));
        let log = std::fs::read_to_string(log).unwrap_or_else(|error| error.to_string());
        eprintln!("Log of the service:\n{log}");
        if cfg!(target_os = "macos") {
            let threads = format!(
                "lsof -nP -iTCP:{0}; for pid in $(pgrep -f -- '--port {0}'); do sample $pid 1; done",
                self.port
            );
            let output = Command::new("sh").args(["-c", &threads]).output();
            let output = output.map(|output| output.stdout).unwrap_or_default();
            eprintln!("{}", String::from_utf8_lossy(&output));
        }
    }

    fn state(&self) -> PathBuf {
        self.directory.path().join("state")
    }

    /// Folder with the files of the web UI.
    fn web(&self) -> PathBuf {
        self.directory.path().join("web")
    }

    fn run(&self, arguments: &[&str]) -> Output {
        self.command(arguments).output().unwrap()
    }

    /// Runs a command that must succeed and returns its JSON.
    #[track_caller]
    fn ok(&self, arguments: &[&str]) -> Value {
        let output = self.run(&[&["--json"], arguments].concat());
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// Runs a command that must fail with `code` and returns its error.
    #[track_caller]
    fn fails(&self, code: i32, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        assert_eq!(
            output.status.code(),
            Some(code),
            "{arguments:?}: {output:?}"
        );
        String::from_utf8(output.stderr).unwrap()
    }

    fn instrument(&self, name: &str) -> mock::Output {
        // On Windows, reading fails while the driver replaces the file.
        for _ in 0..100 {
            if let Ok(instrument) = mock::Output::load(&mock::file(&self.state(), name)) {
                return instrument;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        panic!("cannot read {name}");
    }

    fn prepare(&self, name: &str, instrument: &mock::Output) {
        instrument.store(&mock::file(&self.state(), name)).unwrap();
    }

    fn fault(&self, name: &str, fault: &str) {
        std::fs::write(mock::fault(&self.state(), name), fault).unwrap();
    }

    fn serve(&self) -> Child {
        self.serve_with(&[])
    }

    fn serve_with(&self, options: &[&str]) -> Child {
        let mut command = self.command(&["serve"]);
        command.args(options).env("DENLAB_WEB_DIR", self.web());
        let child = command.stderr(Stdio::null()).spawn();
        let deadline = Instant::now() + Duration::from_secs(10);
        while TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).is_err() {
            assert!(Instant::now() < deadline, "the service does not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        child.unwrap()
    }

    /// Switches the instruments on with 5 V and 0.1 A.
    #[track_caller]
    fn switch_on(&self, names: &[&str]) {
        for name in names {
            self.ok(&["set", name, "--voltage", "5 V", "--current", "100 mA"]);
            self.ok(&["on", name]);
            assert!(self.instrument(name).output_on);
        }
    }

    /// Tries again until `done`, because a driver may have to start again.
    #[track_caller]
    fn within_15_s(&self, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(15), "too slow");
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(started.elapsed() < Duration::from_secs(15), "too slow");
    }

    /// Time until all these outputs are off.
    #[track_caller]
    fn time_until_off(&self, names: &[&str], limit: Duration) -> Duration {
        let started = Instant::now();
        while names.iter().any(|name| self.instrument(name).output_on) {
            assert!(started.elapsed() < limit, "still on after {limit:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
        started.elapsed()
    }

    /// Reads an address and returns status line, headers and content.
    fn get(&self, path: &str) -> String {
        self.request("GET", path, "")
    }

    /// Sends JSON and returns the same as `get`.
    fn send(&self, method: &str, path: &str, body: &Value) -> String {
        self.request(method, path, &body.to_string())
    }

    fn request(&self, method: &str, path: &str, body: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            self.port,
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer
    }

    /// Opens the WebSocket with the live values the way a browser does.
    fn live(&self, origin: &str) -> tungstenite::Result<Live> {
        let mut request =
            format!("ws://127.0.0.1:{}/api/v1/live", self.port).into_client_request()?;
        let origin = origin.parse().unwrap();
        request.headers_mut().insert("Origin", origin);
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port))?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        match tungstenite::client(request, stream) {
            Ok((socket, _)) => Ok(Live(socket)),
            Err(tungstenite::HandshakeError::Failure(error)) => Err(error),
            Err(error) => panic!("{error}"),
        }
    }

    /// Sends a request with any headers and returns the status line.
    fn http(&self, headers: &str) -> String {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).unwrap();
        let request = format!(
            "POST /api/v1/all-off HTTP/1.1\r\n{headers}Content-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        answer.lines().next().unwrap_or_default().to_string()
    }
}

struct Live(tungstenite::WebSocket<TcpStream>);

impl Live {
    fn next(&mut self) -> Value {
        let message = self.0.read().unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }

    /// Waits for a message in which the first instrument fulfils this.
    #[track_caller]
    fn until(&mut self, condition: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let view = self.next()["instruments"][0].take();
            if condition(&view) {
                return view;
            }
        }
        panic!("no such message");
    }
}

impl Drop for Lab {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.explain();
        }
        let _ = self.run(&["stop"]);
    }
}

/// @relation(OPS-001, OPS-002, OPS-009, INS-001, INS-002, INS-012, scope=function)
#[test]
fn power_supply_is_operated_with_single_commands() {
    let lab = Lab::new(ONE);
    let pid = lab.ok(&["status"])["service"]["pid"].clone();
    let view = lab.ok(&["set", "supply", "--voltage", "5 V", "--current", "1 A"]);
    assert_eq!(view["state"]["set_volt"], 5.0);
    assert_eq!(view["state"]["controls_locked"], true);
    assert_eq!(view["state"]["output_on"], false);

    let view = lab.ok(&["on", "supply"]);
    assert_eq!(view["state"]["output_on"], true);
    let view = lab.ok(&["measure", "supply"]);
    assert_eq!(view["state"]["volt"], 5.0);
    assert_eq!(view["state"]["ampere"], 0.5);
    assert_eq!(view["state"]["regulation"], "CV");
    // Lower the current below what the load takes.
    let view = lab.ok(&["set", "supply", "--current", "100 mA"]);
    assert_eq!(view["state"]["set_volt"], 5.0);
    assert_eq!(view["state"]["regulation"], "CC");

    let view = lab.ok(&["release", "supply"]);
    assert_eq!(view["state"]["controls_locked"], false);
    assert!(!lab.instrument("supply").controls_locked);
    let view = lab.ok(&["off", "supply"]);
    assert_eq!(view["state"]["output_on"], false);
    assert!(!lab.instrument("supply").output_on);
    // All commands have used the same service.
    assert_eq!(lab.ok(&["status"])["service"]["pid"], pid);
}

/// @relation(OPS-009, scope=function)
#[test]
fn commands_at_the_same_time_start_one_service() {
    let lab = Lab::new(ONE);
    let commands: Vec<_> = (0..4)
        .map(|_| {
            let mut command = lab.command(&["--json", "status"]);
            command.stdout(Stdio::piped()).spawn().unwrap()
        })
        .collect();
    let pids: Vec<Value> = commands
        .into_iter()
        .map(|command| {
            let output = command.wait_with_output().unwrap();
            assert!(output.status.success());
            let status: Value = serde_json::from_slice(&output.stdout).unwrap();
            status["service"]["pid"].clone()
        })
        .collect();
    assert!(pids.iter().all(|pid| *pid == pids[0]), "{pids:?}");
}

/// @relation(SAF-001, OPS-002, scope=function)
#[test]
fn set_values_above_a_limit_are_rejected() {
    let lab = Lab::new(ONE);
    lab.ok(&["set", "supply", "--voltage", "10 V", "--current", "1 A"]);
    for arguments in [
        ["--voltage", "12.1 V"],
        ["--current", "1.1 A"],
        // Allowed on its own, but 11 V and 1 A are more than 10 W.
        ["--voltage", "11 V"],
    ] {
        let error = lab.fails(4, &[&["set", "supply"], &arguments[..]].concat());
        assert!(error.contains("above the limit"), "{error}");
    }
    let instrument = lab.instrument("supply");
    assert_eq!((instrument.set_volt, instrument.set_ampere), (10.0, 1.0));
    lab.fails(2, &["set", "supply", "--voltage", "5"]);
    lab.fails(2, &["on", "other"]);
}

/// The limits in the setup are higher than what the instrument can do.
///
/// @relation(INS-019, INS-011, scope=function)
#[test]
fn set_values_outside_the_ratings_are_rejected() {
    let lab = Lab::new(
        "instruments:
  supply:
    class: PowerSupply
    driver: simulated
    simulation: {ratings: {voltage: 30 V, current: 5 A, power: 100 W}}
",
    );
    let ratings = lab.ok(&["status", "supply"])["ratings"].clone();
    assert_eq!(ratings["max_volt"], 30.0);
    lab.ok(&["set", "supply", "--voltage", "30 V", "--current", "3 A"]);
    for (arguments, reason) in [
        (
            ["--voltage", "31 V"],
            "31 V is more than the 30 V of the instrument",
        ),
        (
            ["--current", "5.1 A"],
            "5.1 A is more than the 5 A of the instrument",
        ),
        (["--current", "4 A"], "120 W, which is more than the 100 W"),
    ] {
        let error = lab.fails(4, &[&["set", "supply"], &arguments[..]].concat());
        assert!(error.contains(reason), "{error}");
    }
    let instrument = lab.instrument("supply");
    assert_eq!((instrument.set_volt, instrument.set_ampere), (30.0, 3.0));

    // Set on the instrument itself.
    let set_ampere = 4.0;
    lab.prepare(
        "supply",
        &mock::Output {
            set_ampere,
            ..instrument
        },
    );
    let error = lab.fails(4, &["on", "supply"]);
    assert!(error.contains("more than the 100 W"), "{error}");
    assert!(!lab.instrument("supply").output_on);
    // Lowering a value must stay possible.
    lab.ok(&["set", "supply", "--current", "3.5 A"]);
}

/// The power of the ramp is highest between two of the values that the check of
/// a test looks at: 10.526 W.
///
/// @relation(INS-019, TST-003, scope=function)
#[test]
fn test_outside_the_ratings_does_not_start() {
    let lab = Lab::new(
        "instruments:
  supply:
    class: PowerSupply
    driver: simulated
    simulation: {ratings: {power: 10.52 W}}
connections: {plus: [supply.+, dut.VIN], minus: [supply.-, dut.GND]}
",
    );
    let file = lab.directory.path().join("test.yaml");
    let test = "name: Ramp
steps:
- name: Ramp
  duration: 1 s
  signals:
    in:
      type: dc_supply
      hi: dut.VIN
      lo: dut.GND
      events:
      - {at: 0 s, voltage: 0 V, current_limit: 2 A, output: true}
      - {at: 1 s, voltage: 20 V, current_limit: 0.1 A, transition: linear}
";
    std::fs::write(&file, test).unwrap();
    let error = lab.fails(4, &["test", "run", file.to_str().unwrap()]);
    assert!(error.contains("which is more than the 10.52 W"), "{error}");
    assert_eq!(lab.instrument("supply"), mock::Output::default());
}

/// @relation(SAF-011, SAF-014, SAF-001, scope=function)
#[test]
fn connecting_changes_nothing_and_warns() {
    let lab = Lab::new(ONE);
    let before = mock::Output {
        output_on: true,
        set_volt: 30.0,
        set_ampere: 2.0,
        ..Default::default()
    };
    lab.prepare("supply", &before);
    let view = lab.ok(&["status", "supply"]);
    assert_eq!(view["state"]["output_on"], true);
    assert!(!view["warnings"].as_array().unwrap().is_empty());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(lab.instrument("supply"), before);

    // Switched off, it cannot be switched on again with these values.
    lab.ok(&["off", "supply"]);
    let error = lab.fails(4, &["on", "supply"]);
    assert!(error.contains("30 V is above the limit of 12 V"), "{error}");
    assert!(!lab.instrument("supply").output_on);
}

/// @relation(SAF-003, SAF-015, scope=function)
#[test]
fn protection_is_set_directly_before_switching_on() {
    let lab = Lab::new(ONE);
    lab.ok(&["set", "supply", "--voltage", "5 V", "--current", "1 A"]);
    assert_eq!(lab.instrument("supply").ovp_volt, None);
    let output = lab.run(&["on", "supply"]);
    assert!(output.status.success());
    let note = String::from_utf8(output.stderr).unwrap();
    assert!(
        note.contains("stays on if its connection is lost"),
        "{note}"
    );
    let instrument = lab.instrument("supply");
    assert_eq!(instrument.ovp_volt, Some(12.0));
    assert_eq!(instrument.ocp_ampere, Some(1.0));
    assert_eq!(instrument.opp_watt, Some(10.0));
}

/// @relation(INS-016, OPS-002, scope=function)
#[test]
fn set_values_are_read_back() {
    let lab = Lab::new(ONE);
    lab.ok(&["set", "supply", "--voltage", "5 V", "--current", "1 A"]);
    lab.fault("supply", "ignore-set");
    let error = lab.fails(5, &["set", "supply", "--voltage", "3 V"]);
    assert!(error.contains("5 V instead of 3 V"), "{error}");
}

/// The time also depends on how busy the computer of the test is, so the best
/// of three attempts counts.
///
/// @relation(SAF-004, SAF-010, SAF-012, scope=function)
#[test]
fn all_outputs_off_in_time() {
    for (hanging, limit) in [(false, 200), (true, 500)] {
        let mut times = Vec::new();
        for _ in 0..3 {
            let lab = Lab::new(THREE);
            let names = ["first", "second", "third"];
            lab.switch_on(&names);
            if hanging {
                lab.fault("second", "hang");
                // The driver hangs with its next measurement.
                std::thread::sleep(Duration::from_millis(150));
            }
            let all_off = lab
                .command(&["--json", "all-off"])
                .stdout(Stdio::piped())
                .spawn();
            times.push(lab.time_until_off(&names, Duration::from_secs(10)));
            let output = all_off.unwrap().wait_with_output().unwrap();
            assert!(output.status.success(), "{output:?}");
            // Otherwise, it has switched off before it hangs.
            if hanging && times.last().unwrap().as_millis() > 200 {
                let answer = String::from_utf8_lossy(&output.stdout);
                let detail = "the driver does not answer, its switch-off function was used";
                assert!(answer.contains(detail), "{answer}");
            }
            if times.last().unwrap().as_millis() <= limit {
                break;
            }
        }
        let best = times.iter().min().unwrap().as_millis();
        eprintln!("hanging: {hanging}, off after {times:?}");
        assert!(best <= limit, "{times:?} instead of {limit} ms");
    }
}

/// @relation(SAF-007, SAF-008, INS-003, scope=function)
#[test]
fn failed_instrument_switches_off_the_others() {
    for fault in ["lost", "crash"] {
        let lab = Lab::new(THREE);
        lab.switch_on(&["first", "second", "third"]);
        lab.fault("second", fault);
        lab.time_until_off(&["first", "third"], Duration::from_secs(5));
        let view = lab.ok(&["status", "second"]);
        assert_eq!(view["connection"], "lost", "{view}");
        assert_eq!(view["state"], Value::Null);
        lab.fails(5, &["measure", "second"]);
        // The others still work, and the failed one does again. A driver that
        // was too slow to switch off has been ended and is started again.
        lab.within_15_s(|| lab.run(&["on", "first"]).status.success());
        if fault == "crash" {
            lab.time_until_off(&["second"], Duration::from_secs(5));
        }
        std::fs::remove_file(mock::fault(&lab.state(), "second")).unwrap();
        lab.within_15_s(|| lab.ok(&["status", "second"])["connection"] == "connected");
        assert!(lab.instrument("first").output_on);
    }
}

/// @relation(SAF-009, scope=function)
#[test]
fn driver_switches_off_without_the_service() {
    let lab = Lab::new(ONE);
    let mut service = lab.serve();
    lab.switch_on(&["supply"]);
    // The sign of life keeps the output on.
    std::thread::sleep(Duration::from_millis(1500));
    assert!(lab.instrument("supply").output_on);
    service.kill().unwrap();
    service.wait().unwrap();
    let time = lab.time_until_off(&["supply"], Duration::from_secs(5));
    assert!(time > Duration::from_millis(500), "already after {time:?}");
}

/// The driver then has to start its own switch-off function.
///
/// @relation(SAF-009, SAF-010, scope=function)
#[test]
fn hanging_driver_switches_off_without_the_service() {
    let lab = Lab::new(ONE);
    let mut service = lab.serve();
    lab.switch_on(&["supply"]);
    lab.fault("supply", "hang");
    service.kill().unwrap();
    service.wait().unwrap();
    lab.time_until_off(&["supply"], Duration::from_secs(5));
}

/// @relation(SAF-013, scope=function)
#[test]
fn stopping_switches_off() {
    let lab = Lab::new(ONE);
    let mut service = lab.serve();
    lab.switch_on(&["supply"]);
    lab.ok(&["stop"]);
    let instrument = lab.instrument("supply");
    assert!(!instrument.output_on);
    assert!(!instrument.controls_locked);
    assert!(service.wait().unwrap().success());
}

/// @relation(TST-005, scope=function)
#[test]
fn recording_becomes_a_test() {
    let lab = Lab::new(&format!(
        "{ONE}connections: {{vin: [supply.+, dut.VIN], ground: [supply.-, dut.GND]}}\n"
    ));
    let recording = lab.ok(&["record", "start"]);
    lab.switch_on(&["supply"]);
    lab.ok(&["off", "supply"]);
    let id = recording["id"].as_str().unwrap();
    let web_ui = || lab.get(&format!("/api/v1/recordings/{id}/test"));
    assert!(web_ui().contains("still running"), "{}", web_ui());
    lab.ok(&["record", "stop"]);
    assert!(
        web_ui().contains(r#""name":"Recorded session""#),
        "{}",
        web_ui()
    );
    lab.ok(&["stop"]);
    let file = lab.directory.path().join("test.yaml");
    let file = file.to_str().unwrap();
    let convert = ["test", "from-recording", "-o", file];
    let output = lab.run(&convert);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    // A test that was changed by hand is not overwritten.
    lab.fails(1, &convert);
    let checked = lab.ok(&["test", "check", file]);
    assert_eq!(checked["steps"][0], "Recorded session");
    let text = std::fs::read_to_string(file).unwrap();
    assert!(
        text.contains("hi: dut.VIN") && text.contains("voltage: 5 V"),
        "{text}"
    );
    std::fs::write(file, text.replace("voltage: 5 V", "voltage: 61 V")).unwrap();
    let error = lab.fails(3, &["test", "check", file]);
    assert!(
        error.contains("61 V") && error.contains("supply"),
        "{error}"
    );
}

const TWO_CONNECTED: &str = "instruments:
  first: {class: PowerSupply, driver: simulated, limits: {voltage: 12 V}}
  second: {class: PowerSupply, driver: simulated}
  other: {class: PowerSupply, driver: simulated}
connections:
  a: [first.+, dut.A]
  b: [second.+, dut.B]
  ground: [first.-, second.-, dut.GND]
";

impl Lab {
    /// Writes a test with both signals that are on for `duration`.
    fn test_file(&self, duration: &str) -> String {
        let signal = |hi| {
            format!(
                "{{type: dc_supply, hi: dut.{hi}, lo: dut.GND, events: [\
                 {{at: 0 s, voltage: 2 V, current_limit: 1 A, output: true}}, \
                 {{at: 1 s, voltage: 4 V, transition: linear}}]}}"
            )
        };
        let text = format!(
            "name: Both\nsteps:\n- {{name: On, duration: {duration}, signals: {{a: {}, b: {}}}}}\n\
             - {{name: Again, duration: 200 ms, signals: {{a: {}}}}}\n",
            signal("A"),
            signal("B"),
            signal("A").replace("1 s", "0.1 s"),
        );
        let file = self.directory.path().join("test.yaml");
        std::fs::write(&file, text).unwrap();
        file.to_str().unwrap().into()
    }

    /// Starts a test and waits until both outputs are on.
    fn start_test(&self, file: &str) -> Child {
        self.start_test_with(file, ["first", "second"])
    }

    fn start_test_with(&self, file: &str, outputs: [&str; 2]) -> Child {
        let mut command = self.command(&["--json", "test", "run", file]);
        let test = command.stdout(Stdio::piped()).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !outputs.iter().all(|name| self.instrument(name).output_on) {
            assert!(Instant::now() < deadline, "the test does not start");
            std::thread::sleep(Duration::from_millis(10));
        }
        // The service knows it a little later.
        let on = |name| self.ok(&["status", name])["state"]["output_on"] == true;
        while !outputs.into_iter().all(on) {
            assert!(Instant::now() < deadline, "the test has ended");
            std::thread::sleep(Duration::from_millis(10));
        }
        test
    }

    /// Checks that a test was aborted with all outputs off, and returns why.
    #[track_caller]
    fn aborted(&self, test: Child) -> String {
        let output = test.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(5), "{output:?}");
        assert!(!self.instrument("first").output_on);
        assert!(!self.instrument("second").output_on);
        let run: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(run["progress"], "aborted");
        run["error"].as_str().unwrap().into()
    }
}

/// @relation(TST-030, TST-034, scope=function)
#[test]
fn web_ui_reads_checks_and_writes_tests() {
    let lab = Lab::new(TWO_CONNECTED);
    lab.ok(&["status"]);
    let json = |answer: String| -> Value {
        serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
    };
    assert_eq!(json(lab.get("/api/v1/tests")), json!([]));
    let folder = lab.directory.path().join("tests");
    std::fs::create_dir(&folder).unwrap();
    std::fs::rename(lab.test_file("1 s"), folder.join("both.yaml")).unwrap();
    assert_eq!(json(lab.get("/api/v1/tests")), json!(["both"]));

    let mut stored = json(lab.get("/api/v1/tests/both"));
    assert_eq!(stored["problem"], Value::Null);
    let test = &mut stored["test"];
    test["steps"][0]["signals"]["a"]["events"][1]["voltage"] = "13 V".into();
    let checked = json(lab.send("POST", "/api/v1/test/check", test));
    let problem = checked["problem"].as_str().unwrap();
    assert!(problem.contains("above the limit of 12 V"), "{problem}");
    // @relation(INS-013, scope=line)
    test["steps"][0]["signals"]["a"]["events"][1]["voltage"] = "11 V".into();
    let checked = json(lab.send("POST", "/api/v1/test/check", test));
    assert_eq!(
        checked,
        json!({"problem": null, "unchecked": [], "synced": []})
    );
    test["steps"][0]["signals"]["a"]["events"][1]["voltage"] = "13 V".into();
    // It can be saved and changed later, but it does not run.
    let changed = json!({"version": stored["version"], "test": stored["test"]});
    let answer = json(lab.send("PUT", "/api/v1/tests/both", &changed));
    assert_eq!(answer["problem"], problem);
    let text = std::fs::read_to_string(folder.join("both.yaml")).unwrap();
    assert!(text.contains("voltage: 13 V"), "{text}");
    // Somebody else has changed it since then.
    std::fs::write(folder.join("both.yaml"), text + "# mine\n").unwrap();
    let answer = lab.send("PUT", "/api/v1/tests/both", &changed);
    assert!(answer.contains("changed by somebody else"), "{answer}");
    let answer = lab.get("/api/v1/tests/..%2Fdenlab");
    assert!(answer.contains("name of a test"), "{answer}");
    assert!(!lab.instrument("first").output_on && !lab.instrument("second").output_on);
}

/// @relation(TST-006, TST-032, scope=function)
#[test]
fn test_runs_with_simulated_instruments() {
    let lab = Lab::new(TWO_CONNECTED);
    lab.ok(&["status"]);
    let file = lab.test_file("1.5 s");
    lab.ok(&["record", "start"]);
    let run = lab.ok(&["test", "run", &file]);
    lab.ok(&["record", "stop"]);
    assert_eq!(
        (&run["progress"], &run["step"]),
        (&"completed".into(), &2.into())
    );
    assert!(!lab.instrument("first").output_on && !lab.instrument("second").output_on);

    let output = lab.run(&["record", "export", "--format", "json"]);
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let events = json["events"].as_array().unwrap();
    let first: Vec<_> = events
        .iter()
        .filter(|e| e["instrument"] == "first" && e["result"] == "ok")
        .collect();
    let off = first.iter().position(|e| e["action"] == "off").unwrap();
    // The ramp of the first step rises in many small parts up to its end.
    let volt: Vec<f64> = first[..off]
        .iter()
        .filter_map(|e| e["volt"].as_f64())
        .collect();
    assert_eq!((volt[0], volt[volt.len() - 1]), (2.0, 4.0));
    assert!(volt.len() >= 7, "{volt:?}");
    assert!(volt.windows(2).all(|v| v[0] < v[1]), "{volt:?}");
    let on = first.iter().filter(|e| e["action"] == "on").count();
    assert_eq!(on, 2, "once in each step");
    let second = |e: &&Value| e["instrument"] == "second" && e["action"] == "on";
    assert_eq!(events.iter().filter(second).count(), 1);

    // The next one can start, and values above a limit never get there.
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, text.replace("4 V", "13 V")).unwrap();
    let error = lab.fails(3, &["test", "run", &file]);
    assert!(error.contains("above the limit of 12 V"), "{error}");
}

/// @relation(TST-001, TST-011, TST-012, TST-014, TST-015, TST-016, scope=function)
#[test]
fn test_compares_measurements_with_expected_values() {
    let setup = TWO_CONNECTED.replace(
        "limits: {voltage: 12 V}",
        "limits: {voltage: 12 V}, simulation: {load: 5 Ohm}",
    );
    let lab = Lab::new(&setup);
    lab.ok(&["status"]);
    let file = lab.directory.path().join("test.yaml");
    let run = |code: i32, model: &str, highest: &str| -> Value {
        let text = format!(
            "name: Load\nsteps:\n- name: On\n  duration: 1 s\n  signals:\n    a: {{type: dc_supply, \
             hi: dut.A, lo: dut.GND, events: [{{at: 0 s, voltage: 5 V, current_limit: 2 A, output: true}}]}}\n  \
             expected:\n  - {{signal: a, from: 400 ms, to: 900 ms, voltage: {{min: 4.9 V}}, \
             current: {{min: 450 mA, max: {highest}}}}}\n  {model}\n"
        );
        std::fs::write(&file, text).unwrap();
        let output = lab.run(&["--json", "test", "run", file.to_str().unwrap()]);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let load = "model: {relay: {type: load, hi: dut.A, lo: dut.GND, resistance: 10 Ohm}}";

    let passed = run(0, load, "550 mA");
    assert_eq!(passed["verdict"], "passed", "{passed}");
    assert_eq!(passed["checks"][0]["quantity"], "voltage");
    let current = &passed["checks"][1];
    assert_eq!(current["highest"], 0.5);
    assert_eq!(current["mode"], "simulation");
    assert!(current["measurements"].as_u64().unwrap() >= 2, "{current}");

    // @relation(TST-021, scope=line)
    let id = passed["id"].as_u64().unwrap();
    let report = lab.get(&format!("/api/v1/test/{id}/junit"));
    assert!(report.contains("failures=\"0\" errors=\"0\""), "{report}");
    let report = lab.get(&format!("/api/v1/test/{id}/html"));
    assert!(
        report.contains("450 mA") || report.contains("0.45 A"),
        "{report}"
    );
    let report = lab.get(&format!("/api/v1/test/{}/html", id + 1));
    assert!(report.starts_with("HTTP/1.1 404"), "{report}");

    let failed = run(7, load, "460 mA");
    assert_eq!(failed["verdict"], "failed", "{failed}");
    assert_eq!(failed["checks"][0]["verdict"], "passed");
    assert_eq!(failed["checks"][1]["verdict"], "failed");
    // An empty model: nothing is connected.
    assert_eq!(run(7, "model: {}", "1 A")["checks"][1]["highest"], 0.0);

    // A model with a fault, which the expected values find or do not find.
    // @relation(TST-013, scope=line)
    let open = |must| format!("{load}\n  variants: {{open: {{must: {must}, model: {{}}}}}}");
    let found = run(0, &open("fail"), "550 mA");
    assert_eq!(found["verdict"], "passed", "{found}");
    assert_eq!(found["checks"].as_array().unwrap().len(), 2);
    let variant = &found["variants"][0];
    assert_eq!(variant["verdict"], "passed");
    assert_eq!(variant["checks"][1]["highest"], 0.0);
    let wrong = run(7, &open("pass"), "550 mA");
    assert_eq!(wrong["variants"][0]["verdict"], "failed", "{wrong}");
    // The fault takes more current, but not more than the highest one.
    let more = "variants: {more: {must: fail, model: {relay: {type: load, hi: dut.A, \
                lo: dut.GND, resistance: 9.5 Ohm}}}}";
    let missed = run(7, &format!("{load}\n  {more}"), "550 mA");
    assert_eq!(missed["verdict"], "failed", "{missed}");
    assert_eq!(missed["checks"][1]["verdict"], "passed");
    assert_eq!(missed["variants"][0]["verdict"], "failed");

    // The reports are also there if the test fails.
    run(7, load, "460 mA");
    let (xml, html) = (file.with_extension("xml"), file.with_extension("html"));
    let [test, xml, html] = [&file, &xml, &html].map(|path| path.to_str().unwrap());
    let output = lab.run(&["test", "run", test, "--junit", xml, "--html", html]);
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    let report = std::fs::read_to_string(xml).unwrap();
    assert!(report.contains("failures=\"1\""), "{report}");
    let report = std::fs::read_to_string(html).unwrap();
    assert!(report.contains(">Failed<"), "{report}");
    let output = lab.run(&["test", "run", test, "--junit", xml, "--html", xml]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(std::fs::exists(xml).unwrap(), "it is not even tried");
    // The test itself is never replaced.
    let folder = lab.directory.path().file_name().unwrap().to_str().unwrap();
    let detour = format!("{}/../{folder}/test.yaml", lab.directory.path().display());
    let output = lab.run(&["test", "run", test, "--junit", &detour]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(file.exists());
    // A test that does not start leaves no old report.
    std::fs::write(xml, "old").unwrap();
    lab.ok(&["on", "first"]);
    let output = lab.run(&["test", "run", test, "--junit", xml]);
    assert_eq!(output.status.code(), Some(4), "{output:?}");
    assert!(!std::path::Path::new(xml).exists());
    lab.ok(&["off", "first"]);

    // Without a model, nothing can pass or fail. The setup says 5 Ohm.
    let dry = run(0, "", "550 mA");
    assert_eq!(dry["verdict"], "not_evaluated", "{dry}");
    assert_eq!(dry["checks"][1]["mode"], "dry_run");
    assert_eq!(dry["checks"][1]["highest"], 1.0);
    // That also applies after a test with a model.
    run(0, load, "550 mA");
    lab.ok(&["on", "first"]);
    let view = lab.ok(&["measure", "first"]);
    assert_eq!(view["state"]["ampere"], 1.0);
}

/// @relation(TST-008, TST-013, TST-039, TST-040, scope=function)
#[test]
fn test_waits_until_a_value_has_been_reached() {
    let lab = Lab::new(TWO_CONNECTED);
    lab.ok(&["status"]);
    let file = lab.directory.path().join("test.yaml");
    let file = file.to_str().unwrap();
    // The load is too much for the current limit, so there are only 2 V.
    let limited = "model: {relay: {type: load, hi: dut.A, lo: dut.GND, resistance: 10 Ohm}}";
    let good = "model: {}";
    let write = |timeout: &str, more: &str| {
        let text = format!(
            "name: Power-up\nsteps:\n- name: On\n  duration: 1 s\n  signals:\n    \
             a: {{type: dc_supply, hi: dut.A, lo: dut.GND, events: [\
             {{at: 0 s, voltage: 5 V, current_limit: 200 mA, output: true}}, \
             {{at: 600 ms, voltage: 3 V}}]}}\n    \
             b: {{type: dc_supply, hi: dut.B, lo: dut.GND, events: [\
             {{at: 0 s, voltage: 1 V, current_limit: 1 A, output: true}}]}}\n  \
             wait_until: [{{at: 300 ms, signal: a, voltage: {{min: 4.9 V}}, for: 250 ms, \
             timeout: {timeout}}}]\n  \
             expected:\n  - {{signal: b, from: 200 ms, to: 400 ms, voltage: {{max: 1 V}}}}\n  \
             - {{signal: a, from: 310 ms, to: 590 ms, voltage: {{min: 4.9 V}}}}\n  \
             - {{signal: a, from: 750 ms, to: 1 s, voltage: {{min: 2.9 V, max: 3 V}}}}\n  {more}\n"
        );
        std::fs::write(file, text).unwrap();
    };
    let run = |code: i32, timeout: &str, more: &str| -> Value {
        write(timeout, more);
        let output = lab.run(&["--json", "test", "run", file]);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let now = || -> Value {
        let answer = lab.get("/api/v1/test");
        serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap()
    };
    let waiting = || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while now()["waiting"].is_null() {
            assert!(Instant::now() < deadline, "the test does not wait");
            std::thread::sleep(Duration::from_millis(10));
        }
    };

    // The load takes less after a while.
    write("20 s", limited);
    let test = lab.start_test(file);
    waiting();
    let what = "voltage of a at least 4.9 V for 0.25 s";
    assert_eq!(now()["waiting"], what);
    std::thread::sleep(Duration::from_millis(700));
    let mut first = lab.instrument("first");
    assert_eq!(first.set_volt, 5.0, "a later event does not wait");
    first.set_ampere = 1.0;
    lab.prepare("first", &first);
    let output = test.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let passed: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(passed["verdict"], "passed", "{passed}");
    assert!(passed["waiting"].is_null());
    let wait = &passed["waits"][0];
    assert_eq!(wait["verdict"], "passed");
    let waited = wait["waited"].as_f64().unwrap();
    assert!((0.9..15.0).contains(&waited), "{wait}");
    // Checked while waiting too, not only in its 0.2 s.
    let measurements = passed["checks"][0]["measurements"].as_u64().unwrap();
    assert!(measurements >= 4, "{passed}");

    // Already met: only as long as the measurements take.
    let at_once = run(0, "10 s", good);
    let waited = at_once["waits"][0]["waited"].as_f64().unwrap();
    assert!((0.25..5.0).contains(&waited), "{at_once}");

    // Not met in time. The fault of the variant is found, and the test goes on.
    let must = |must| format!("{good}\n  variants: {{short: {{must: {must}, {limited}}}}}");
    let found = run(0, "1.5 s", &must("fail"));
    assert_eq!(found["verdict"], "passed", "{found}");
    let variant = &found["variants"][0];
    assert_eq!(variant["verdict"], "passed");
    assert_eq!(variant["waits"][0]["verdict"], "failed");
    // The end of what is expected was never reached.
    assert_eq!(variant["checks"], json!([]), "{variant}");
    assert_eq!(run(7, "1.5 s", &must("pass"))["verdict"], "failed");
    let failed = run(5, "600 ms", limited);
    assert_eq!(
        (&failed["progress"], &failed["verdict"]),
        (&json!("aborted"), &json!("failed"))
    );
    assert_eq!(failed["outputs_off"], true);
    assert_eq!(
        failed["error"],
        format!("step \"On\": waiting for {what}: not met within 0.6 s, last measured 2 V")
    );
    assert_eq!(failed["waits"][0]["last"], 2.0);

    // Without a model, there is nothing to wait for.
    let dry = run(0, "20 s", "");
    assert_eq!(dry["verdict"], "not_evaluated", "{dry}");
    assert!(dry["waits"][0]["waited"].is_null(), "{dry}");

    // Switching off ends the waiting.
    write("20 s", limited);
    let test = lab.start_test(file);
    waiting();
    lab.ok(&["off", "second"]);
    assert_eq!(lab.aborted(test), "second was switched off");
    let wait = &now()["waits"][0];
    assert_eq!(wait["verdict"], "not_evaluated");
    assert!(wait["waited"].as_f64().unwrap() < 10.0, "{wait}");
    assert_eq!(lab.instrument("first").set_volt, 5.0, "a later event");

    // The same if an output goes off by itself.
    let test = lab.start_test(file);
    waiting();
    let mut second = lab.instrument("second");
    second.output_on = false;
    lab.prepare("second", &second);
    let error = lab.aborted(test);
    assert!(error.contains(&format!("s for {what}: ")), "{error}");
    assert!(error.contains("second is off, but must be on"), "{error}");
    assert_eq!(lab.instrument("first").set_volt, 5.0, "a later event");

    write("20 s", &must("fail"));
    let variant_waits = || {
        let test = lab.start_test(file);
        let deadline = Instant::now() + Duration::from_secs(10);
        while now()["variant"].is_null() || now()["waiting"].is_null() {
            assert!(Instant::now() < deadline, "the variant does not wait");
            std::thread::sleep(Duration::from_millis(10));
        }
        test
    };
    // The waiting time stays in the result.
    let aborted_wait = |run: &Value| {
        let variant = &run["variants"][0];
        assert_eq!(variant["name"], "short", "{run}");
        assert_eq!(variant["verdict"], "not_evaluated", "{run}");
        let wait = &variant["waits"][0];
        assert_eq!(wait["verdict"], "not_evaluated", "{run}");
        assert!(wait["waited"].as_f64().unwrap() < 20.0, "{run}");
    };
    // Somebody stops the test there.
    let test = variant_waits();
    lab.ok(&["test", "stop"]);
    assert_eq!(lab.aborted(test), "the test was stopped");
    let run = now();
    aborted_wait(&run);
    let report = lab.get(&format!("/api/v1/test/{}/html", run["id"]));
    assert!(report.contains(": aborted after "), "{report}");

    // If nothing can be measured, that is not the fault that was looked for. The
    // connection stays lost, so this is the last one.
    let test = variant_waits();
    lab.fault("first", "crash");
    let error = lab.aborted(test);
    assert!(error.contains("connection to first was lost"), "{error}");
    let run = now();
    assert_eq!(run["verdict"], "not_evaluated", "{run}");
    aborted_wait(&run);
}

/// @relation(TST-008, scope=function)
#[test]
fn test_with_an_error_switches_off() {
    let lab = Lab::new(TWO_CONNECTED);
    lab.ok(&["status"]);
    let file = lab.test_file("60 s");

    // The output of one instrument goes off by itself.
    let test = lab.start_test(&file);
    let mut instrument = lab.instrument("second");
    instrument.output_on = false;
    lab.prepare("second", &instrument);
    let error = lab.aborted(test);
    assert!(error.contains("second is off, but must be on"), "{error}");

    // Only the test may change its instruments, but everybody may switch off.
    let test = lab.start_test(&file);
    for command in [
        &["set", "first", "--voltage", "1 V"][..],
        &["on", "first"],
        &["release", "first"],
    ] {
        let error = lab.fails(4, command);
        assert!(error.contains("a test is using first"), "{error}");
    }
    let error = lab.fails(4, &["test", "run", &file]);
    assert!(error.contains("already running"), "{error}");
    lab.ok(&["set", "other", "--voltage", "1 V"]);
    lab.ok(&["off", "first"]);
    assert_eq!(lab.aborted(test), "first was switched off");

    let test = lab.start_test(&file);
    lab.ok(&["all-off"]);
    assert_eq!(lab.aborted(test), "all outputs were switched off");

    let test = lab.start_test(&file);
    // A late request for the first one.
    let late = lab.send("POST", "/api/v1/test/stop?id=1", &Value::Null);
    assert!(late.contains("not running any more"), "{late}");
    let stopped = lab.ok(&["test", "stop"]);
    assert_eq!(stopped["progress"], "aborted");
    assert_eq!(stopped["outputs_off"], true);
    assert!(!lab.instrument("first").output_on && !lab.instrument("second").output_on);
    assert_eq!(lab.aborted(test), "the test was stopped");
    lab.fails(4, &["test", "stop"]);

    // The connection to an instrument is lost that the test does not use.
    let test = lab.start_test(&file);
    lab.fault("other", "crash");
    let error = lab.aborted(test);
    assert!(error.contains("connection to other was lost"), "{error}");
}

/// @relation(SAF-001, TST-006, scope=function)
#[test]
fn old_values_do_not_prevent_a_test_that_is_within_the_limits() {
    let lab = Lab::new(&TWO_CONNECTED.replace("voltage: 12 V", "voltage: 12 V, power: 10 W"));
    let file = lab.directory.path().join("test.yaml");
    let test = |ampere: &str| {
        let text = format!(
            "name: One after the other\nsteps:\n- name: On\n  duration: 300 ms\n  signals:\n    a:\n      \
             {{type: dc_supply, hi: dut.A, lo: dut.GND, events: [{{at: 0 s, voltage: 10 V}}, \
             {{at: 0.1 s, current_limit: {ampere}, output: true}}]}}\n"
        );
        std::fs::write(&file, text).unwrap();
        file.to_str().unwrap()
    };
    // 10 V at 4 A would be too much, but the output is still off.
    lab.ok(&["set", "first", "--voltage", "2 V", "--current", "4 A"]);
    lab.ok(&["test", "run", test("1 A")]);
    let error = lab.fails(3, &["test", "run", test("2 A")]);
    assert!(error.contains("limit of 10 W"), "{error}");
    // Commands of a user are checked as before.
    lab.ok(&["set", "first", "--voltage", "2 V", "--current", "4 A"]);
    lab.fails(4, &["set", "first", "--voltage", "10 V"]);
}

/// @relation(TST-010, TST-015, scope=function)
#[test]
fn test_needs_consent_for_real_instruments_and_outputs_that_are_off() {
    let lab = Lab::new(TWO_CONNECTED);
    let file = lab.test_file("60 s");
    lab.switch_on(&["second"]);
    let error = lab.fails(4, &["test", "run", &file]);
    assert!(error.contains("second is on"), "{error}");
    // It was on before and has nothing to do with the test.
    assert!(lab.instrument("second").output_on);
    lab.ok(&["stop"]);

    let program = env!("CARGO_BIN_EXE_denlab").replace('\\', "/");
    let driver = format!("driver: [\"{program}\", driver, simulated]}}\n  other");
    let setup = TWO_CONNECTED.replace("driver: simulated}\n  other", &driver);
    std::fs::write(lab.directory.path().join("denlab.yaml"), setup).unwrap();
    let mut instrument = lab.instrument("second");
    instrument.output_on = false;
    lab.prepare("second", &instrument);
    let error = lab.fails(4, &["test", "run", &file]);
    assert!(error.contains("second is a real instrument"), "{error}");
    // So the web UI knows when to ask.
    let status = lab.ok(&["status"]);
    let simulated = |name| {
        let mut views = status["instruments"].as_array().unwrap().iter();
        views.find(|view| view["name"] == name).unwrap()["simulated"].clone()
    };
    assert_eq!(
        (simulated("first"), simulated("second")),
        (true.into(), false.into())
    );

    // The driver is the simulated one, but DenLab does not know that. So it
    // evaluates without a model, and does not send one.
    let text = std::fs::read_to_string(&file)
        .unwrap()
        .replace("60 s", "1 s");
    let expected =
        "expected: [{signal: b, from: 300 ms, to: 900 ms, voltage: {min: 2 V}}], signals: {a: ";
    std::fs::write(&file, text.replacen("signals: {a: ", expected, 1)).unwrap();
    let run = lab.ok(&["test", "run", "--real", &file]);
    assert_eq!(run["verdict"], "passed", "{run}");
    assert_eq!(run["checks"][0]["mode"], "real");
}

/// @relation(OPS-006, scope=function)
#[test]
fn recording_contains_measurements_and_actions() {
    let lab = Lab::new(THREE);
    let error = lab.fails(4, &["record", "stop"]);
    assert!(error.contains("no recording is running"), "{error}");
    lab.ok(&["status"]);
    let id = lab.ok(&["record", "start"])["id"].clone();
    let id = id.as_str().unwrap();
    lab.fails(4, &["record", "start"]);
    assert_eq!(lab.ok(&["status"])["recording"]["id"], id);
    lab.switch_on(&["first"]);
    lab.fails(4, &["set", "second", "--voltage", "61 V"]);
    std::thread::sleep(Duration::from_secs(1));
    lab.ok(&["off", "first"]);
    // One that is still running can be read too.
    assert_eq!(lab.ok(&["record", "list"])[0]["stopped"], Value::Null);
    let output = lab.run(&["record", "export"]);
    let part = String::from_utf8(output.stdout).unwrap();
    assert!(part.contains(",first,true,"), "{part}");
    lab.ok(&["record", "stop"]);
    lab.ok(&["set", "third", "--voltage", "1 V"]);
    assert_eq!(lab.ok(&["status"])["recording"], Value::Null);

    // The same through the service and, without it, on the command line.
    let answer = lab.get(&format!("/api/v1/recordings/{id}/json"));
    assert!(
        answer.contains(&format!("filename=\"denlab-{id}.json\"")),
        "{answer}"
    );
    let (_, body) = answer.split_once("\r\n\r\n").unwrap();
    assert!(body.contains("\"stopped\": \"2"), "{body}");
    assert!(lab
        .get("/api/v1/recordings/1/json")
        .contains("404 Not Found"));
    lab.ok(&["stop"]);
    let file = lab.directory.path().join("out.json");
    let export = ["record", "export", "--output", file.to_str().unwrap()];
    assert!(lab.run(&export).status.success());
    lab.fails(1, &export);
    let json: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(json["id"], id);
    assert_eq!(json["units"]["volt"], "V");
    assert_eq!(json["setup"]["text"], THREE);
    assert!(json["stopped"].is_string());
    let events: Vec<_> = json["events"].as_array().unwrap().iter().collect();
    let actions: Vec<_> = events
        .iter()
        .map(|e| format!("{} {}", e["instrument"], e["action"]).replace('"', ""))
        .collect();
    assert_eq!(
        actions,
        ["first set", "first on", "second set", "first off"]
    );
    assert_eq!(
        (&events[0]["volt"], &events[0]["ampere"]),
        (&5.0.into(), &0.1.into())
    );
    let results: Vec<_> = events.iter().map(|e| &e["result"]).collect();
    assert_eq!(results, ["ok", "ok", "failed", "ok"]);
    assert!(events[2]["error"]
        .as_str()
        .unwrap()
        .contains("above the limit"));
    let measurements = json["measurements"].as_array().unwrap();
    for name in ["first", "second", "third"] {
        let number = measurements.iter().filter(|m| m["instrument"] == name);
        assert!(number.count() >= 5, "{name}");
    }
    let on = |m: &&Value| m["instrument"] == "first" && m["output_on"] == true;
    assert!(measurements.iter().filter(on).any(|m| m["set_volt"] == 5.0));

    let output = lab.run(&["record", "export", id]);
    let csv = String::from_utf8(output.stdout).unwrap();
    assert_eq!(csv.lines().count(), measurements.len() + 1);
    // From "sha256sum", so that it can be compared with the file.
    let hash = "174faf3ea4018bf70d1fa0709b9bbb3914d1e2a2cefba5d67d15f601c2276dff";
    assert_eq!(json["setup"]["sha256"], hash);
    assert!(
        csv.lines().skip(1).all(|line| line.ends_with(hash)),
        "{csv}"
    );
    lab.fails(2, &["record", "export", "../denlab"]);
}

/// @relation(OPS-006, SAF-013, scope=function)
#[test]
fn download_that_nobody_reads_does_not_keep_the_service() {
    let lab = Lab::new(ONE);
    let mut service = lab.serve();
    let id = lab.ok(&["record", "start"])["id"].clone();
    lab.ok(&["record", "stop"]);
    // More than the buffers of the connection take.
    let id = id.as_str().unwrap();
    let file = lab.state().join("recordings").join(id);
    let mut file = std::fs::File::options()
        .append(true)
        .open(file.with_extension("jsonl"))
        .unwrap();
    let line = "{\"measurement\":{\"instrument\":\"supply\"}}\n";
    file.write_all(line.repeat(1_000_000).as_bytes()).unwrap();
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, lab.port)).unwrap();
    let host = format!("Host: 127.0.0.1:{}", lab.port);
    let request = format!("GET /api/v1/recordings/{id}/json HTTP/1.1\r\n{host}\r\n\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    stream.read_exact(&mut [0; 100]).unwrap();
    lab.ok(&["stop"]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while service.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the service does not end");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// @relation(OPS-006, scope=function)
#[cfg(unix)]
#[test]
fn recordings_are_only_for_this_user() {
    use std::os::unix::fs::PermissionsExt;
    let lab = Lab::new(ONE);
    let id = lab.ok(&["record", "start"])["id"].clone();
    let folder = lab.state().join("recordings");
    let file = folder.join(id.as_str().unwrap()).with_extension("jsonl");
    for (path, mode) in [(folder, 0o700), (file, 0o600)] {
        let permissions = std::fs::metadata(path).unwrap().permissions();
        assert_eq!(permissions.mode() & 0o777, mode);
    }
}

/// @relation(OPS-006, scope=function)
#[test]
fn stopping_the_service_completes_the_recording() {
    let lab = Lab::new(ONE);
    lab.ok(&["record", "start"]);
    lab.switch_on(&["supply"]);
    lab.ok(&["stop"]);
    assert!(lab.ok(&["record", "list"])[0]["stopped"].is_string());
    let output = lab.run(&["record", "export", "--format", "json"]);
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let last = json["events"].as_array().unwrap().last().unwrap();
    assert_eq!(last["action"], "off");
}

/// @relation(SAF-013, scope=function)
#[cfg(unix)]
#[test]
fn terminating_switches_off() {
    let lab = Lab::new(ONE);
    let mut service = lab.serve();
    lab.switch_on(&["supply"]);
    let pid = service.id().to_string();
    assert!(Command::new("kill").arg(pid).status().unwrap().success());
    assert!(service.wait().unwrap().success());
    assert!(!lab.instrument("supply").output_on);
}

/// @relation(OPS-007, ARCH-011, scope=function)
#[test]
fn at_least_five_measurements_per_second() {
    let lab = Lab::new(ONE);
    lab.ok(&["status"]);
    let mut times = std::collections::BTreeSet::new();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(1) {
        let view = lab.ok(&["status", "supply"]);
        times.insert(view["state"]["time"].as_str().unwrap().to_string());
    }
    assert!(times.len() >= 5, "{times:?}");
}

/// @relation(SAF-020, scope=function)
#[test]
fn web_pages_cannot_use_the_service() {
    let lab = Lab::new(ONE);
    lab.ok(&["status"]);
    let own = format!("Host: 127.0.0.1:{}\r\n", lab.port);
    assert!(lab.http(&own).contains("200"));
    assert!(lab.http("Host: example.com\r\n").contains("403"));
    let foreign = format!("{own}Origin: https://example.com\r\n");
    assert!(lab.http(&foreign).contains("403"));
    // Another program on this computer that also delivers web pages.
    let other = format!("{own}Origin: http://127.0.0.1:1\r\n");
    assert!(lab.http(&other).contains("403"));
    let same = format!("Origin: http://127.0.0.1:{}\r\n", lab.port);
    let two = format!("{own}{same}Origin: https://example.com\r\n");
    assert!(lab.http(&two).contains("403"));
    // Browsers let foreign pages open a WebSocket.
    match lab.live("https://example.com") {
        Err(tungstenite::Error::Http(answer)) => assert_eq!(answer.status(), 403),
        _ => panic!("a foreign page gets the live values"),
    }
    // The web UI itself.
    let web = format!("{own}Origin: http://127.0.0.1:{}\r\n", lab.port);
    assert!(lab.http(&web).contains("200"));
}

/// @relation(ARCH-010, INS-002, OPS-005, scope=function)
#[test]
fn live_values_arrive_without_a_request() {
    let lab = Lab::new(ONE);
    let mut service = lab.serve();
    let mut live = lab.live(&format!("http://127.0.0.1:{}", lab.port)).unwrap();
    let view = live.until(|view| view["connection"] == "connected" && !view["state"].is_null());
    assert_eq!(view["name"], "supply");
    assert_eq!(view["state"]["output_on"], false);
    // What another client does, such as the command line.
    lab.switch_on(&["supply"]);
    let view = live.until(|view| view["state"]["output_on"] == true);
    assert_eq!(view["state"]["set_volt"], 5.0);
    live.until(|view| view["state"]["regulation"] == "CC");

    // An open web UI does not keep the service from ending.
    lab.ok(&["stop"]);
    let deadline = Instant::now() + Duration::from_secs(5);
    while service.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the service does not end");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// @relation(MOD-010, scope=function)
#[test]
fn web_ui_gets_the_connections() {
    let nets = "connections: {vin: [supply.+, adapter.X1, dut.VIN]}\ndut: {name: Board}\n\
                adapter: {name: Needle bed}\nstation: {name: Bench 2}\n";
    let lab = Lab::new(&format!("{ONE}{nets}"));
    lab.ok(&["status"]);
    let answer = lab.get("/api/v1/setup");
    let expected = r#"{"adapter":{"name":"Needle bed"},"connections":{"vin":["supply.+","adapter.X1","dut.VIN"]},"dut":{"name":"Board"},"station":{"name":"Bench 2"}}"#;
    assert!(answer.ends_with(expected), "{answer}");
}

/// @relation(ARCH-003, OPS-003, scope=function)
#[test]
fn service_delivers_the_web_ui_unless_switched_off() {
    let lab = Lab::new(ONE);
    let mut service = lab.serve();
    assert!(lab.get("/").contains("404"));
    std::fs::create_dir_all(lab.web().join("assets")).unwrap();
    std::fs::write(lab.web().join("index.html"), "the page").unwrap();
    std::fs::write(lab.web().join("assets/app.js"), "the script").unwrap();
    let page = lab.get("/");
    assert!(
        page.contains("200 OK") && page.ends_with("the page"),
        "{page}"
    );
    assert!(page.contains("content-type: text/html"), "{page}");
    let socket = format!("connect-src 'self' ws://127.0.0.1:{};", lab.port);
    assert!(page.contains(&socket), "{page}");
    let script = lab.get("/assets/app.js");
    assert!(script.contains("content-type: text/javascript"), "{script}");
    assert!(script.ends_with("the script"), "{script}");
    for path in [
        "/../denlab.yaml",
        "/assets/../../denlab.yaml",
        "//etc/passwd",
        "/none",
    ] {
        let answer = lab.get(path);
        assert!(answer.contains("404 Not Found"), "{path}: {answer}");
    }
    lab.ok(&["stop"]);
    service.wait().unwrap();

    let mut service = lab.serve_with(&["--no-web"]);
    assert!(lab.get("/").contains("404 Not Found"));
    assert_eq!(lab.ok(&["status"])["instruments"][0]["name"], "supply");
    lab.ok(&["stop"]);
    service.wait().unwrap();
}

/// @relation(MOD-002, OPS-002, scope=function)
#[test]
fn wrong_setup_does_not_start() {
    let lab = Lab::new("instruments:\n  supply: {class: PowerSupply}\n");
    for command in ["check", "status", "serve"] {
        let error = lab.fails(3, &[command]);
        assert!(error.contains("denlab.yaml:2:"), "{error}");
    }
}

#[test]
fn other_setup_is_not_mixed_up() {
    let lab = Lab::new(ONE);
    lab.ok(&["status"]);
    std::fs::write(lab.directory.path().join("other.yaml"), THREE).unwrap();
    let error = lab.fails(6, &["--setup", "other.yaml", "status"]);
    assert!(error.contains("denlab stop"), "{error}");
}

/// This test program is also a driver of its own, with another version of the
/// protocol. The setup starts it with a command, like any foreign driver.
///
/// This program as a driver that the service rejects after its greeting.
fn rejected_after(hello: denlab_core::protocol::Hello) {
    use denlab_core::{driver, protocol as pb};
    use prost::Message;
    use zeromq::{DealerSocket, Socket, SocketOptions, SocketRecv, SocketSend};

    // Without a token, it is called as the switch-off function.
    let Ok(token) = std::env::var(driver::TOKEN) else {
        return;
    };
    let answer = tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut options = SocketOptions::default();
        options.peer_identity(token.parse().unwrap());
        let mut socket = DealerSocket::with_options(options);
        let endpoint = std::env::var(driver::ENDPOINT).unwrap();
        socket.connect(&endpoint).await.unwrap();
        let hello = pb::ToService {
            body: Some(pb::to_service::Body::Hello(hello)),
            ..Default::default()
        };
        socket.send(hello.encode_to_vec().into()).await.unwrap();
        let answer = socket.recv().await.unwrap();
        pb::ToDriver::decode(&answer.get(0).unwrap()[..]).unwrap()
    });
    let body = answer.body.unwrap();
    assert!(matches!(body, pb::to_driver::Body::Reject(_)));
}

/// @relation(ARCH-012, INS-004, scope=function)
#[test]
fn driver_with_another_protocol_version_is_rejected() {
    use denlab_core::{driver, protocol as pb};
    if std::env::var_os(driver::CONFIG).is_some() {
        rejected_after(pb::Hello {
            protocol_version: 99,
            instrument_class: "PowerSupply".into(),
            ..Default::default()
        });
        return;
    }
    let program = std::env::current_exe().unwrap();
    let name = "driver_with_another_protocol_version_is_rejected";
    let command = serde_json::to_string(&[program.to_str().unwrap(), "--exact", name]).unwrap();
    let lab = Lab::new(&format!(
        "instruments:\n  supply: {{class: PowerSupply, driver: {command}}}\n"
    ));
    let view = lab.ok(&["status", "supply"]);
    assert_eq!(view["connection"], "rejected");
    let error = view["error"].as_str().unwrap();
    assert!(
        error.contains("version 5") && error.contains("version 99"),
        "{error}"
    );
}

const SCOPE: &str = "instruments:
  scope: {class: Oscilloscope, driver: simulated}
  supply: {class: PowerSupply, driver: simulated}
connections:
  out: [supply.+, scope.CH1, dut.OUT]
  ground: [supply.-, scope.GND, dut.GND]
";

/// @relation(INS-025, scope=function)
#[test]
fn oscilloscope_captures_all_samples_around_the_trigger() {
    let lab = Lab::new(SCOPE);
    let capture = lab.ok(&[
        "capture",
        "scope",
        "--channel",
        "1=500 mV",
        "--channel",
        "2",
        "--time",
        "100 us",
        "--trigger",
        "1 V",
        "--falling",
        "-o",
        "capture.csv",
    ]);
    assert_eq!(capture["trigger_sample"], 1250);
    assert_eq!(capture["channels"][0]["number"], 1);
    assert_eq!(capture["channels"][1]["clipped"], false);
    let volts = capture["channels"][0]["volt"].as_array().unwrap();
    assert_eq!((&volts[1249], &volts[1250]), (&json!(2.0), &json!(0.0)));
    let csv = std::fs::read_to_string(lab.directory.path().join("capture.csv")).unwrap();
    assert_eq!(csv.lines().count(), 1 + volts.len());
    assert_eq!(csv.lines().nth(1251), Some("0.000000e0,0,2"));

    // A file is never overwritten, and JSON has the same content.
    let again = ["capture", "scope", "--channel", "1", "--time", "1 ms", "-o"];
    let error = lab.fails(1, &[&again[..], &["capture.csv"]].concat());
    assert!(error.contains("already exists"), "{error}");
    let shown = lab.ok(&[&again[..], &["capture.json"]].concat());
    let json = std::fs::read(lab.directory.path().join("capture.json")).unwrap();
    assert_eq!(shown, serde_json::from_slice::<Value>(&json).unwrap());
    lab.ok(&["stop"]);
}

/// @relation(INS-025, scope=function)
#[test]
fn oscilloscope_only_captures() {
    let lab = Lab::new(SCOPE);
    let status = lab.ok(&["status", "scope"]);
    assert_eq!(status["connection"], "connected");
    assert_eq!(status["state"], Value::Null);
    for command in [
        &["on", "scope"][..],
        &["off", "scope"],
        &["release", "scope"],
        &["measure", "scope"],
        &["set", "scope", "--voltage", "1 V"],
    ] {
        let error = lab.fails(4, command);
        assert!(error.contains("is an oscilloscope"), "{error}");
    }
    let capture = |name, channel| ["capture", name, "--channel", channel, "--time", "1 ms"];
    let error = lab.fails(4, &capture("supply", "1"));
    assert!(error.contains("not an oscilloscope"), "{error}");
    let error = lab.fails(5, &capture("scope", "7"));
    assert!(error.contains("no channel 7"), "{error}");
    // It has nothing to switch off.
    let off = lab.ok(&["all-off"]);
    let outputs = off["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 1, "{off}");
    assert_eq!(outputs[0]["name"], "supply");
    lab.ok(&["stop"]);
}

/// The service reads every instrument all the time and gives up after 1 s
/// without an answer. That must not happen while a trigger is awaited.
///
/// @relation(INS-025, scope=function)
#[test]
fn waiting_for_a_trigger_does_not_lose_the_connection() {
    let lab = Lab::new(SCOPE);
    lab.ok(&["set", "supply", "--voltage", "5 V", "--current", "1 A"]);
    lab.ok(&["on", "supply"]);
    let error = lab.fails(
        5,
        &[
            "capture",
            "scope",
            "--channel",
            "1",
            "--time",
            "1 ms",
            "--trigger",
            "3 V",
        ],
    );
    assert!(error.contains("no trigger within 2 s"), "{error}");
    assert_eq!(lab.ok(&["status", "scope"])["connection"], "connected");
    assert_eq!(lab.ok(&["status", "supply"])["state"]["output_on"], true);
    lab.ok(&["stop"]);
}

/// The command must not wait for the time that the capture could have taken.
///
/// @relation(SAF-008, INS-025, scope=function)
#[test]
fn driver_that_ends_during_a_capture_ends_the_command() {
    let lab = Lab::new(SCOPE);
    lab.ok(&["set", "supply", "--voltage", "5 V"]);
    lab.fault("scope", "crash-capture");
    let started = Instant::now();
    let capture = ["capture", "scope", "--channel", "1", "--time", "1 ms"];
    let error = lab.fails(5, &capture);
    assert!(error.contains("the driver does not answer"), "{error}");
    assert!(started.elapsed() < Duration::from_secs(4));
    lab.ok(&["stop"]);
}

/// The instrument still answers when the service reads it.
///
/// @relation(SAF-008, INS-025, scope=function)
#[test]
fn connection_lost_during_a_capture_switches_off_the_outputs() {
    let lab = Lab::new(SCOPE);
    lab.ok(&["set", "supply", "--voltage", "5 V", "--current", "1 A"]);
    lab.ok(&["on", "supply"]);
    let capture = ["capture", "scope", "--channel", "1", "--time", "1 ms"];
    let huge = [&capture[..], &["--trigger", "1 V", "--timeout", "1e20 s"]].concat();
    lab.fails(4, &huge);
    lab.fault("scope", "lost-capture");
    let error = lab.fails(5, &capture);
    assert!(error.contains("the capture was aborted"), "{error}");
    let deadline = Instant::now() + Duration::from_secs(5);
    while lab.ok(&["status", "supply"])["state"]["output_on"] == true {
        assert!(Instant::now() < deadline, "the output is still on");
    }
    lab.ok(&["stop"]);
}

/// @relation(SAF-008, scope=function)
#[test]
fn lost_oscilloscope_switches_off_the_outputs() {
    let lab = Lab::new(SCOPE);
    lab.ok(&["set", "supply", "--voltage", "5 V", "--current", "1 A"]);
    lab.ok(&["on", "supply"]);
    let fault = mock::fault(&lab.state(), "scope");
    std::fs::write(&fault, "lost").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while lab.ok(&["status", "supply"])["state"]["output_on"] == true {
        assert!(Instant::now() < deadline, "the output is still on");
        std::thread::sleep(Duration::from_millis(50));
    }
    let status = lab.ok(&["status", "scope"]);
    assert_eq!(status["connection"], "lost");
    // It has no output that could still be on.
    let error = status["error"].as_str().unwrap();
    assert!(!error.contains("output"), "{error}");
    std::fs::remove_file(&fault).unwrap();
    lab.ok(&["stop"]);
}

/// The instrument has a third output, which the setup does not use.
const OUTPUTS: &str = "instruments:
  supply:
    class: PowerSupply
    driver: simulated
    outputs:
      ch1: {limits: {voltage: 12 V}}
      ch2: {limits: {voltage: 5 V}}
    simulation:
      outputs:
        ch1: {load: 10 Ohm}
        ch2: {ratings: {current: 2 A}}
        ch3: {}
connections:
  a: [supply.ch1.+, dut.A]
  b: [supply.ch2.+, dut.B]
  ground: [supply.ch1.-, supply.ch2.-, dut.GND]
";
const ALL_OUTPUTS: [&str; 3] = ["supply.ch1", "supply.ch2", "supply.ch3"];

impl Lab {
    /// Somebody switches on the third output on the instrument itself.
    fn switch_on_third(&self) {
        let on = mock::Output {
            output_on: true,
            set_volt: 3.3,
            ..Default::default()
        };
        self.prepare("supply.ch3", &on);
    }

    fn outputs_on(&self) -> Vec<&str> {
        let on = |name: &&str| self.instrument(name).output_on;
        ALL_OUTPUTS.into_iter().filter(on).collect()
    }
}

/// @relation(INS-017, MOD-014, SAF-016, scope=function)
#[test]
fn outputs_are_operated_separately() {
    let lab = Lab::new(OUTPUTS);
    let status = lab.ok(&["status"]);
    let views = status["instruments"].as_array().unwrap();
    let names: Vec<_> = views.iter().map(|view| &view["name"]).collect();
    assert_eq!(names, ["supply.ch1", "supply.ch2"]);

    lab.ok(&["set", "supply.ch1", "--voltage", "11 V", "--current", "2 A"]);
    lab.ok(&["set", "supply.ch2", "--voltage", "5 V", "--current", "1 A"]);
    let current = &["--current", "3 A"][..];
    for (code, name, values, reason) in [
        (4, "supply.ch2", &["--voltage", "6 V"][..], "limit of 5 V"),
        (4, "supply.ch2", current, "more than the 2 A"),
        (
            4,
            "supply",
            current,
            "name one of them: supply.ch1, supply.ch2",
        ),
        (2, "supply.ch3", current, "there is no instrument"),
    ] {
        let error = lab.fails(code, &[&["set", name], values].concat());
        assert!(error.contains(reason), "{error}");
    }
    let error = lab.fails(4, &["on", "supply"]);
    assert!(error.contains("name one of them"), "{error}");
    let error = lab.fails(2, &["on", "supply.ch3"]);
    assert!(error.contains("there is no instrument"), "{error}");
    assert_eq!(lab.instrument("supply.ch3"), mock::Output::default());

    let view = lab.ok(&["on", "supply.ch1"]);
    assert_eq!(view["name"], "supply.ch1");
    assert_eq!(view["state"]["ampere"], 1.1);
    assert_eq!(lab.instrument("supply.ch1").ovp_volt, Some(12.0));
    assert_eq!(lab.outputs_on(), ["supply.ch1"]);
    lab.ok(&["on", "supply.ch2"]);
    lab.switch_on_third();
    let measured = lab.ok(&["measure", "supply"]);
    for view in measured.as_array().unwrap() {
        let warning = view["warnings"][0].as_str().unwrap();
        assert!(warning.contains("ch3 is on"), "{warning}");
    }

    let view = lab.ok(&["off", "supply.ch1"]);
    assert_eq!(view["state"]["output_on"], false);
    assert_eq!(lab.outputs_on(), ["supply.ch2", "supply.ch3"]);
    // The whole instrument, also the output that the setup does not name.
    assert_eq!(lab.ok(&["off", "supply"]).as_array().unwrap().len(), 2);
    assert!(lab.outputs_on().is_empty());

    lab.ok(&["on", "supply.ch2"]);
    lab.switch_on_third();
    let results = lab.ok(&["all-off"]);
    assert_eq!(
        results["outputs"].as_array().map(Vec::len),
        Some(1),
        "{results}"
    );
    assert!(lab.outputs_on().is_empty());
}

/// @relation(SAF-009, SAF-010, SAF-016, scope=function)
#[test]
fn all_outputs_of_an_instrument_go_off_when_in_doubt() {
    // The driver does not confirm that one output is off.
    let lab = Lab::new(OUTPUTS);
    lab.switch_on(&["supply.ch1", "supply.ch2"]);
    lab.switch_on_third();
    lab.fault("supply", "hang");
    lab.ok(&["off", "supply.ch1"]);
    assert!(lab.outputs_on().is_empty());

    // The service is gone.
    let lab = Lab::new(OUTPUTS);
    let mut service = lab.serve();
    lab.switch_on(&["supply.ch1"]);
    lab.switch_on_third();
    service.kill().unwrap();
    service.wait().unwrap();
    lab.time_until_off(&ALL_OUTPUTS, Duration::from_secs(5));
}

/// @relation(SAF-007, SAF-008, SAF-013, SAF-016, scope=function)
#[test]
fn outputs_without_a_name_in_the_setup_go_off_too() {
    let other = "  other: {class: PowerSupply, driver: simulated}\nconnections:";
    let lab = Lab::new(&OUTPUTS.replace("connections:", other));
    // The driver of this instrument crashes, or the one of another instrument.
    for name in ["supply", "other"] {
        lab.within_15_s(|| lab.run(&["on", "supply.ch1"]).status.success());
        lab.switch_on_third();
        lab.fault(name, "crash");
        lab.time_until_off(&ALL_OUTPUTS, Duration::from_secs(5));
        std::fs::remove_file(mock::fault(&lab.state(), name)).unwrap();
        lab.within_15_s(|| {
            lab.ok(&["status", name])
                .to_string()
                .contains("\"connected\"")
        });
    }
    lab.ok(&["on", "supply.ch1"]);
    lab.switch_on_third();
    lab.ok(&["stop"]);
    assert!(lab.outputs_on().is_empty());
}

/// @relation(MOD-014, scope=function)
#[test]
fn setup_must_name_outputs_that_the_instrument_has() {
    let named =
        "    outputs:\n      ch1: {limits: {voltage: 12 V}}\n      ch2: {limits: {voltage: 5 V}}\n";
    let without = OUTPUTS.split("connections:").next().unwrap();
    assert!(without.contains(named));
    for (outputs, reason) in [
        (
            "",
            "The setup must name those it uses in \"outputs\": ch1, ch2, ch3",
        ),
        (
            "    outputs: {ch4: {}}\n",
            "no output \"ch4\", only: ch1, ch2, ch3",
        ),
    ] {
        let lab = Lab::new(&without.replace(named, outputs));
        let view = &lab.ok(&["status"])["instruments"][0];
        assert_eq!(view["connection"], "rejected", "{view}");
        let error = view["error"].as_str().unwrap();
        assert!(error.contains(reason), "{error}");
    }
}

/// @relation(INS-017, SAF-016, TST-008, scope=function)
#[test]
fn outputs_of_one_instrument_are_signals_of_a_test() {
    let lab = Lab::new(OUTPUTS);
    let file = lab.test_file("1200 ms");
    // Different voltages, which must not be mixed up.
    let text = std::fs::read_to_string(&file).unwrap();
    let expected = "expected: [\
        {signal: a, from: 300 ms, to: 700 ms, voltage: {max: 4 V}, current: {min: 100 mA}}, \
        {signal: b, from: 300 ms, to: 700 ms, voltage: {min: 4.9 V}, current: {max: 0 A}}], \
        model: {load: {type: load, hi: dut.A, lo: dut.GND, resistance: 10 Ohm}}, signals: {a: ";
    let text = text.replacen("signals: {a: ", expected, 1);
    let (a, b) = text.split_once("b: {").unwrap();
    let b = b.replacen("voltage: 2 V", "voltage: 5 V", 1);
    let b = b.replacen("voltage: 4 V", "voltage: 5 V", 1);
    std::fs::write(&file, format!("{a}b: {{{b}")).unwrap();
    lab.ok(&["record", "start"]);
    let run = lab.ok(&["test", "run", &file]);
    assert_eq!(run["verdict"], "passed", "{run}");
    lab.ok(&["record", "stop"]);
    let recorded = lab.run(&["test", "from-recording"]);
    let recorded = String::from_utf8(recorded.stdout).unwrap();
    for signal in ["supply.ch1:", "supply.ch2:", "hi: dut.A", "hi: dut.B"] {
        assert!(recorded.contains(signal), "{recorded}");
    }

    // A test that ends well leaves the other outputs alone.
    lab.switch_on_third();
    lab.ok(&["test", "run", &file]);
    assert_eq!(lab.outputs_on(), ["supply.ch3"]);
    let test = lab.start_test_with(&lab.test_file("60 s"), ["supply.ch1", "supply.ch2"]);
    lab.ok(&["off", "supply.ch2"]);
    assert_eq!(lab.aborted(test), "supply.ch2 was switched off");
    assert!(lab.outputs_on().is_empty());
}

/// @relation(INS-018, SAF-019, scope=function)
#[test]
fn output_with_a_fixed_voltage() {
    let lab = Lab::new(
        "instruments:
  supply:
    class: PowerSupply
    driver: simulated
    outputs:
      select: {limits: {voltage: 5 V}}
      logic: {limits: {voltage: 5 V, current: 3 A}}
      high: {limits: {voltage: 4 V}}
      open: {limits: {voltage: 5 V, current: 1 A}}
      ocp: {limits: {voltage: 5 V, current: 1 A}}
    simulation:
      outputs:
        select: {ratings: {voltages: [3.3 V, 5 V]}}
        logic: {load: 5 Ohm, ratings: {voltages: [5 V], current: 3 A, fixed_voltage: true, \
           fixed_current: true, not_measured: true, without_thresholds: true}}
        high: {ratings: {voltages: [3.3 V, 5 V], fixed_voltage: true}}
        ocp: {ratings: {voltages: [5 V], current: 3 A, fixed_voltage: true, fixed_current: true}}
        open: {ratings: {voltages: [5 V], fixed_voltage: true, fixed_current: true, \
           without_thresholds: true}}
connections:
  a: [supply.logic.+, dut.A]
  b: [supply.select.+, dut.B]
  c: [supply.high.+, dut.C]
  ground: [supply.logic.-, supply.select.-, supply.high.-, dut.GND]
",
    );
    // Only certain values can be set.
    let set = |name: &'static str, volt: &'static str| ["set", name, "--voltage", volt];
    lab.ok(&set("supply.select", "3.3 V"));
    let error = lab.fails(4, &set("supply.select", "4 V"));
    assert!(error.contains("only 3.3 V or 5 V"), "{error}");

    // The right value is accepted, although nothing can be set.
    lab.ok(&[
        "set",
        "supply.logic",
        "--voltage",
        "5 V",
        "--current",
        "3 A",
    ]);
    for (values, reason) in [
        (["--voltage", "3.3 V"], "only 5 V"),
        (["--current", "1 A"], "fixed at 3 A"),
    ] {
        let error = lab.fails(4, &[&["set", "supply.logic"][..], &values].concat());
        assert!(error.contains(reason), "{error}");
    }
    let view = lab.ok(&["on", "supply.logic"]);
    let state = &view["state"];
    assert_eq!(
        (&state["set_volt"], &state["set_ampere"]),
        (&5.0.into(), &3.0.into())
    );
    for measured in ["volt", "ampere", "watt"] {
        assert!(state[measured].is_null(), "{state}");
    }
    let text = lab.run(&["status", "supply.logic"]).stdout;
    let text = String::from_utf8(text).unwrap();
    for part in [
        "Set:      5 V, 3 A",
        "voltage unknown, current unknown, power unknown",
        "5 V (fixed), 3 A (fixed)",
    ] {
        assert!(text.contains(part), "{text}");
    }
    lab.ok(&["off", "supply.logic"]);

    // The instrument does not say that 5 V is selected, and nobody knows the
    // current of the last one.
    for (name, reason) in [
        ("supply.high", "5 V is above the limit of 4 V"),
        ("supply.open", "the current is unknown"),
    ] {
        let error = lab.fails(4, &["on", name]);
        assert!(error.contains(reason), "{error}");
        assert!(!lab.instrument(name).output_on);
    }
    // It was on before, so nobody knows whether OCP protects it.
    let on = mock::Output {
        output_on: true,
        ..Default::default()
    };
    lab.prepare("supply.high", &on);
    let warnings = lab.ok(&["measure", "supply.high"])["warnings"].to_string();
    assert!(
        warnings.contains("5 V is above the limit of 4 V"),
        "{warnings}"
    );
    lab.prepare("supply.ocp", &on);
    let warnings = lab.ok(&["measure", "supply.ocp"])["warnings"].to_string();
    assert!(
        warnings.contains("3 A is above the limit of 1 A"),
        "{warnings}"
    );
    lab.ok(&["off", "supply"]);
    let view = lab.ok(&["on", "supply.ocp"]);
    assert_eq!(view["warnings"], serde_json::json!([]));
    lab.ok(&["off", "supply"]);

    // The test sets 5 V and 3 A at first. A ramp is not possible.
    let test = |events: &str, expected: &str| {
        let text = format!(
            "name: a\nsteps:\n- {{name: b, duration: 500 ms, {expected}signals: \
             {{a: {{type: dc_supply, hi: dut.A, lo: dut.GND, events: [{events}]}}}}}}\n"
        );
        let file = lab.directory.path().join("fixed.yaml");
        std::fs::write(&file, text).unwrap();
        file.to_str().unwrap().to_string()
    };
    let on = "{at: 0 s, voltage: 5 V, current_limit: 3 A, output: true}";
    lab.ok(&["test", "run", &test(on, "")]);
    let voltage = "expected: [{signal: a, from: 0 s, to: 400 ms, voltage: {min: 4 V}}], ";
    let error = lab.fails(4, &["test", "run", &test(on, voltage)]);
    assert!(error.contains("does not measure the voltage"), "{error}");
    // Its set value is not a measurement either.
    let wait = "model: {}, wait_until: [{at: 0 s, signal: a, voltage: {min: 4 V}, timeout: 1 s}], ";
    let error = lab.fails(4, &["test", "run", &test(on, wait)]);
    assert!(error.contains("does not measure the voltage"), "{error}");
    let other = on.replace("5 V", "3 V");
    let error = lab.fails(4, &["test", "run", &test(&other, "")]);
    assert!(error.contains("only 5 V"), "{error}");
    let unknown = test(&on.replace("3 A", "1 A").replace("5 V", "3.3 V"), "");
    let text = std::fs::read_to_string(&unknown).unwrap();
    std::fs::write(&unknown, text.replace("dut.A", "dut.C")).unwrap();
    let error = lab.fails(4, &["test", "run", &unknown]);
    assert!(error.contains("an unknown voltage"), "{error}");
    assert!(!lab.instrument("supply.logic").output_on);
}

/// @relation(SAF-018, SAF-019, scope=function)
#[test]
fn output_that_cannot_be_switched() {
    let always = "voltages: [12 V], current: 1 A, fixed_voltage: true, fixed_current: true, \
        not_switchable: true";
    let lab = Lab::new(&format!(
        "instruments:
  supply:
    class: PowerSupply
    driver: simulated
    outputs:
      ch1: {{limits: {{voltage: 5 V}}}}
      always: {{limits: {{voltage: 12 V}}}}
    simulation:
      outputs:
        ch1: {{}}
        always: {{ratings: {{{always}}}}}
        hidden: {{ratings: {{{always}}}}}
  alone:
    class: PowerSupply
    driver: simulated
    limits: {{voltage: 5 V}}
    simulation: {{ratings: {{{always}}}}}
connections:
  a: [supply.always.+, dut.A]
  ground: [supply.always.-, dut.GND]
"
    ));
    lab.ok(&["set", "supply.ch1", "--voltage", "5 V", "--current", "1 A"]);
    let view = lab.ok(&["on", "supply.ch1"]);
    // The setup does not name this one, so nothing else would show it.
    let warnings = view["warnings"].to_string();
    assert!(warnings.contains("hidden may be on"), "{warnings}");
    let status = lab.ok(&["status", "supply.always"]);
    assert_eq!(status["state"]["output_on"], true);
    let text = lab.run(&["status", "supply.always"]).stdout;
    let text = String::from_utf8(text).unwrap();
    assert!(
        text.contains("may be on, DenLab cannot switch it"),
        "{text}"
    );
    for command in [
        ["on", "supply.always"],
        ["off", "supply.always"],
        ["off", "alone"],
    ] {
        let error = lab.fails(4, &command);
        assert!(error.contains("cannot switch"), "{error}");
    }

    // Nobody can lower the 12 V of the last one, also if it is not connected.
    let too_high = |lab: &Lab| {
        let view = lab.ok(&["status", "alone"]);
        let warnings = view["warnings"].to_string();
        assert!(
            warnings.contains("12 V is above the limit of 5 V"),
            "{warnings}"
        );
        view["connection"].clone()
    };
    assert_eq!(too_high(&lab), "connected");
    lab.fault("alone", "lost");
    let deadline = Instant::now() + Duration::from_secs(5);
    while too_high(&lab) != "lost" {
        assert!(Instant::now() < deadline, "the connection is not lost");
    }
    // Only now, the service switches off the others.
    while lab.instrument("supply.ch1").output_on {
        assert!(Instant::now() < deadline, "the other output is still on");
        std::thread::sleep(Duration::from_millis(5));
    }
    // The unnamed one is still shown while its instrument is not connected.
    let deadline = Instant::now() + Duration::from_secs(5);
    lab.fault("supply", "lost");
    loop {
        let view = lab.ok(&["status", "supply.ch1"]);
        let warnings = view["warnings"].to_string();
        assert!(warnings.contains("hidden may be on"), "{view}");
        if view["connection"] == "lost" {
            break;
        }
        assert!(Instant::now() < deadline, "the connection is not lost");
    }
    std::fs::remove_file(mock::fault(&lab.state(), "supply")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while lab.ok(&["status", "supply.ch1"])["connection"] != "connected" {
        assert!(
            Instant::now() < deadline,
            "the instrument does not come back"
        );
    }

    let events = "{at: 0 s, voltage: 12 V, current_limit: 1 A, output: true}";
    let file = lab.directory.path().join("always.yaml");
    let test = format!(
        "name: a\nsteps:\n- {{name: b, duration: 500 ms, signals: \
         {{a: {{type: dc_supply, hi: dut.A, lo: dut.GND, events: [{events}]}}}}}}\n"
    );
    std::fs::write(&file, test).unwrap();
    let error = lab.fails(4, &["test", "run", file.to_str().unwrap()]);
    assert!(error.contains("a test cannot use it"), "{error}");

    // The driver still confirms that the other output is off.
    lab.ok(&["on", "supply.ch1"]);
    let results = lab.ok(&["all-off"]);
    let outputs = results["outputs"].as_array().unwrap();
    assert_eq!(outputs.len(), 1, "{results}");
    assert_eq!(outputs[0]["detail"], "confirmed by the instrument");
    let expected = ["alone", "supply.always", "supply.hidden"];
    assert_eq!(results["not_switchable"], serde_json::json!(expected));
    assert!(!lab.instrument("supply.ch1").output_on);
    // So does the switch-off function.
    lab.ok(&["on", "supply.ch1"]);
    lab.fault("supply", "hang");
    let results = lab.ok(&["all-off"]);
    assert_eq!(results["outputs"][0]["off"], true, "{results}");
    assert!(!lab.instrument("supply.ch1").output_on);
}

/// The driver is rejected because the setup is wrong. All the same, an output
/// that cannot be switched must not be reported as off.
///
/// @relation(SAF-018, scope=function)
#[test]
fn rejected_driver_has_said_what_cannot_be_switched() {
    let lab = Lab::new(
        "instruments:
  supply:
    class: PowerSupply
    driver: simulated
    outputs: {wrong: {}}
    simulation: {outputs: {ch1: {}, always: {ratings: {not_switchable: true}}}}
",
    );
    assert_eq!(lab.ok(&["status", "supply"])["connection"], "rejected");
    let results = lab.ok(&["all-off"]);
    assert_eq!(
        results["not_switchable"],
        serde_json::json!(["supply.always"])
    );
}

/// @relation(INS-019, scope=function)
#[test]
fn power_of_all_outputs_together() {
    let lab = Lab::new(&OUTPUTS.replace(
        "    simulation:\n",
        "    simulation:\n      total_power: 20 W\n      connected_terminals: [[ch1.-, ch2.-]]\n",
    ));
    let status = lab.ok(&["status", "supply.ch1"]);
    assert_eq!(status["total_watt"], 20.0);
    // Both are connected to the same net.
    assert_eq!(status["warnings"].to_string(), "[]");
    lab.ok(&["set", "supply.ch1", "--voltage", "5 V", "--current", "3 A"]);
    lab.ok(&["set", "supply.ch2", "--voltage", "5 V", "--current", "2 A"]);
    lab.ok(&["on", "supply.ch1"]);
    let error = lab.fails(4, &["on", "supply.ch2"]);
    assert!(error.contains("can deliver 25 W"), "{error}");
    assert!(
        error.contains("supply.ch1 15 W, supply.ch2 10 W"),
        "{error}"
    );
    assert!(!lab.instrument("supply.ch2").output_on);
    lab.ok(&["set", "supply.ch2", "--current", "1 A"]);
    lab.ok(&["on", "supply.ch2"]);
    let error = lab.fails(4, &["set", "supply.ch1", "--current", "3.1 A"]);
    assert!(error.contains("20.5 W"), "{error}");
    // Nobody can lower the sum in one step, so lowering is always possible.
    lab.switch_on_third();
    let mut third = lab.instrument("supply.ch3");
    third.set_ampere = 1.0;
    lab.prepare("supply.ch3", &third);
    lab.ok(&["set", "supply.ch1", "--current", "2.9 A"]);
    // The output that the setup does not name counts too.
    lab.ok(&["off", "supply.ch2"]);
    lab.ok(&["set", "supply.ch2", "--current", "0.7 A"]);
    let error = lab.fails(4, &["on", "supply.ch2"]);
    assert!(error.contains("supply.ch3 3.3 W"), "{error}");
    lab.ok(&["all-off"]);

    // A test says it before it switches anything on.
    let signal = |hi: &str, at: &str, ampere: u32| {
        format!(
            "{hi}: {{type: dc_supply, hi: dut.{hi}, lo: dut.GND, events: [{{at: {at}, \
             voltage: 5 V, current_limit: {ampere} A, output: true}}]}}"
        )
    };
    let file = lab.directory.path().join("test.yaml");
    let write = |second: u32| {
        let signals = [signal("A", "0 s", 3), signal("B", "0.2 s", second)].join(", ");
        let test =
            format!("name: T\nsteps: [{{name: Both, duration: 0.4 s, signals: {{{signals}}}}}]\n");
        std::fs::write(&file, test).unwrap();
    };
    write(2);
    let run = ["test", "run", "--real", file.to_str().unwrap()];
    let error = lab.fails(4, &run);
    assert!(
        error.contains("step \"Both\": at 0.2 s: all outputs together"),
        "{error}"
    );
    // Nothing was switched on.
    assert!(lab.outputs_on().is_empty());
    write(1);
    lab.ok(&run);
    // Together, both always have 20 W, so the falling one must be first.
    let ramp = |hi: &str, from: u32, to: u32| {
        format!(
            "{hi}: {{type: dc_supply, hi: dut.{hi}, lo: dut.GND, events: [{{at: 0 s, \
             voltage: 5 V, current_limit: {from} A, output: true}}, {{at: 0.4 s, \
             current_limit: {to} A, transition: linear}}]}}"
        )
    };
    for (first, second) in [((3, 2), (1, 2)), ((2, 3), (2, 1))] {
        let signals = [ramp("A", first.0, first.1), ramp("B", second.0, second.1)].join(", ");
        let test =
            format!("name: T\nsteps: [{{name: Ramps, duration: 0.5 s, signals: {{{signals}}}}}]\n");
        std::fs::write(&file, test).unwrap();
        lab.ok(&run);
    }
}

/// The sum stays at 20 W, whichever output falls. So it must be first.
///
/// @relation(INS-019, SAF-017, scope=function)
#[test]
fn power_of_outputs_that_only_switch_together() {
    let switched = |ch: &str, other| format!("{ch}: {{ratings: {{switched_with: [{other}]}}}}");
    let mut setup = OUTPUTS.replace(
        "    simulation:\n",
        "    simulation:\n      total_power: 20 W\n",
    );
    setup = setup.replace("ch1: {load: 10 Ohm}", &switched("ch1", "ch2"));
    setup = setup.replace("ch2: {ratings: {current: 2 A}}", &switched("ch2", "ch1"));
    let lab = Lab::new(&setup);
    let file = lab.directory.path().join("test.yaml");
    for (a, b) in [((2, 3), (2, 1)), ((2, 1), (2, 3))] {
        let signal = |hi: &str, (from, to): (u32, u32)| {
            format!(
                "{hi}: {{type: dc_supply, hi: dut.{hi}, lo: dut.GND, events: [{{at: 0 s, \
                 voltage: 5 V, current_limit: {from} A, output: true}}, {{at: 0.2 s, \
                 current_limit: {to} A}}]}}"
            )
        };
        let signals = [signal("A", a), signal("B", b)].join(", ");
        let test =
            format!("name: T\nsteps: [{{name: Swap, duration: 0.4 s, signals: {{{signals}}}}}]\n");
        std::fs::write(&file, test).unwrap();
        lab.ok(&["test", "run", "--real", file.to_str().unwrap()]);
        assert_eq!(lab.instrument("supply.ch1").set_ampere, f64::from(a.1));
        assert!(lab.outputs_on().is_empty());
    }
}

/// @relation(INS-019, scope=function)
#[test]
fn connected_terminals_in_different_nets() {
    let lab = Lab::new(
        &OUTPUTS
            .replace(
                "    simulation:\n",
                "    simulation:\n      connected_terminals: [[ch1.-, ch2.-]]\n",
            )
            .replace(
                "  ground: [supply.ch1.-, supply.ch2.-, dut.GND]",
                "  ground: [supply.ch1.-, dut.GND]\n  other: [supply.ch2.-, dut.C]",
            ),
    );
    let warnings = lab.ok(&["status", "supply.ch2"])["warnings"].to_string();
    assert!(
        warnings.contains("ch1.- and ch2.- are connected"),
        "{warnings}"
    );
    assert!(
        warnings.contains("different nets ground and other"),
        "{warnings}"
    );
}

/// @relation(INS-021, scope=function)
#[test]
fn coupled_outputs_are_neither_set_nor_switched_on() {
    let lab = Lab::new(OUTPUTS);
    let values = ["--voltage", "5 V", "--current", "1 A"];
    for name in ["supply.ch1", "supply.ch2"] {
        lab.ok(&[&["set", name][..], &values].concat());
    }
    // Somebody couples both on the instrument itself.
    let couple = |name: &str, coupled_with: &[&str]| {
        let coupled_with = coupled_with.iter().map(|other| other.to_string()).collect();
        let instrument = mock::Output {
            coupled_with,
            ..lab.instrument(name)
        };
        lab.prepare(name, &instrument);
    };
    let warnings = |name: &str| lab.ok(&["measure", name])["warnings"].to_string();
    assert_eq!(warnings("supply.ch1"), "[]");
    // One of them is enough, and the setup need not name the other one.
    couple("supply.ch3", &["ch1"]);
    assert!(warnings("supply.ch1").contains("coupled with ch3 on the instrument. DenLab neither"));
    assert_eq!(warnings("supply.ch2"), "[]");
    let before = lab.instrument("supply.ch1");
    for arguments in [
        &["set", "supply.ch1", "--voltage", "6 V"][..],
        &["on", "supply.ch1"],
    ] {
        let error = lab.fails(5, arguments);
        assert!(error.contains("ch3 and ch1 are coupled"), "{error}");
    }
    // The thresholds have not been changed either.
    assert_eq!(lab.instrument("supply.ch1"), before);
    lab.ok(&["on", "supply.ch2"]);

    // Coupled while one of them is on.
    couple("supply.ch3", &[]);
    couple("supply.ch1", &["ch2"]);
    for (name, other) in [("supply.ch1", "ch2"), ("supply.ch2", "ch1")] {
        let expected = format!("coupled with {other} on the instrument while ch2 is on");
        assert!(warnings(name).contains(&expected), "{}", warnings(name));
    }
    lab.ok(&["off", "supply.ch2"]);
    assert!(!lab.instrument("supply.ch2").output_on);
    couple("supply.ch1", &[]);
    lab.ok(&["on", "supply.ch1"]);
    couple("supply.ch1", &["ch2"]);
    lab.ok(&["all-off"]);
    assert!(lab.outputs_on().is_empty());
}

/// @relation(SAF-017, scope=function)
#[test]
fn outputs_that_only_switch_together() {
    let setup = |outputs: &str| {
        format!(
            "instruments:
  supply:
    class: PowerSupply
    driver: simulated
    outputs:
{outputs}
    simulation:
      outputs:
        ch1: {{ratings: {{switched_with: [ch2]}}}}
        ch2: {{ratings: {{switched_with: [ch1]}}}}
        ch3: {{}}
connections:
  a: [supply.ch1.+, dut.A]
  b: [supply.ch2.+, dut.B]
  c: [supply.ch3.+, dut.C]
  ground: [supply.ch1.-, supply.ch2.-, supply.ch3.-, dut.GND]
"
        )
    };
    let lab = Lab::new(&setup(
        "      ch1: {limits: {voltage: 20 V}}
      ch2: {limits: {voltage: 5 V}}
      ch3: {limits: {voltage: 20 V}}",
    ));
    let on = |lab: &Lab| ["ch1", "ch2"].map(|ch| lab.instrument(&format!("supply.{ch}")).output_on);
    lab.ok(&["set", "supply.ch1", "--voltage", "12 V", "--current", "1 A"]);
    lab.prepare(
        "supply.ch2",
        &mock::Output {
            set_volt: 6.0,
            set_ampere: 1.0,
            ..Default::default()
        },
    );
    // Nobody has asked for this one, but it would come on too.
    let error = lab.fails(4, &["on", "supply.ch1"]);
    assert!(error.contains("supply.ch2, which switches"), "{error}");
    assert!(error.contains("6 V is above the limit of 5 V"), "{error}");
    assert_eq!(on(&lab), [false, false]);

    lab.ok(&["set", "supply.ch2", "--voltage", "5 V"]);
    // The protection of one trips at once, so the other one must not stay on.
    lab.fault("supply", "trip");
    let error = lab.fails(5, &["on", "supply.ch1"]);
    std::fs::remove_file(mock::fault(&lab.state(), "supply")).unwrap();
    assert!(error.contains("OCP has switched off supply.ch2"), "{error}");
    assert_eq!(on(&lab), [false, false]);
    lab.ok(&["record", "start"]);
    lab.ok(&["on", "supply.ch1"]);
    assert_eq!(on(&lab), [true, true]);
    // The thresholds of both are set.
    assert_eq!(lab.instrument("supply.ch2").ovp_volt, Some(5.0));
    let text = lab.run(&["status", "supply.ch1"]).stdout;
    let text = String::from_utf8(text).unwrap();
    assert!(text.contains("only together with supply.ch2"), "{text}");
    lab.ok(&["off", "supply.ch2"]);
    assert_eq!(on(&lab), [false, false]);
    lab.ok(&["record", "stop"]);

    let run = |test: &str| {
        let file = lab.directory.path().join("together.yaml");
        std::fs::write(&file, test).unwrap();
        lab.run(&["test", "run", file.to_str().unwrap()])
    };
    // A test made of the recording switches both at the same times.
    let converted = lab.run(&["test", "from-recording"]);
    assert!(converted.status.success(), "{converted:?}");
    let converted = String::from_utf8(converted.stdout).unwrap();
    assert!(converted.contains("dut.B"), "{converted}");
    let output = run(&converted);
    assert!(output.status.success(), "{converted}\n{output:?}");

    let signal = |name: &str, events: &str| {
        format!("{name}: {{type: dc_supply, hi: dut.{name}, lo: dut.GND, events: [{events}]}}")
    };
    let test = |signals: &[String]| {
        let signals = signals.join(", ");
        format!("name: a\nsteps:\n- {{name: b, duration: 600 ms, signals: {{{signals}}}}}\n")
    };
    let event = |at: &str, volt: &str, output: bool| {
        format!("{{at: {at}, voltage: {volt}, current_limit: 1 A, output: {output}}}")
    };
    let a = signal("A", &event("100 ms", "3 V", true));
    for signals in [
        vec![a.clone()],
        vec![a.clone(), signal("B", &event("200 ms", "4 V", true))],
    ] {
        let output = run(&test(&signals));
        assert_eq!(output.status.code(), Some(4), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains("only switch together"), "{error}");
        assert!(error.contains("at 0.1 s"), "{error}");
        assert_eq!(on(&lab), [false, false]);
    }
    // Both have their new values when they come on, and go off as planned.
    let events = |volt| {
        let off = "{at: 400 ms, output: false}";
        format!("{}, {off}", event("100 ms", volt, true))
    };
    let test = test(&[
        signal("A", &events("3 V")),
        signal("B", &events("4 V")),
        signal("C", &event("0 s", "2 V", true)),
    ]);
    lab.ok(&["record", "start"]);
    let output = run(&test);
    assert!(output.status.success(), "{output:?}");
    lab.ok(&["record", "stop"]);
    let export = lab.run(&["record", "export", "--format", "json"]);
    let recording: Value = serde_json::from_slice(&export.stdout).unwrap();
    let events = recording["events"].as_array().unwrap().iter();
    let events: Vec<_> = events
        .filter(|event| event["instrument"] != "supply.ch3")
        .map(|event| format!("{} {}", event["instrument"], event["action"]).replace('"', ""))
        .collect();
    let expected = ["ch1 set", "ch2 set", "ch1 on", "ch2 on"].map(|e| format!("supply.{e}"));
    assert_eq!(events[..4], expected);
    // As the test wants it, at the end of the step and at the end of the test.
    let off = ["supply.ch1 off", "supply.ch2 off"].repeat(3);
    assert_eq!(events[4..], off);
    let ch2 = lab.instrument("supply.ch2");
    assert_eq!((ch2.set_volt, ch2.output_on), (4.0, false));

    // Now nobody states a limit for the second one.
    lab.ok(&["stop"]);
    let one = setup("      ch1: {limits: {voltage: 20 V}}");
    let lab = Lab::new(one.split("connections:").next().unwrap());
    let error = lab.fails(4, &["on", "supply.ch1"]);
    assert!(
        error.contains("ch2, which the setup does not name"),
        "{error}"
    );
    assert_eq!(on(&lab), [false, false]);
}

/// The instrument has a third function, which the setup does not name.
const COMBO: &str = "instruments:
  combo:
    driver: simulated
    functions:
      scope: {class: Oscilloscope}
      supply:
        class: PowerSupply
        outputs: {ch1: {limits: {voltage: 12 V}}, ch2: {}}
    simulation:
      functions:
        scope: {class: Oscilloscope}
        supply: {class: PowerSupply, outputs: {ch1: {load: 10 Ohm}, ch2: {}}}
        aux: {class: PowerSupply}
  other: {class: PowerSupply, driver: simulated}
connections:
  vin: [combo.supply.ch1.+, combo.scope.CH1, dut.IN]
  ground: [combo.supply.ch1.-, combo.scope.GND, dut.GND]
";
const COMBO_OUTPUTS: [&str; 3] = ["combo.supply.ch1", "combo.supply.ch2", "combo.aux"];

impl Lab {
    /// Starts to wait for a trigger that never comes.
    fn capture_in_vain(&self) -> Child {
        let capture = ["capture", "combo.scope", "--channel", "1", "--time", "1 ms"];
        let trigger = ["--trigger", "3 V", "--timeout", "4 s"];
        let mut command = self.command(&[&capture[..], &trigger].concat());
        let child = command.stdout(Stdio::null()).stderr(Stdio::piped());
        let child = child.spawn().unwrap();
        // Time to reach the driver.
        std::thread::sleep(Duration::from_millis(700));
        child
    }
}

/// @relation(INS-028, MOD-015, scope=function)
#[test]
fn functions_are_operated_like_separate_instruments() {
    let lab = Lab::new(COMBO);
    let status = lab.ok(&["status"]);
    let views = status["instruments"].as_array().unwrap();
    let all = views.iter().map(|view| {
        assert_eq!(view["connection"], "connected", "{view}");
        ["name", "instrument", "function", "class"].map(|key| view[key].as_str().unwrap())
    });
    assert_eq!(
        Vec::from_iter(all),
        [
            ["combo.scope", "combo", "scope", "Oscilloscope"],
            ["combo.supply.ch1", "combo", "supply", "PowerSupply"],
            ["combo.supply.ch2", "combo", "supply", "PowerSupply"],
            ["other", "other", "", "PowerSupply"],
        ]
    );
    lab.switch_on(&["combo.supply.ch1", "combo.supply.ch2"]);
    let state = &lab.ok(&["measure", "combo.supply.ch1"])["state"];
    assert_eq!(state["volt"], 1.0, "10 Ohm with 100 mA");
    let error = lab.fails(4, &["set", "combo.supply.ch1", "--voltage", "13 V"]);
    assert!(error.contains("above the limit of 12 V"), "{error}");
    let capture = |name| ["capture", name, "--channel", "1", "--time", "1 ms"];
    // The only oscilloscope is clear without its name.
    for name in ["combo.scope", "combo"] {
        assert_eq!(lab.ok(&capture(name))["instrument"], "combo.scope");
    }
    for (code, command, reason) in [
        (4, &["on", "combo.scope"][..], "is an oscilloscope"),
        (4, &["off", "combo.scope"], "is an oscilloscope"),
        (4, &capture("combo.supply"), "not an oscilloscope"),
        (
            4,
            &["on", "combo.supply"],
            "name one of them: combo.supply.ch1",
        ),
        // Nobody operates a function that the setup does not name.
        (2, &["on", "combo.aux"], "no instrument \"combo.aux\""),
        (2, &["off", "combo.aux"], "no instrument \"combo.aux\""),
        (2, &["status", "supply"], "no instrument \"supply\""),
    ] {
        let error = lab.fails(code, command);
        assert!(error.contains(reason), "{command:?}: {error}");
    }
    let views = lab.ok(&["off", "combo.supply"]);
    assert_eq!(views.as_array().unwrap().len(), 2, "{views}");
    let on = |lab: &Lab| COMBO_OUTPUTS.map(|name| lab.instrument(name).output_on);
    assert_eq!(on(&lab), [false; 3]);
    lab.ok(&["stop"]);
}

/// @relation(INS-028, SAF-007, SAF-016, scope=function)
#[test]
fn functions_go_off_and_are_lost_together() {
    let lab = Lab::new(COMBO);
    let on = mock::Output {
        output_on: true,
        ..Default::default()
    };
    let switch_on = || {
        lab.switch_on(&["combo.supply.ch1", "combo.supply.ch2"]);
        lab.prepare("combo.aux", &on);
    };
    switch_on();
    lab.within_15_s(|| {
        let views = lab.ok(&["status", "combo"]);
        // Also at the oscilloscope, which could be all that the setup names.
        let mut views = views.as_array().unwrap().iter();
        views.all(|view| view["warnings"].to_string().contains("output aux is on"))
    });
    lab.ok(&["off", "combo"]);
    lab.time_until_off(&COMBO_OUTPUTS, Duration::from_millis(1));
    switch_on();
    let off = lab.ok(&["all-off"]);
    assert_eq!(off["outputs"][0]["name"], "combo", "{off}");
    assert_eq!(off["outputs"].as_array().unwrap().len(), 2, "{off}");
    lab.time_until_off(&COMBO_OUTPUTS, Duration::from_millis(1));

    switch_on();
    lab.switch_on(&["other"]);
    lab.fault("combo", "crash");
    lab.time_until_off(&COMBO_OUTPUTS, Duration::from_secs(5));
    lab.time_until_off(&["other"], Duration::from_secs(5));
    let views = lab.ok(&["status", "combo"]);
    for view in views.as_array().unwrap() {
        assert_ne!(view["connection"], "connected", "{view}");
        let error = view["error"].as_str().unwrap();
        assert!(!error.contains("may still be on"), "{error}");
    }
    lab.ok(&["stop"]);
}

/// @relation(INS-021, INS-028, scope=function)
#[test]
fn coupled_outputs_of_a_function_are_not_switched_on() {
    let lab = Lab::new(COMBO);
    let name = "combo.supply.ch1";
    lab.ok(&["set", name, "--voltage", "5 V", "--current", "1 A"]);
    let coupled = mock::Output {
        coupled_with: vec!["aux".into()],
        ..lab.instrument(name)
    };
    lab.prepare(name, &coupled);
    let warnings = lab.ok(&["measure", name])["warnings"].to_string();
    assert!(warnings.contains("coupled with aux"), "{warnings}");
    for arguments in [&["on", name][..], &["set", name, "--voltage", "6 V"]] {
        let error = lab.fails(5, arguments);
        assert!(error.contains("supply.ch1 and aux are coupled"), "{error}");
        assert_eq!(lab.instrument(name), coupled);
    }
}

/// @relation(INS-019, INS-028, scope=function)
#[test]
fn outputs_of_all_functions_count_for_the_power_together() {
    let connected = "connected_terminals: [[supply.ch1.-, scope.GND]]";
    let combo = COMBO.replace(
        "    simulation:\n      functions:",
        &format!("    simulation:\n      total_power: 20 W\n      {connected}\n      functions:"),
    );
    let lab = Lab::new(&combo);
    let status = lab.ok(&["status", "combo.scope"]);
    assert_eq!(status["total_watt"], Value::Null);
    assert_eq!(status["warnings"].to_string(), "[]");
    // The setup does not name this output.
    let aux = mock::Output {
        output_on: true,
        set_volt: 5.0,
        set_ampere: 3.0,
        ..Default::default()
    };
    lab.prepare("combo.aux", &aux);
    let name = "combo.supply.ch1";
    lab.ok(&["set", name, "--voltage", "5 V", "--current", "2 A"]);
    let error = lab.fails(4, &["on", name]);
    assert!(error.contains("can deliver 25 W"), "{error}");
    assert!(error.contains("combo.aux 15 W"), "{error}");
    lab.ok(&["set", name, "--current", "1 A"]);
    lab.ok(&["on", name]);
    lab.ok(&["off", "combo"]);
    lab.ok(&["stop"]);

    // The shield of the probe would connect the output with something else.
    let lab = Lab::new(&combo.replace(
        "[combo.supply.ch1.-, combo.scope.GND, dut.GND]",
        "[combo.supply.ch1.-, dut.GND]\n  other: [combo.scope.GND, dut.OUT]",
    ));
    for name in ["combo.scope", "combo.supply.ch1"] {
        let warnings = lab.ok(&["status", name])["warnings"].to_string();
        assert!(
            warnings.contains("supply.ch1.- and scope.GND are connected"),
            "{warnings}"
        );
    }
    lab.ok(&["stop"]);
}

/// @relation(INS-030, SAF-012, scope=function)
#[test]
fn other_functions_work_while_one_waits_for_a_trigger() {
    let lab = Lab::new(COMBO);
    lab.ok(&["status"]);
    let capture = lab.capture_in_vain();
    lab.switch_on(&["combo.supply.ch1"]);
    let state = &lab.ok(&["measure", "combo.supply.ch1"])["state"];
    assert_eq!(state["output_on"], true);
    let off = lab.ok(&["off", "combo.supply.ch1"]);
    assert_eq!(off["state"]["output_on"], false);
    // A second one waits until the first one is over.
    let second = ["capture", "combo.scope", "--channel", "1", "--time", "1 ms"];
    lab.ok(&second);
    let output = capture.wait_with_output().unwrap();
    let error = String::from_utf8(output.stderr).unwrap();
    assert!(error.contains("no trigger within 4 s"), "{error}");
    assert_eq!(output.status.code(), Some(5));
    assert_eq!(
        lab.ok(&["status", "combo.scope"])["connection"],
        "connected"
    );

    // Without an answer of the driver, its switch-off function does it.
    for (hanging, limit) in [(false, 200), (true, 500)] {
        let mut times = Vec::new();
        while times.len() < 3 && times.iter().all(|time| *time > limit) {
            lab.within_15_s(|| lab.ok(&["status", "combo.scope"])["connection"] == "connected");
            let mut capture = lab.capture_in_vain();
            lab.switch_on(&["combo.supply.ch1"]);
            if hanging {
                lab.fault("combo", "hang");
            }
            let time = std::thread::scope(|scope| {
                scope.spawn(|| lab.send("POST", "/api/v1/all-off", &json!({})));
                lab.time_until_off(&["combo.supply.ch1"], Duration::from_secs(5))
            });
            times.push(time.as_millis());
            if !hanging {
                assert!(capture.try_wait().unwrap().is_none(), "it still waits");
            }
            let _ = std::fs::remove_file(mock::fault(&lab.state(), "combo"));
            capture.wait().unwrap();
        }
        assert!(times.iter().any(|time| *time <= limit), "{times:?}");
    }
    lab.ok(&["stop"]);
}

/// @relation(INS-028, MOD-015, scope=function)
#[test]
fn setup_must_name_functions_that_the_instrument_has() {
    let has = "simulation: {functions: {scope: {class: Oscilloscope}, \
               supply: {class: PowerSupply, outputs: {ch1: {}, ch2: {}}}, aux: {class: PowerSupply}}}";
    for (instrument, reason) in [
        (
            format!("class: PowerSupply, {has}"),
            "The setup must name those it uses in \"functions\": aux (PowerSupply), \
             scope (Oscilloscope), supply (PowerSupply)",
        ),
        (
            format!("functions: {{awg: {{class: PowerSupply}}}}, {has}"),
            "no function \"awg\", only: aux",
        ),
        (
            format!("functions: {{scope: {{class: PowerSupply}}}}, {has}"),
            "\"scope\" has the class Oscilloscope, the setup says PowerSupply",
        ),
        (
            format!("functions: {{supply: {{class: PowerSupply}}}}, {has}"),
            "\"supply\" have names. The setup must name those it uses in \"outputs\": ch1, ch2",
        ),
        (
            format!("functions: {{supply: {{class: PowerSupply, outputs: {{ch3: {{}}}}}}}}, {has}"),
            "\"supply\" has no output \"ch3\", only: ch1, ch2",
        ),
    ] {
        let lab = Lab::new(&format!(
            "instruments:\n  x: {{driver: simulated, {instrument}}}\n"
        ));
        let view = &lab.ok(&["status"])["instruments"][0];
        assert_eq!(view["connection"], "rejected", "{view}");
        let error = view["error"].as_str().unwrap();
        assert!(error.contains(reason), "{error}");
        lab.ok(&["stop"]);
    }
}

/// Its power supply may still be on.
///
/// @relation(INS-028, SAF-016, scope=function)
#[test]
fn instrument_goes_off_although_the_setup_only_names_its_oscilloscope() {
    let on = mock::Output {
        output_on: true,
        ..Default::default()
    };
    // Without functions, the driver is rejected, but it has said what there is.
    for (named, connection) in [
        ("functions: {scope: {class: Oscilloscope}}", "connected"),
        ("class: Oscilloscope", "rejected"),
    ] {
        let lab = Lab::new(&format!(
            "instruments:\n  combo:\n    driver: simulated\n    {named}\n    \
             simulation: {{functions: {{scope: {{class: Oscilloscope}}, \
             aux: {{class: PowerSupply}}}}}}\n",
        ));
        for command in [&["off", "combo"][..], &["all-off"], &["stop"]] {
            let status = lab.ok(&["status"]);
            assert_eq!(status["instruments"][0]["connection"], connection);
            lab.prepare("combo.aux", &on);
            lab.ok(command);
            assert!(!lab.instrument("combo.aux").output_on, "{command:?}");
        }
    }
}

/// @relation(INS-028, SAF-016, scope=function)
#[test]
fn switching_off_a_function_includes_its_unnamed_outputs() {
    let lab = Lab::new(&COMBO.replace(", ch2: {}}\n", "}\n"));
    lab.switch_on(&["combo.supply.ch1"]);
    let on = mock::Output {
        output_on: true,
        ..Default::default()
    };
    lab.prepare("combo.supply.ch2", &on);
    lab.prepare("combo.aux", &on);
    lab.ok(&["off", "combo.supply"]);
    let is_on = |name| lab.instrument(name).output_on;
    assert!(!is_on("combo.supply.ch1") && !is_on("combo.supply.ch2"));
    assert!(is_on("combo.aux"), "it belongs to another function");
    lab.ok(&["stop"]);
}

/// @relation(INS-028, TST-002, scope=function)
#[test]
fn functions_of_one_instrument_are_used_by_a_test() {
    let lab = Lab::new(COMBO);
    std::fs::write(
        lab.directory.path().join("test.yaml"),
        "name: Combo\nsteps:\n- {name: On, duration: 500 ms, signals: {vin: {type: dc_supply, \
         hi: dut.IN, lo: dut.GND, events: \
         [{at: 0 s, voltage: 5 V, current_limit: 1 A, output: true}]}}}\n",
    )
    .unwrap();
    let run = lab.ok(&["test", "run", "test.yaml"]);
    assert_eq!(run["progress"], "completed", "{run}");
    assert_eq!(run["outputs_off"], true, "{run}");
    lab.ok(&["stop"]);
}

const UNITS: &str = "instruments:
  smu:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, negative_voltage: 5 V, current: 2 A, current_in: 1 A, power: 20 W, lowest_voltage: 10 V, allow: [discharge_without_own_protection]}
    simulation: {load: 1 Ohm, source: 12 V, ratings: {voltage: 20 V, negative_voltage: 20 V}}
  positive:
    class: SourceMeasureUnit
    driver: simulated
  simple:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, power: 5 W, allow: [absorb_without_lowest_voltage]}
    simulation: {load: 1 Ohm, source: 12 V, ratings: {voltage: 20 V, without_thresholds: true}}
";

/// @relation(INS-020, INS-022, SAF-025, OPS-006, scope=function)
#[test]
fn source_measure_unit_is_operated_like_a_power_supply() {
    let lab = Lab::new(UNITS);
    // The battery has 12 V, so the output absorbs 11 V * 1 A.
    lab.ok(&["set", "smu", "--voltage", "11 V", "--current", "1 A"]);
    let state = lab.ok(&["on", "smu"])["state"].take();
    assert_eq!(
        (&state["volt"], &state["ampere"]),
        (&json!(11.0), &json!(-1.0))
    );
    assert_eq!(state["watt"], -11.0);
    let own = lab.instrument("smu");
    assert_eq!(
        (own.ovp_volt, own.ovp_negative_volt),
        (Some(15.0), Some(5.0))
    );
    assert_eq!((own.ocp_ampere, own.ocp_in_ampere), (Some(2.0), Some(1.0)));
    let status = lab.run(&["status", "smu"]).stdout;
    let status = String::from_utf8(status).unwrap();
    assert!(status.contains("the output absorbs power"), "{status}");
    assert!(
        status.contains("15 V, -5 V, 2 A, 1 A into +, 20 W, at least 10 V while it absorbs power"),
        "{status}"
    );
    lab.ok(&["off", "smu"]);

    lab.ok(&["set", "smu", "--voltage", "-5 V"]);
    for (name, values, reason) in [
        ("smu", ["--voltage", "-5.1 V"], "below the limit of -5 V"),
        (
            "smu",
            ["--current", "1.5 A"],
            "above the limit of 1 A into +",
        ),
        ("positive", ["--voltage", "-1 V"], "states no limit"),
    ] {
        let error = lab.fails(4, &["set", name, values[0], values[1]]);
        assert!(error.contains(reason), "{error}");
    }
    // Without OPP, the source could bring the output up to the voltage limit.
    lab.ok(&["set", "simple", "--voltage", "1 V", "--current", "300 mA"]);
    // Also if the power that the set values allow becomes lower.
    for set in [
        &["set", "simple", "--current", "0.4 A"][..],
        &["set", "simple", "--voltage", "0.5 V", "--current", "0.4 A"],
    ] {
        let error = lab.fails(4, set);
        assert!(error.contains("can absorb 6 W with 0.4 A"), "{error}");
    }
    lab.ok(&["on", "simple"]);
    lab.ok(&["off", "simple"]);
    // Nothing negative may appear without a limit for it.
    lab.ok(&["set", "positive", "--voltage", "1 V", "--current", "1 A"]);
    lab.ok(&["on", "positive"]);
    assert_eq!(lab.instrument("positive").ovp_negative_volt, Some(0.0));
}

/// The outputs are read ten times a second.
#[track_caller]
fn wait_until(mut is_true: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !is_true() {
        assert!(Instant::now() < deadline, "nothing has happened");
        std::thread::sleep(Duration::from_millis(20));
    }
}

const HOLDERS: &str = "instruments:
  smu:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, negative_voltage: 5 V, current: 2 A, current_in: 1 A, power: 15 W,
             allow: [absorb_without_lowest_voltage]}
    simulation: {load: 10 Ohm}
  open:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V}
  battery:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, lowest_voltage: 11 V}
    simulation: {load: 1 Ohm, source: 12 V, ratings: {undervoltage_protection: true}}
  unknown:
    class: SourceMeasureUnit
    driver: simulated
    simulation: {load: 1 Ohm, source: 12 V}
  risky:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, lowest_voltage: 11 V}
    simulation: {load: 1 Ohm, source: 12 V}
  watched:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, lowest_voltage: 11 V, allow: [discharge_without_own_protection]}
    simulation: {load: 1 Ohm, source: 12 V}
  without:
    class: SourceMeasureUnit
    driver: simulated
    simulation: {ratings: {without_set_current: true}}
  supply: {class: PowerSupply, driver: simulated}
";

/// @relation(INS-023, SAF-027, scope=function)
#[test]
fn source_measure_unit_holds_a_current() {
    let lab = Lab::new(HOLDERS);
    let hold = |name, current, highest, lowest| {
        let mut arguments = vec!["hold", name, "--current", current];
        arguments.extend(["--highest-voltage", highest]);
        arguments.extend(["--lowest-voltage", lowest]);
        lab.ok(&arguments)["state"].take()
    };
    let state = hold("smu", "500 mA", "8 V", "0 V");
    assert_eq!(
        (&state["set_volt"], &state["set_ampere"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(state["at_limit"], Value::Null);
    let state = lab.ok(&["on", "smu"])["state"].take();
    assert_eq!(
        (&state["volt"], &state["ampere"]),
        (&json!(5.0), &json!(0.5))
    );
    assert_eq!(
        (&state["regulation"], &state["at_limit"]),
        (&json!("CC"), &json!(false))
    );
    // The voltages stay as they are, and it does not reach 1 A within them.
    let view = lab.ok(&["hold", "smu", "--current", "1 A"]);
    let state = &view["state"];
    assert_eq!(
        (&state["volt"], &state["ampere"]),
        (&json!(8.0), &json!(0.8))
    );
    assert_eq!(
        (&state["regulation"], &state["at_limit"]),
        (&json!("CV"), &json!(true))
    );
    assert_eq!(
        state["held"],
        json!({"ampere": 1.0, "highest_volt": 8.0, "lowest_volt": 0.0})
    );
    assert_eq!(view["warnings"], json!([]));
    let text = String::from_utf8(lab.run(&["status", "smu"]).stdout).unwrap();
    for part in [
        "holds 1 A between 0 V and 8 V",
        "the voltage has reached its limit",
        "reaches 8 V if nothing is connected",
    ] {
        assert!(text.contains(part), "{text}");
    }
    let state = hold("smu", "-200 mA", "8 V", "-5 V");
    assert_eq!(
        (&state["volt"], &state["ampere"]),
        (&json!(-2.0), &json!(-0.2))
    );

    // The mode only changes while the output is off.
    let voltage = ["set", "smu", "--voltage", "1 V", "--current", "1 A"];
    let error = lab.fails(4, &voltage);
    assert!(error.contains("must be off to change"), "{error}");
    lab.ok(&["off", "smu"]);
    let error = lab.fails(4, &["set", "smu", "--voltage", "1 V"]);
    assert!(error.contains("State voltage and current"), "{error}");
    assert_eq!(lab.ok(&voltage)["state"]["held"], Value::Null);
    lab.ok(&["on", "smu"]);
    let error = lab.fails(4, &["hold", "smu", "--current", "1 A"]);
    assert!(error.contains("must be off to change"), "{error}");

    // If nothing is connected, only the limits hold the voltage.
    hold("open", "1 mA", "10 V", "0 V");
    let state = lab.ok(&["on", "open"])["state"].take();
    assert_eq!(
        (&state["volt"], &state["at_limit"]),
        (&json!(10.0), &json!(true))
    );
}

/// @relation(INS-023, SAF-001, SAF-027, SAF-028, scope=function)
#[test]
fn set_current_outside_the_limits_is_rejected() {
    let lab = Lab::new(HOLDERS);
    for (name, current, highest, lowest, reason) in [
        ("smu", "1 A", None, "0 V", "needs a highest voltage"),
        ("smu", "2.1 A", Some("1 V"), "0 V", "above the limit of 2 A"),
        (
            "smu",
            "-1.1 A",
            Some("1 V"),
            "0 V",
            "above the limit of 1 A into +",
        ),
        (
            "smu",
            "1 A",
            Some("15.1 V"),
            "0 V",
            "above the limit of 15 V",
        ),
        (
            "smu",
            "1 A",
            Some("1 V"),
            "-5.1 V",
            "below the limit of -5 V",
        ),
        ("smu", "2 A", Some("8 V"), "0 V", "above the limit of 15 W"),
        ("open", "1 A", Some("1 V"), "-0.01 V", "states no limit"),
        ("without", "1 A", Some("1 V"), "0 V", "separate limits"),
        (
            "supply",
            "1 A",
            Some("1 V"),
            "0 V",
            "is not a SourceMeasureUnit",
        ),
    ] {
        let mut arguments = vec![
            "hold",
            name,
            "--current",
            current,
            "--lowest-voltage",
            lowest,
        ];
        arguments.extend(
            highest
                .into_iter()
                .flat_map(|volt| ["--highest-voltage", volt]),
        );
        let error = lab.fails(4, &arguments);
        assert!(error.contains(reason), "{arguments:?}: {error}");
    }

    // Somebody has set it on the instrument, whose limit for negative voltages is the same.
    let held = denlab_core::held::Held {
        ampere: 1.0,
        highest_volt: 10.0,
        lowest_volt: -10.0,
    };
    let output = mock::Output {
        held: Some(held),
        ..Default::default()
    };
    lab.prepare("open", &output);
    let error = lab.fails(4, &["on", "open"]);
    assert!(error.contains("states no limit"), "{error}");
    lab.prepare(
        "open",
        &mock::Output {
            output_on: true,
            ..output
        },
    );
    wait_until(|| {
        let warnings = lab.ok(&["status", "open"])["warnings"].to_string();
        warnings.contains("The output is on, but -10 V")
    });

    // It would discharge the battery.
    for (name, reason) in [
        ("unknown", Some("states no \"lowest_voltage")),
        ("risky", Some("could discharge a source down to 0 V")),
        ("battery", None),
        ("watched", None),
    ] {
        lab.ok(&[
            "hold",
            name,
            "--current",
            "-500 mA",
            "--highest-voltage",
            "15 V",
        ]);
        match reason {
            Some(reason) => {
                let error = lab.fails(4, &["on", name]);
                assert!(error.contains(reason), "{error}");
                assert!(!lab.instrument(name).output_on);
                // Charging is possible.
                let charge = ["hold", name, "--current", "500 mA", "--highest-voltage"];
                lab.ok(&[&charge[..], &["15 V"]].concat());
                let state = lab.ok(&["on", name])["state"].take();
                assert_eq!(
                    (&state["volt"], &state["ampere"]),
                    (&json!(12.5), &json!(0.5))
                );
                let error = lab.fails(4, &["hold", name, "--current", "-500 mA"]);
                assert!(error.contains(reason), "{error}");
            }
            None => {
                let state = lab.ok(&["on", name])["state"].take();
                assert_eq!(
                    (&state["volt"], &state["ampere"]),
                    (&json!(11.5), &json!(-0.5))
                );
                // With more current, the voltage falls below the lowest one.
                lab.run(&["hold", name, "--current", "-1.5 A"]);
                wait_until(|| !lab.instrument(name).output_on);
                let is_uvp = lab.instrument(name).tripped == Some(mock::Trip::Uvp);
                assert_eq!(is_uvp, name == "battery");
            }
        }
    }
    let warnings = lab.ok(&["status", "watched"])["warnings"].to_string();
    assert!(
        warnings.contains("DenLab has switched off watched"),
        "{warnings}"
    );
    // The battery would drive a current back until it only has 5 V.
    let low = [
        "hold",
        "risky",
        "--current",
        "500 mA",
        "--highest-voltage",
        "5 V",
    ];
    let error = lab.fails(4, &low);
    assert!(error.contains("down to 5 V"), "{error}");
    lab.ok(&["off", "risky"]);
    lab.ok(&low);
    let error = lab.fails(4, &["on", "risky"]);
    assert!(error.contains("down to 5 V"), "{error}");
}

/// @relation(INS-016, INS-023, scope=function)
#[test]
fn set_current_is_read_back() {
    let lab = Lab::new(HOLDERS);
    lab.prepare("smu", &mock::Output::default());
    lab.fault("smu", "ignore-set");
    let hold = [
        "hold",
        "smu",
        "--current",
        "1 A",
        "--highest-voltage",
        "5 V",
    ];
    let error = lab.fails(5, &hold);
    assert!(error.contains("not set to hold a current"), "{error}");
    std::fs::remove_file(mock::fault(&lab.state(), "smu")).unwrap();

    lab.ok(&["record", "start"]);
    lab.ok(&hold);
    lab.fault("smu", "ignore-set");
    let error = lab.fails(
        5,
        &[
            "hold",
            "smu",
            "--current",
            "0.5 A",
            "--highest-voltage",
            "5 V",
        ],
    );
    assert!(error.contains("1 A instead of 0.5 A"), "{error}");
    std::fs::remove_file(mock::fault(&lab.state(), "smu")).unwrap();
    lab.ok(&["record", "stop"]);
    let output = lab.run(&["record", "export", "--format", "json"]);
    let json: Value = serde_json::from_slice(&output.stdout).unwrap();
    let events = json["events"].as_array().unwrap();
    let held: Vec<_> = events
        .iter()
        .filter(|event| event["action"] == "hold")
        .collect();
    assert_eq!(held.len(), 2, "{events:?}");
    assert_eq!(
        held[0]["held"],
        json!({"ampere": 1.0, "highest_volt": 5.0, "lowest_volt": 0.0})
    );
    assert_eq!(
        (&held[0]["result"], &held[1]["result"]),
        (&json!("ok"), &json!("failed"))
    );
}

const BATTERIES: &str = "instruments:
  unknown:
    class: SourceMeasureUnit
    driver: simulated
    simulation: {load: 1 Ohm, source: 12 V}
  battery:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, lowest_voltage: 11 V}
    simulation: {load: 1 Ohm, source: 12 V}
  risky:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, lowest_voltage: 11 V, allow: [discharge_without_own_protection]}
    simulation: {load: 1 Ohm, source: 12 V}
  protected:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, lowest_voltage: 11 V}
    simulation: {load: 1 Ohm, source: 12 V, ratings: {undervoltage_protection: true}}
  short:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, lowest_voltage: 11 V}
    simulation: {load: 1 Ohm, source: 12 V, ratings: {when_off: zero_volt}}
  resistor:
    class: SourceMeasureUnit
    driver: simulated
    simulation: {load: 10 Ohm}
";

/// @relation(SAF-028, scope=function)
#[test]
fn battery_is_not_discharged_too_far() {
    let lab = Lab::new(BATTERIES);
    let set = |name: &str, volt: &str| lab.ok(&["set", name, "--voltage", volt]);
    let on = |name: &str, volt: &str| {
        lab.ok(&["set", name, "--voltage", volt, "--current", "2 A"]);
        lab.ok(&["on", name]);
    };
    let warnings = |name: &str| lab.ok(&["status", name])["warnings"].to_string();
    let is_off = |name: &str| {
        wait_until(|| lab.ok(&["status", name])["state"]["output_on"] == false);
        warnings(name)
    };

    // Charging needs no lowest voltage, discharging does.
    on("unknown", "13 V");
    std::thread::sleep(Duration::from_millis(500));
    assert!(lab.instrument("unknown").output_on);
    set("unknown", "11.5 V");
    let warning = is_off("unknown");
    assert!(warning.contains("states no"), "{warning}");
    on("unknown", "13 V");
    let warning = warnings("unknown");
    assert!(!warning.contains("switched off"), "{warning}");

    // The set voltage protects the battery, also without a connection.
    on("battery", "11 V");
    let error = lab.fails(4, &["set", "battery", "--voltage", "10.9 V"]);
    assert!(error.contains("at least the lowest voltage"), "{error}");
    std::thread::sleep(Duration::from_millis(500));
    assert!(lab.instrument("battery").output_on);
    lab.ok(&["off", "battery"]);
    set("battery", "5 V");
    let error = lab.fails(4, &["on", "battery"]);
    assert!(error.contains("stays on if the connection"), "{error}");

    on("risky", "10.5 V");
    let warning = is_off("risky");
    assert!(warning.contains("below the lowest voltage"), "{warning}");

    set("protected", "10.5 V");
    lab.ok(&["set", "protected", "--current", "0.5 A"]);
    lab.ok(&["on", "protected"]);
    assert_eq!(lab.instrument("protected").uvp_volt, Some(11.0));
    // More current brings the battery below the lowest voltage.
    lab.ok(&["set", "protected", "--current", "2 A"]);
    is_off("protected");
    assert_eq!(lab.ok(&["status", "protected"])["state"]["tripped"], "UVP");

    set("short", "12 V");
    let error = lab.fails(4, &["on", "short"]);
    assert!(error.contains("holds 0 V while it is off"), "{error}");

    on("resistor", "5 V");
    std::thread::sleep(Duration::from_millis(500));
    assert!(lab.instrument("resistor").output_on);
    lab.ok(&["stop"]);
}

/// @relation(SAF-028, scope=function)
#[test]
fn output_that_was_on_before_does_not_discharge_a_battery() {
    let lab = Lab::new(BATTERIES);
    let on = mock::Output {
        output_on: true,
        set_volt: 5.0,
        set_ampere: 1.0,
        ..Default::default()
    };
    lab.prepare("unknown", &on);
    lab.ok(&["status"]);
    wait_until(|| !lab.instrument("unknown").output_on);
    let status = |name: &str| lab.ok(&["status", name]);
    wait_until(|| status("unknown")["warnings"][0] != Value::Null);
    // Somebody switches it on and off at the instrument.
    for output_on in [true, false] {
        let charging = mock::Output {
            output_on,
            set_volt: 13.0,
            ..on.clone()
        };
        lab.prepare("unknown", &charging);
        wait_until(|| status("unknown")["state"]["output_on"] == output_on);
    }
    assert_eq!(status("unknown")["warnings"], json!([]));
    lab.ok(&["stop"]);

    // Nothing would end the discharge without a connection.
    lab.prepare("battery", &on);
    wait_until(|| {
        let warnings = lab.ok(&["status", "battery"])["warnings"].to_string();
        warnings.contains("at least the lowest voltage")
    });
    let error = lab.fails(4, &["set", "battery", "--voltage", "4 V"]);
    assert!(error.contains("at least the lowest voltage"), "{error}");
    lab.ok(&["set", "battery", "--voltage", "6 V"]);
    lab.ok(&["set", "battery", "--voltage", "11 V"]);
    let status = lab.ok(&["status", "battery"]);
    assert_eq!(status["warnings"], json!([]));
    assert_eq!(status["state"]["output_on"], true);

    // DenLab no longer sees what the output does.
    std::fs::write(mock::fault(&lab.state(), "battery"), "refuse-read").unwrap();
    wait_until(|| !lab.instrument("battery").output_on);
    lab.run(&["stop"]);

    // It was never read.
    lab.prepare("battery", &on);
    lab.ok(&["status"]);
    wait_until(|| !lab.instrument("battery").output_on);

    // Neither was it after the connection was lost, but it had been seen to be off.
    let fault = mock::fault(&lab.state(), "battery");
    std::fs::remove_file(&fault).unwrap();
    let status = || lab.ok(&["status", "battery"]);
    wait_until(|| status()["state"]["output_on"] == false);
    assert_ne!(status()["warnings"], json!([]));
    std::fs::write(&fault, "lost").unwrap();
    // Its switch-off function comes first.
    wait_until(|| {
        let error = status()["error"].to_string();
        error.contains("the switch-off function has failed")
    });
    lab.prepare("battery", &on);
    std::fs::write(&fault, "refuse-read").unwrap();
    lab.within_15_s(|| !lab.instrument("battery").output_on);
    std::fs::remove_file(&fault).unwrap();
    lab.ok(&["stop"]);
}

/// @relation(SAF-028, TST-008, scope=function)
#[test]
fn test_is_aborted_before_a_battery_is_empty() {
    let lab = Lab::new(
        "instruments:
  smu:
    class: SourceMeasureUnit
    driver: simulated
    limits: {voltage: 15 V, lowest_voltage: 11 V, allow: [discharge_without_own_protection]}
    simulation: {load: 1 Ohm, source: 12 V}
connections: {plus: [smu.+, dut.A], minus: [smu.-, dut.GND]}
",
    );
    let event =
        |at, volt| format!("{{at: {at} s, voltage: {volt} V, current_limit: 3 A, output: true}}");
    let test = format!(
        "name: Battery\nsteps:\n- name: Discharge\n  duration: 5 s\n  \
         model: {{cell: {{type: load, hi: dut.A, lo: dut.GND, resistance: 1 Ohm}}}}\n  \
         signals:\n    a: {{type: dc_supply, hi: dut.A, lo: dut.GND, events: [{}, {}]}}\n",
        event(0, 13),
        event(1, 10)
    );
    let file = lab.directory.path().join("test.yaml");
    std::fs::write(&file, test).unwrap();
    let output = lab.run(&["--json", "test", "run", file.to_str().unwrap()]);
    assert!(!output.status.success(), "{output:?}");
    let run: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(run["progress"], "aborted", "{run}");
    let run = run.to_string();
    assert!(run.contains("below the lowest voltage"), "{run}");
    assert!(!lab.instrument("smu").output_on);
    lab.ok(&["stop"]);
}

/// @relation(SAF-026, scope=function)
#[test]
fn what_an_output_does_while_it_is_off_is_shown() {
    let lab = Lab::new(
        "instruments:
  battery:
    class: SourceMeasureUnit
    driver: simulated
    simulation: {load: 2 Ohm, source: 12 V, ratings: {no_external_voltage: true}}
  short:
    class: SourceMeasureUnit
    driver: simulated
    simulation: {load: 2 Ohm, source: 12 V, ratings: {when_off: zero_volt, no_external_voltage: true}}
  free:
    class: PowerSupply
    driver: simulated
    simulation: {ratings: {no_external_voltage: true, when_off: unknown}}
  blind:
    class: SourceMeasureUnit
    driver: simulated
    limits: {allow: [absorb_without_lowest_voltage]}
    simulation: {load: 2 Ohm, source: 12 V, ratings: {no_external_voltage: true, not_measured: true}}
  pair:
    class: SourceMeasureUnit
    driver: simulated
    outputs: {a: {}, b: {}}
    simulation:
      outputs:
        a: {ratings: {switched_with: [b]}}
        b: {load: 2 Ohm, source: 12 V, ratings: {switched_with: [a], no_external_voltage: true}}
  unnamed:
    class: PowerSupply
    driver: simulated
    outputs: {a: {}}
    simulation:
      outputs: {a: {}, b: {ratings: {when_off: zero_volt, no_external_voltage: true}}}
",
    );
    let status = |name: &str| String::from_utf8(lab.run(&["status", name]).stdout).unwrap();
    // Without a voltage from outside, or if nobody can know it.
    for name in ["free", "blind"] {
        lab.ok(&["on", name]);
        lab.ok(&["off", name]);
    }
    assert!(status("free").contains("may not be disconnected"));
    assert!(status("blind").contains("may not notice it, so check this yourself"));
    // Only the other output that switches together sees one.
    let error = lab.fails(4, &["on", "pair.a"]);
    assert!(error.contains("from outside"), "{error}");
    // The voltage of the battery stays at the terminals.
    let state = lab.ok(&["measure", "battery"])["state"].take();
    assert_eq!(
        (&state["volt"], &state["ampere"]),
        (&json!(12.0), &json!(0.0))
    );
    lab.ok(&["set", "battery", "--voltage", "12 V", "--current", "1 A"]);
    let error = lab.fails(4, &["on", "battery"]);
    assert!(error.contains("from outside"), "{error}");
    let shown = status("battery");
    assert!(!shown.contains("while it is off"), "{shown}");
    assert!(shown.contains("The output stays on if the connection is lost."));
    assert!(shown.contains("from outside is applied to the output.\n"));

    // It short-circuits the battery.
    let state = lab.ok(&["measure", "short"])["state"].take();
    assert_eq!(state["ampere"], -6.0);
    assert!(status("short").contains("holds 0 V while it is off"));
    // It cannot see the battery then.
    assert!(status("short").contains("check this yourself"));
    let results = lab.ok(&["all-off"]);
    let named = &results["not_disconnected"];
    let names: Vec<_> = named
        .as_array()
        .unwrap()
        .iter()
        .map(|n| &n["name"])
        .collect();
    assert_eq!(names, ["free", "short", "unnamed.b"], "{results}");
}

const GENERATORS: &str = "instruments:
  gen:
    class: FunctionGenerator
    driver: simulated
    limits: {voltage: 10 V}
    load: 50 Ohm
    simulation: {ratings: {voltage: 30 V, frequency: 25 MHz}}
  free: {class: FunctionGenerator, driver: simulated}
";

impl Lab {
    fn generate(&self, name: &str, volts: [&str; 2], others: &[&str]) -> Output {
        let [amplitude, offset] = volts;
        let volts = ["--amplitude", amplitude, "--offset", offset];
        let mut arguments = vec!["--json", "generate", name, "--frequency", "1 kHz"];
        arguments.extend(volts.iter().chain(others));
        self.run(&arguments)
    }

    /// Why a signal is rejected.
    #[track_caller]
    fn no_signal(&self, name: &str, volts: [&str; 2], others: &[&str]) -> String {
        let output = self.generate(name, volts, others);
        assert_eq!(output.status.code(), Some(4), "{output:?}");
        let error: Value = serde_json::from_slice(&output.stdout).unwrap();
        error["error"]["message"].as_str().unwrap().to_string()
    }

    #[track_caller]
    fn signal(&self, name: &str, volts: [&str; 2], others: &[&str]) -> Value {
        let output = self.generate(name, volts, others);
        assert!(output.status.success(), "{output:?}");
        let mut view: Value = serde_json::from_slice(&output.stdout).unwrap();
        view["state"].take()
    }
}

/// @relation(INS-016, INS-031, OPS-006, scope=function)
#[test]
fn function_generator_is_operated_with_single_commands() {
    let lab = Lab::new(GENERATORS);
    lab.ok(&["record", "start"]);
    let state = lab.signal("free", ["2 V", "-500 mV"], &["--shape", "square"]);
    let set = json!({"shape": "square", "hertz": 1000.0, "peak_volt": 2.0,
        "offset_volt": -0.5, "periods": null, "sample_count": 0});
    assert_eq!(state["signal"], set);
    assert_eq!(state["output_on"], false);
    assert_eq!(state["volt"], Value::Null, "it does not measure");
    assert_eq!(lab.ok(&["on", "free"])["state"]["output_on"], true);
    assert_eq!(lab.instrument("free").ovp_volt, Some(42.0));

    let file = lab.directory.path().join("own.csv");
    std::fs::write(&file, "0\n1\n-0.5\n").unwrap();
    let own = ["--samples", file.to_str().unwrap(), "--periods", "3"];
    let state = lab.signal("free", ["2 V", "0 V"], &own);
    assert_eq!(state["output_on"], true);
    assert_eq!(state["signal"]["shape"], "samples");
    assert_eq!(state["signal"]["periods"], 3);
    assert_eq!(lab.instrument("free").samples, [0.0, 1.0, -0.5]);

    // Somebody who has seen another signal must not set parts of it again.
    let mut change = json!({"shape": "sine", "hertz": 50, "peak_volt": 2, "based_on": set});
    let address = "/api/v1/instruments/free/generate";
    let answer = lab.send("POST", address, &change);
    assert!(answer.contains("has changed in the meantime"), "{answer}");
    assert_eq!(lab.instrument("free").samples, [0.0, 1.0, -0.5]);
    change["based_on"] = state["signal"].clone();
    let answer = lab.send("POST", address, &change);
    assert!(answer.contains("200 OK"), "{answer}");

    // As many samples as possible, with as many digits as a browser sends.
    let samples = vec![-0.012345678901234567; 100_000];
    let long = json!({"shape": "samples", "hertz": 1, "peak_volt": 1, "samples": samples});
    let answer = lab.send("POST", address, &long);
    assert!(answer.contains("200 OK"), "{answer}");
    lab.signal("free", ["2 V", "0 V"], &[]);

    // Only its own command fits to it.
    let error = lab.fails(4, &["set", "free", "--voltage", "1 V"]);
    assert!(error.contains("denlab generate free"), "{error}");
    assert_eq!(lab.ok(&["off", "free"])["state"]["output_on"], false);
    assert!(!lab.instrument("free").output_on);

    lab.within_15_s(|| {
        let csv = lab.run(&["record", "export"]).stdout;
        let csv = String::from_utf8(csv).unwrap();
        csv.contains(",square,1000.0,2.0,-0.5,,") && csv.contains(",samples,1000.0,2.0,0.0,3,")
    });
    lab.ok(&["record", "stop"]);
    let export = lab.run(&["record", "export", "--format", "json"]).stdout;
    let recording: Value = serde_json::from_slice(&export).unwrap();
    let events = recording["events"].as_array().unwrap();
    assert_eq!(events.last().unwrap()["signal"]["samples"], Value::Null);
    let own = |event: &&Value| event["signal"]["samples"] == json!([0.0, 1.0, -0.5]);
    let own = events.iter().find(own).unwrap();
    assert_eq!(
        (&own["action"], &own["result"]),
        (&json!("generate"), &json!("ok"))
    );
    let error = lab.fails(1, &["test", "from-recording"]);
    assert!(error.contains("no output was on"), "{error}");
}

/// @relation(SAF-001, INS-019, INS-029, INS-031, scope=function)
#[test]
fn limits_of_a_signal_apply_to_its_highest_and_lowest_value() {
    let lab = Lab::new(GENERATORS);
    // With the load, the instrument has to generate twice as much.
    let state = lab.signal("gen", ["4 V", "-6 V"], &[]);
    assert_eq!(state["signal"]["offset_volt"], -6.0);
    let actual = lab.instrument("gen").signal.unwrap();
    assert_eq!((actual.peak_volt, actual.offset_volt), (8.0, -12.0));
    let on = lab.ok(&["on", "gen"]);
    assert_eq!(on["limits"]["load_ohm"], 50.0);
    assert_eq!(on["state"]["signal"], state["signal"]);
    assert_eq!(on["warnings"], json!([]));
    assert_eq!(lab.instrument("gen").ovp_volt, Some(20.0));
    for (volts, others, reason) in [
        (["4 V", "-6.1 V"], &[][..], "reaches -10.1 V"),
        (["10.1 V", "0 V"], &[], "reaches 10.1 V"),
        (["1 V", "0 V"], &["--frequency", "26 MHz"], "25 MHz"),
    ] {
        let mut arguments = vec!["--json", "generate", "gen", "--amplitude", volts[0]];
        arguments.extend(["--offset", volts[1]]);
        arguments.extend(match others.is_empty() {
            true => &["--frequency", "1 kHz"],
            false => others,
        });
        let output = lab.run(&arguments);
        assert_eq!(output.status.code(), Some(4), "{output:?}");
        let error = String::from_utf8(output.stdout).unwrap();
        assert!(error.contains(reason), "{error}");
    }
    assert_eq!(
        lab.instrument("gen").signal,
        Some(actual),
        "nothing has changed"
    );

    // 42 V instead of 60 V without a limit in the setup.
    let error = lab.no_signal("free", ["40 V", "3 V"], &[]);
    assert!(error.contains("above the limit of 42 V"), "{error}");
    lab.signal("free", ["40 V", "2 V"], &[]);
    // As inexact as a sum such as 0.1 V + 0.2 V: OVP must not trip.
    lab.signal("free", ["42.00001 V", "0 V"], &[]);
    lab.ok(&["on", "free"]);
    assert_eq!(lab.ok(&["measure", "free"])["state"]["output_on"], true);
}

/// Somebody has changed the signal on the instrument.
///
/// @relation(SAF-001, SAF-014, INS-016, INS-029, scope=function)
#[test]
fn signal_above_the_limit_is_neither_switched_on_nor_hidden() {
    let lab = Lab::new(GENERATORS);
    lab.signal("free", ["2 V", "0 V"], &[]);
    let mut changed = lab.instrument("free");
    let signal = changed.signal.as_mut().unwrap();
    signal.offset_volt = -41.0;
    lab.prepare("free", &changed);
    let error = lab.fails(4, &["on", "free"]);
    assert!(error.contains("reaches -43 V"), "{error}");
    assert!(!lab.instrument("free").output_on);
    changed.output_on = true;
    lab.prepare("free", &changed);
    let view = lab.ok(&["measure", "free"]);
    let warning = view["warnings"][0].as_str().unwrap();
    assert!(
        warning.contains("is on, but the signal reaches -43 V"),
        "{warning}"
    );
    // Going back to a permitted one is possible while it is on.
    lab.signal("free", ["2 V", "0 V"], &[]);
    assert_eq!(lab.ok(&["measure", "free"])["warnings"], json!([]));

    // Nobody knows what the instrument generates.
    changed.output_on = false;
    changed.signal.as_mut().unwrap().shape = denlab_core::signal::Shape::Other;
    lab.prepare("free", &changed);
    let error = lab.fails(4, &["on", "free"]);
    assert!(error.contains("the signal is unknown"), "{error}");

    lab.fault("free", "ignore-set");
    let output = lab.generate("free", ["1 V", "0 V"], &[]);
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let error = String::from_utf8(output.stdout).unwrap();
    assert!(error.contains("set to another signal"), "{error}");
}

const GENERATOR_IN_COMBO: &str = "instruments:
  combo:
    driver: simulated
    functions:
      gen: {class: FunctionGenerator}
      supply: {class: PowerSupply}
      scope: {class: Oscilloscope}
    simulation: {total_power: 1 W}
connections:
  signal: [combo.gen.OUT, combo.scope.CH1, dut.IN]
  ground: [combo.gen.GND, combo.supply.-, combo.scope.GND, dut.GND]
  vin: [combo.supply.+, dut.VIN]
";

/// @relation(INS-019, INS-028, INS-031, scope=function)
#[test]
fn function_generator_is_one_of_several_functions() {
    let lab = Lab::new(GENERATOR_IN_COMBO);
    // 5 V and 0.1 A allow 0.5 W.
    lab.switch_on(&["combo.supply"]);
    // 10 V without a load are at most 5 V at 50 Ohm, which are 0.5 W.
    lab.signal("combo.gen", ["10 V", "0 V"], &[]);
    lab.ok(&["on", "combo.gen"]);
    let error = lab.no_signal("combo.gen", ["10.1 V", "0 V"], &[]);
    assert!(error.contains("more than the 1 W"), "{error}");
    // Lowering it is always possible.
    lab.signal("combo.gen", ["9 V", "0 V"], &[]);
    lab.ok(&["off", "combo"]);
    assert!(!lab.instrument("combo.gen").output_on);
    assert!(!lab.instrument("combo.supply").output_on);
}

/// @relation(INS-031, scope=function)
#[test]
fn load_in_the_setup_needs_the_impedance_of_the_output() {
    use denlab_core::{driver, protocol as pb};
    if std::env::var_os(driver::CONFIG).is_some() {
        rejected_after(pb::Hello {
            protocol_version: pb::VERSION,
            instrument_class: "FunctionGenerator".into(),
            ..Default::default()
        });
        return;
    }
    let program = std::env::current_exe().unwrap();
    let name = "load_in_the_setup_needs_the_impedance_of_the_output";
    let command = serde_json::to_string(&[program.to_str().unwrap(), "--exact", name]).unwrap();
    let lab = Lab::new(&format!(
        "instruments:\n  gen: {{class: FunctionGenerator, load: 50 Ohm, driver: {command}}}\n"
    ));
    let view = lab.ok(&["status", "gen"]);
    assert_eq!(view["connection"], "rejected");
    let error = view["error"].as_str().unwrap();
    assert!(error.contains("does not state the impedance"), "{error}");
}

/// @relation(TST-001, TST-011, TST-013, TST-014, TST-041, INS-030, scope=function)
#[test]
fn test_captures_what_an_amplifier_does_with_a_signal() {
    // Generator and oscilloscope once as own instruments, once in one case.
    let own = "instruments:\n  gen: {class: FunctionGenerator, driver: simulated, limits: {voltage: 5 V}}\n  \
        scope: {class: Oscilloscope, driver: simulated}\n\
        connections:\n  in: [gen.OUT, scope.CH2, dut.IN]\n  out: [scope.CH1, dut.OUT]\n  \
        ground: [gen.GND, scope.GND, dut.GND]\n";
    let combined = "instruments:\n  combo:\n    driver: simulated\n    \
        functions:\n      gen: {class: FunctionGenerator, limits: {voltage: 5 V}}\n      \
        scope: {class: Oscilloscope}\n\
        connections:\n  in: [combo.gen.OUT, combo.scope.CH2, dut.IN]\n  \
        out: [combo.scope.CH1, dut.OUT]\n  \
        ground: [combo.gen.GND, combo.scope.GND, dut.GND]\n";
    for (setup, scope) in [(own, "scope"), (combined, "combo.scope")] {
        let lab = Lab::new(setup);
        let file = lab.directory.path().join("test.yaml");
        let file = file.to_str().unwrap();
        let model = |gain: &str| {
            format!(
                "{{amp: {{type: amplifier, signal: in, hi: dut.OUT, lo: dut.GND, gain: {gain}}}}}"
            )
        };
        let write = |scale: &str, level: &str, more: &str| {
            let text = format!(
                "name: Amplifier\nsteps:\n- name: Gain\n  duration: 1 s\n  signals:\n    \
                 in: {{type: waveform, hi: dut.IN, lo: dut.GND, events: [\
                 {{at: 0 s, shape: sine, frequency: 2 kHz, amplitude: 1 V, offset: -500 mV, \
                 output: true}}, {{at: 500 ms, offset: 0 V}}]}}\n  \
                 captures:\n    shape:\n      at: 100 ms\n      time_per_div: 200 us\n      \
                 trigger: {{channel: in, level: {level}, edge: falling, timeout: 300 ms}}\n      \
                 channels:\n        \
                 in: {{hi: dut.IN, lo: dut.GND, volt_per_div: 500 mV, \
                 expected: {{minimum: {{min: -1.51 V, max: -1.49 V}}}}}}\n        \
                 out: {{hi: dut.OUT, lo: dut.GND, volt_per_div: {scale}, \
                 expected: {{maximum: {{min: 2.9 V, max: 3.1 V}}, mean: {{min: 900 mV, max: 1.1 V}}, \
                 frequency: {{min: 1.9 kHz, max: 2.1 kHz}}}}}}\n  {more}\n"
            );
            std::fs::write(file, text).unwrap();
        };
        let run = |code: i32| -> Value {
            let output = lab.run(&["--json", "test", "run", file]);
            assert_eq!(output.status.code(), Some(code), "{output:?}");
            serde_json::from_slice(&output.stdout).unwrap()
        };
        let good = format!("model: {}", model("-2"));

        let dead = format!("variants: {{dead: {{must: fail, model: {}}}}}", model("0"));
        write("1 V", "0 V", &format!("{good}\n  {dead}"));
        let passed = run(0);
        assert_eq!(passed["verdict"], "passed", "{passed}");
        let check = &passed["checks"][0];
        assert_eq!(
            (&check["capture"], &check["signal"], &check["quantity"]),
            (&json!("shape"), &json!("in"), &json!("minimum"))
        );
        assert_eq!(
            (&check["mode"], &check["instrument"]),
            (&json!("simulation"), &json!(scope))
        );
        let dead = &passed["variants"][0]["checks"];
        assert_eq!(dead[1]["highest"], 0.0, "{dead}");
        assert_eq!(dead[3]["problem"], "less than one period");

        // The oscilloscope has its own signals again.
        let own = [
            "--json",
            "capture",
            scope,
            "--channel",
            "1",
            "--time",
            "500 us",
        ];
        let capture = lab.run(&own);
        let capture: Value = serde_json::from_slice(&capture.stdout).unwrap();
        let volts = capture["channels"][0]["volt"].as_array().unwrap();
        assert!(volts.contains(&json!(2.0)), "{capture}");

        // What was not measured never passes, and finds no fault either.
        let must_fail = format!(
            "{good}\n  variants: {{x: {{must: fail, model: {}}}}}",
            model("-2")
        );
        for (scale, level, problem) in [
            ("500 mV", "0 V", "the signal is outside of the screen"),
            ("1 V", "600 mV", "no trigger within 0.3 s"),
        ] {
            write(scale, level, &must_fail);
            let failed = run(7);
            let check = &failed["checks"][1];
            assert_eq!(check["verdict"], "failed", "{failed}");
            assert_eq!(
                (&check["measurements"], &check["highest"]),
                (&json!(0), &Value::Null)
            );
            assert!(
                check["problem"].as_str().unwrap().contains(problem),
                "{check}"
            );
            assert_eq!(failed["variants"][0]["verdict"], "failed", "{failed}");
        }

        write("1 V", "0 V", "");
        let dry = run(0);
        assert_eq!(dry["verdict"], "not_evaluated", "{dry}");
        assert_eq!(dry["checks"][0]["mode"], "dry_run");

        // Somebody else uses the oscilloscope while the test wants to capture.
        write("1 V", "0 V", &good);
        let trigger = ["--trigger", "5 V", "--timeout", "4 s"];
        let mut other = lab.command(&[&own[..], &trigger].concat());
        let mut other = other.stdout(Stdio::null()).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let late = run(7);
        let problem = &late["checks"][0]["problem"];
        let problem = problem.as_str().unwrap();
        assert!(problem.contains("oscilloscope was busy"), "{late}");
        other.wait().unwrap();

        // During the test, nobody else can use it.
        write("1 V", "0 V", &good);
        let generator = scope.replace("scope", "gen");
        let test = lab.start_test_with(file, [&generator, &generator]);
        let error = lab.fails(4, &own[1..]);
        assert!(error.contains("a test is using"), "{error}");
        assert_eq!(test.wait_with_output().unwrap().status.code(), Some(0));
    }
}

/// @relation(TST-041, scope=function)
#[test]
fn example_of_the_amplifier_passes() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples");
    let lab = Lab::new(&std::fs::read_to_string(examples.join("generator.yaml")).unwrap());
    let test = examples.join("amplifier-test.yaml");
    let output = lab.run(&["--json", "test", "run", test.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let run: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(run["checks"][0]["highest"], 1.0, "{run}");
    // Without the load that the setup states, the voltage is twice as high.
    assert_eq!(run["variants"][1]["name"], "input not terminated");
    let volt = run["variants"][1]["checks"][0]["highest"].as_f64().unwrap();
    assert!((volt - 2.0).abs() < 1e-6, "{volt}");
}

/// @relation(SYN-001, SYN-006, SYN-007, SYN-010, SYN-011, scope=function)
#[test]
fn example_with_triggers_passes() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples");
    let lab = Lab::new(&std::fs::read_to_string(examples.join("trigger.yaml")).unwrap());
    let test = examples.join("trigger-test.yaml");
    let output = lab.run(&["--json", "test", "run", test.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let run: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(run["verdict"], "passed", "{run}");
    let volt = |check: usize| run["checks"][check]["highest"].as_f64().unwrap();
    assert!(
        (volt(0) - 2.5).abs() < 0.01 && (volt(3) - 1.25).abs() < 0.01,
        "{run}"
    );
    let [signal, capture] = &run["synced"].as_array().unwrap()[..] else {
        panic!("{run}")
    };
    // The generator cannot start before the trigger, but the test wants a delay.
    assert_eq!(signal["name"], "input");
    assert_eq!(
        (&signal["path"], &signal["time_error"]),
        (&json!("internal"), &json!(5e-9))
    );
    assert_eq!(capture["started"], "capture");
    assert_eq!(
        (&capture["path"], &capture["time_error"]),
        (&json!("internal"), &json!(5e-9))
    );
    // Too exact for this trigger. The simulation runs anyway and says that.
    let text = std::fs::read_to_string(&test).unwrap();
    let file = lab.directory.path().join("test.yaml");
    std::fs::write(
        &file,
        text.replace("max_time_error: 1 us", "max_time_error: 1 ns"),
    )
    .unwrap();
    let output = lab.run(&["test", "run", file.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let expected = "signal \"input\" starts 500 us after \"enable\": no trigger path: the trigger \
        from combo.generator.ch1 to combo.generator.ch2 has a time error of up to 5 ns, but 1 ns \
        are permitted";
    assert!(text.contains(expected), "{text}");
}

/// @relation(SYN-007, SYN-010, scope=function)
#[test]
fn simulation_runs_without_a_trigger_path_and_says_so() {
    let lab = Lab::new(
        "instruments:\n  supply: {class: PowerSupply, driver: simulated}\n  \
         scope: {class: Oscilloscope, driver: simulated}\n\
         connections:\n  in: [supply.+, scope.CH1, dut.IN]\n  \
         ground: [supply.-, scope.GND, dut.GND]\n",
    );
    let file = lab.directory.path().join("test.yaml");
    let text = "name: Test\nsteps:\n- name: One\n  duration: 1 s\n  signals:\n    \
        in: {type: dc_supply, hi: dut.IN, lo: dut.GND, events: [\
        {at: 100 ms, voltage: 4 V, current_limit: 1 A, output: true}]}\n  \
        captures: {edge: {sync: {signal: in}, time_per_div: 1 ms, channels: {in: {hi: dut.IN, \
        lo: dut.GND, volt_per_div: 1 V, expected: {minimum: {max: 10 mV}, mean: {min: 1.9 V, \
        max: 2.1 V}}}}}}\n  model: {}\n";
    std::fs::write(&file, text).unwrap();
    let output = lab.run(&["--json", "test", "run", file.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    let run: Value = serde_json::from_slice(&output.stdout).unwrap();
    let synced = &run["synced"][0];
    assert_eq!(
        (&synced["path"], &synced["time_error"]),
        (&json!(null), &json!(null))
    );
    let problem = "DenLab knows no trigger from supply to scope";
    assert_eq!(synced["problem"], problem);
    lab.ok(&["stop"]);

    // Real instruments would not start together.
    let path = lab.directory.path().join("denlab.yaml");
    let setup = std::fs::read_to_string(&path).unwrap();
    let program = env!("CARGO_BIN_EXE_denlab").replace('\\', "/");
    let driver = format!("driver: [\"{program}\", driver, simulated]");
    std::fs::write(&path, setup.replacen("driver: simulated", &driver, 1)).unwrap();
    let error = lab.fails(4, &["test", "run", "--real", file.to_str().unwrap()]);
    let expected = "capture \"edge\" starts with \"in\": DenLab cannot use triggers of real \
        instruments yet, and supply is one";
    assert!(error.contains(expected), "{error}");
    assert!(!lab.instrument("supply").output_on);
    // The editor says it before the start.
    let test: Value = serde_yaml_ng::from_str(text).unwrap();
    let answer = lab.send("POST", "/api/v1/test/check", &test);
    let checked: Value = serde_json::from_str(answer.split_once("\r\n\r\n").unwrap().1).unwrap();
    let problem = checked["problem"].as_str().unwrap();
    assert!(problem.contains(expected), "{problem}");
}

/// The oscilloscope still waits for its trigger then.
///
/// @relation(TST-008, TST-041, scope=function)
#[test]
fn test_that_is_stopped_during_a_capture_ends_at_once() {
    let lab = Lab::new(
        "instruments:\n  gen: {class: FunctionGenerator, driver: simulated, limits: {voltage: 5 V}}\n  \
         scope: {class: Oscilloscope, driver: simulated}\n\
         connections:\n  in: [gen.OUT, scope.CH1, dut.IN]\n  \
         ground: [gen.GND, scope.GND, dut.GND]\n",
    );
    let file = lab.directory.path().join("test.yaml");
    let text = "name: Test\nsteps:\n- name: One\n  duration: 12 s\n  signals:\n    \
        in: {type: waveform, hi: dut.IN, lo: dut.GND, events: [\
        {at: 0 s, shape: sine, frequency: 1 kHz, amplitude: 1 V, output: true}]}\n  \
        captures: {a: {at: 0 s, time_per_div: 1 ms, \
        trigger: {channel: in, level: 2 V, timeout: 10 s}, channels: {in: {hi: dut.IN, \
        lo: dut.GND, volt_per_div: 1 V, expected: {maximum: {min: 900 mV}}}}}}\n  model: {}\n";
    std::fs::write(&file, text).unwrap();
    let test = lab.start_test_with(file.to_str().unwrap(), ["gen", "gen"]);
    std::thread::sleep(Duration::from_millis(500));
    let started = Instant::now();
    assert!(lab.run(&["test", "stop"]).status.success());
    assert_eq!(test.wait_with_output().unwrap().status.code(), Some(5));
    assert!(started.elapsed() < Duration::from_secs(4), "{started:?}");
    assert!(!lab.instrument("gen").output_on);
}

/// @relation(SAF-001, INS-019, INS-029, TST-003, TST-035, scope=function)
#[test]
fn test_with_a_signal_above_a_limit_does_not_start() {
    let setup = format!(
        "{GENERATORS}connections:\n  in: [gen.OUT, dut.IN]\n  ground: [gen.GND, dut.GND]\n"
    );
    let lab = Lab::new(&setup);
    let file = lab.directory.path().join("test.yaml");
    let check = |event: &str| {
        let text = format!(
            "name: Test\nsteps:\n- name: One\n  duration: 1 s\n  signals:\n    \
             in: {{type: waveform, hi: dut.IN, lo: dut.GND, events: [\
             {{at: 0 s, shape: square, frequency: 1 kHz, amplitude: 4 V, output: true}}, \
             {{at: 500 ms, {event}}}]}}\n"
        );
        std::fs::write(&file, text).unwrap();
        lab.run(&["test", "run", file.to_str().unwrap()])
    };
    for (event, code, reason) in [
        (
            "offset: -6.1 V",
            3,
            "at 0.5 s: the signal reaches -10.1 V, which is above the limit",
        ),
        (
            "frequency: 26 MHz",
            4,
            "at 0.5 s: gen: 26 MHz is more than the 25 MHz",
        ),
    ] {
        let output = check(event);
        assert_eq!(output.status.code(), Some(code), "{output:?}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(error.contains(reason), "{error}");
        assert!(!lab.instrument("gen").output_on);
    }
    let output = check("offset: -6 V");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    // With its load, the generator has to generate twice as much.
    let signal = lab.instrument("gen").signal.unwrap();
    assert_eq!((signal.peak_volt, signal.offset_volt), (8.0, -12.0));
    assert!(!lab.instrument("gen").output_on);
}
