//! The service: starts the drivers, watches them, checks limits and switches
//! off. [`crate::api`] makes it available to the command line.
//!
//! @relation(INS-002, INS-003, ARCH-009, SAF-010, scope=file)

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use prost::Message;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::{broadcast, oneshot};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use zeromq::ZmqMessage;
use zeromq::{RouterRecvHalf, RouterSendHalf, RouterSocket, Socket, SocketRecv, SocketSend};

use crate::capture::{Capture, Waveforms};
use crate::driver;
use crate::player::Player;
use crate::protocol::{self as pb, to_driver::Body as Request, to_service::Body as Answer};
use crate::recording::{Action, Clock, Recorder, Running};
use crate::setup::{self, BuiltIn, Class, Driver, Limits, SetupFile};
use crate::units::{Ampere, Volt, Watt};

/// Time between two measurements, 10 per second (OPS-007).
///
/// @relation(OPS-007, scope=line)
const MEASURING: Duration = Duration::from_millis(100);
const HEARTBEAT: Duration = Duration::from_millis(250);
/// @relation(SAF-009, scope=line)
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(1);
/// A driver that has not confirmed by then is ended, so that its switch-off
/// function is done within 500 ms.
///
/// @relation(SAF-012, scope=line)
const OFF_TIMEOUT: Duration = Duration::from_millis(200);
/// A driver without an answer for this time counts as failed.
const ANSWER_TIMEOUT: Duration = Duration::from_secs(1);
/// Starting a driver and connecting to the instrument.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Capturing and sending the samples, in addition to the wait for the trigger.
const CAPTURE_TIMEOUT: Duration = Duration::from_secs(6);
/// Time until a lost instrument is tried again.
const RECONNECT: Duration = Duration::from_secs(2);
const SWITCH_OFF_FUNCTION_TIMEOUT: Duration = Duration::from_secs(5);
/// A driver that stops reading fills its queue. Sending must not wait for it.
const SEND_TIMEOUT: Duration = Duration::from_millis(50);
/// Checking values needs no instrument, only the start of the driver.
const CHECK_TIMEOUT: Duration = Duration::from_secs(5);
const STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// A test reads its measurements about as often as they are taken.
const MEASUREMENTS_WAITING: usize = 1000;

/// Kind of an error. It determines the exit code of the command (OPS-002).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    UnknownInstrument,
    /// DenLab has rejected the request, for example because of a limit.
    Rejected,
    /// The instrument has not carried out the request, or it is unknown.
    NotCarriedOut,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Error {
    pub kind: ErrorKind,
    pub message: String,
}

type Result<T> = std::result::Result<T, Error>;

pub(crate) fn rejected(message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::Rejected,
        message: message.into(),
    }
}

pub(crate) fn not_carried_out(message: impl Into<String>) -> Error {
    Error {
        kind: ErrorKind::NotCarriedOut,
        message: message.into(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    Connecting,
    Connected,
    /// The state of the instrument is unknown.
    Lost,
    /// The driver does not fit to this service.
    Rejected,
}

/// Everything that is known about an instrument, as all clients see it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InstrumentView {
    pub name: String,
    pub class: Class,
    /// Whether DenLab simulates it. Tests with other ones need `real=true`.
    #[serde(default)]
    pub simulated: bool,
    pub connection: Connection,
    /// Why the instrument is not connected.
    pub error: Option<String>,
    pub info: Option<Info>,
    pub limits: LimitsView,
    /// `null` if the state is unknown, and for an oscilloscope.
    pub state: Option<State>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Info {
    pub manufacturer: String,
    pub model: String,
    pub serial_number: String,
    /// The output stays on if the connection to the instrument is lost.
    ///
    /// @relation(SAF-015, scope=line)
    pub output_stays_on: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct LimitsView {
    pub volt: f64,
    pub ampere: Option<f64>,
    pub watt: Option<f64>,
}

/// Measurement and status of a power supply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Time of the measurement on the clock of the service.
    ///
    /// @relation(ARCH-011, scope=line)
    pub time: String,
    pub output_on: bool,
    pub set_volt: f64,
    pub set_ampere: f64,
    pub volt: f64,
    pub ampere: f64,
    pub watt: f64,
    /// `CV` or `CC` while the output is on.
    pub regulation: Option<String>,
    /// Protection that has switched off the output, such as `OVP`.
    pub tripped: Option<String>,
    /// DenLab has locked the controls on the instrument.
    ///
    /// @relation(INS-012, scope=line)
    pub controls_locked: bool,
    #[serde(skip)]
    pub(crate) time_ns: u64,
}

fn time_text(time_ns: u64) -> String {
    let time = UNIX_EPOCH + Duration::from_nanos(time_ns);
    humantime::format_rfc3339_millis(time).to_string()
}

impl State {
    fn new(state: &pb::PowerSupplyState, time_ns: u64) -> Self {
        let regulation = match state.regulation() {
            pb::Regulation::Unspecified => None,
            pb::Regulation::ConstantVoltage => Some("CV"),
            pb::Regulation::ConstantCurrent => Some("CC"),
        };
        let tripped = match state.tripped() {
            pb::Protection::Unspecified => None,
            pb::Protection::OverVoltage => Some("OVP"),
            pb::Protection::OverCurrent => Some("OCP"),
            pb::Protection::OverPower => Some("OPP"),
            pb::Protection::OverTemperature => Some("OTP"),
            pb::Protection::Other => Some("other"),
        };
        Self {
            time: time_text(time_ns),
            output_on: state.output_on,
            set_volt: state.set_volt,
            set_ampere: state.set_ampere,
            volt: state.volt,
            ampere: state.ampere,
            watt: state.volt * state.ampere,
            regulation: regulation.map(Into::into),
            tripped: tripped.map(Into::into),
            controls_locked: state.controls_locked,
            time_ns,
        }
    }
}

/// Instruments often calculate with 32 bit, so 0.1 A can be 0.1000000015 A.
/// A value that is not a number may be anything, so it counts as above.
fn above(value: f64, limit: f64) -> bool {
    value.is_nan() || value > limit + limit.max(1.0) * 1e-6
}

impl Limits {
    /// Checks set values. The power is the highest that they allow.
    ///
    /// @relation(SAF-001, scope=function)
    pub fn check(&self, volt: Option<f64>, ampere: Option<f64>) -> std::result::Result<(), String> {
        if let Some(volt) = volt.filter(|v| above(*v, self.voltage.0)) {
            let (volt, limit) = (Volt(volt), self.voltage);
            return Err(format!("{volt} is above the limit of {limit}"));
        }
        if let (Some(ampere), Some(limit)) = (ampere, self.current) {
            if above(ampere, limit.0) {
                return Err(format!("{} is above the limit of {limit}", Ampere(ampere)));
            }
        }
        if let (Some(volt), Some(ampere), Some(limit)) = (volt, ampere, self.power) {
            if above(volt * ampere, limit.0) {
                return Err(format!(
                    "{} and {} allow {}, which is above the limit of {limit}",
                    Volt(volt),
                    Ampere(ampere),
                    Watt(volt * ampere)
                ));
            }
        }
        Ok(())
    }

    /// Warnings for an output that is already on. Measurements are inaccurate,
    /// so they count from 1 % above the limit.
    ///
    /// @relation(SAF-014, scope=function)
    fn warnings(&self, state: &State) -> Vec<String> {
        if !state.output_on {
            return Vec::new();
        }
        let mut warnings = Vec::new();
        for (what, value, limit) in [
            ("set voltage", state.set_volt, Some(self.voltage.0)),
            ("set current", state.set_ampere, self.current.map(|l| l.0)),
            ("voltage", state.volt / 1.01, Some(self.voltage.0)),
            ("current", state.ampere / 1.01, self.current.map(|l| l.0)),
            ("power", state.watt / 1.01, self.power.map(|l| l.0)),
        ] {
            if limit.is_some_and(|limit| above(value, limit)) {
                warnings.push(format!(
                    "The output is on and its {what} is above the limit"
                ));
            }
        }
        warnings
    }
}

/// Result of switching off one instrument.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OffResult {
    pub name: String,
    pub off: bool,
    /// Who switched off, or why the output may still be on.
    pub detail: String,
}

struct Instrument {
    name: String,
    config: setup::Instrument,
    view: Mutex<InstrumentView>,
    /// Token of the connected driver.
    token: Mutex<Option<String>>,
    process: tokio::sync::Mutex<Process>,
    /// One command after the other. Switching off does not wait for it.
    commands: tokio::sync::Mutex<()>,
    /// Held while a message is sent that switches.
    switching: tokio::sync::Mutex<()>,
    /// Counts how often the output was switched off, so that a command that
    /// has started before does not switch it on again.
    switched_off: AtomicU64,
    recorder: Arc<Recorder>,
    /// The driver can check set values.
    checks_values: AtomicBool,
    /// Held while it does, so that there is only one more process.
    checking: tokio::sync::Mutex<()>,
    /// For a test that evaluates the measurements.
    measured: broadcast::Sender<State>,
}

#[derive(Default)]
struct Process {
    child: Option<Child>,
    /// Token of a driver that was ended, and whether the switch-off function
    /// has succeeded for it.
    forced: Option<(String, std::result::Result<(), String>)>,
}

impl Instrument {
    fn has_output(&self) -> bool {
        self.config.class.has_output()
    }

    fn token(&self) -> Option<String> {
        self.token.lock().unwrap().clone()
    }

    fn view(&self) -> InstrumentView {
        self.view.lock().unwrap().clone()
    }

    fn store(&self, state: State) {
        let mut view = self.view.lock().unwrap();
        if view.connection != Connection::Connected {
            return;
        }
        // Answers may overtake each other between here and the receiver.
        if view
            .state
            .as_ref()
            .is_some_and(|s| s.time_ns > state.time_ns)
        {
            return;
        }
        view.warnings = self.config.limits.warnings(&state);
        self.recorder.measurement(&self.name, state.time_ns, &state);
        // An error only means that nobody needs it.
        let _ = self.measured.send(state.clone());
        view.state = Some(state);
    }

    fn disconnected(&self, connection: Connection, error: String) {
        *self.token.lock().unwrap() = None;
        let mut view = self.view.lock().unwrap();
        if view.error.as_ref() != Some(&error) {
            log(&self.name, &error);
            self.recorder.connection(&self.name, Err(error.clone()));
        }
        view.connection = connection;
        view.error = Some(error);
        view.state = None;
        view.warnings.clear();
    }
}

fn log(name: &str, message: &str) {
    let time = humantime::format_rfc3339_millis(SystemTime::now());
    eprintln!("{time} {name}: {message}");
}

pub struct Service {
    pub setup: SetupFile,
    pub state_dir: PathBuf,
    endpoint: String,
    sender: RouterSendHalf,
    /// Who waits for which answer of which driver. Messages that nobody waits
    /// for, for example from an unknown driver, are dropped.
    waiting: Mutex<HashMap<(String, u64), oneshot::Sender<pb::ToService>>>,
    next_id: AtomicU64,
    clock: Clock,
    instruments: BTreeMap<String, Arc<Instrument>>,
    stopping: AtomicBool,
    recorder: Arc<Recorder>,
    /// The test that is running.
    pub player: Player,
}

impl Service {
    /// Starts the drivers of the setup.
    pub async fn start(
        setup: SetupFile,
        state_dir: PathBuf,
    ) -> std::result::Result<Arc<Self>, Box<dyn std::error::Error>> {
        let mut socket = RouterSocket::new();
        // Only this computer (SAF-020).
        let endpoint = socket.bind("tcp://127.0.0.1:0").await?.to_string();
        let (sender, receiver) = socket.split();
        let clock = Clock::new()?;
        let recorder = Arc::new(Recorder::new(&state_dir, clock));
        let instruments = setup
            .setup
            .instruments
            .iter()
            .map(|(name, config)| {
                let limits = &config.limits;
                let instrument = Instrument {
                    name: name.clone(),
                    config: config.clone(),
                    view: Mutex::new(InstrumentView {
                        name: name.clone(),
                        class: config.class,
                        simulated: config.driver.is_simulated(),
                        connection: Connection::Connecting,
                        error: None,
                        info: None,
                        limits: LimitsView {
                            volt: limits.voltage.0,
                            ampere: limits.current.map(|l| l.0),
                            watt: limits.power.map(|l| l.0),
                        },
                        state: None,
                        warnings: Vec::new(),
                    }),
                    token: Mutex::default(),
                    process: tokio::sync::Mutex::default(),
                    commands: tokio::sync::Mutex::default(),
                    switching: tokio::sync::Mutex::default(),
                    switched_off: AtomicU64::new(0),
                    recorder: recorder.clone(),
                    checks_values: AtomicBool::new(false),
                    checking: tokio::sync::Mutex::default(),
                    measured: broadcast::Sender::new(MEASUREMENTS_WAITING),
                };
                (name.clone(), Arc::new(instrument))
            })
            .collect();
        let service = Arc::new(Self {
            setup,
            state_dir,
            endpoint,
            sender,
            waiting: Mutex::default(),
            next_id: AtomicU64::new(1),
            clock,
            instruments,
            stopping: AtomicBool::new(false),
            recorder,
            player: Player::default(),
        });
        tokio::spawn(service.clone().receive(receiver));
        for instrument in service.instruments.values() {
            tokio::spawn(service.clone().supervise(instrument.clone()));
        }
        Ok(service)
    }

    async fn receive(self: Arc<Self>, mut receiver: RouterRecvHalf) {
        loop {
            let frames = match receiver.recv().await {
                Ok(frames) => frames.into_vec(),
                Err(error) => {
                    log("service", &format!("receiver ended: {error}"));
                    return;
                }
            };
            let [token, message, ..] = &frames[..] else {
                continue;
            };
            let (Ok(token), Ok(message)) = (
                String::from_utf8(token.to_vec()),
                pb::ToService::decode(&message[..]),
            ) else {
                continue;
            };
            let waiting = self
                .waiting
                .lock()
                .unwrap()
                .remove(&(token, message.reply_to));
            if let Some(waiting) = waiting {
                let _ = waiting.send(message);
            }
        }
    }

    /// Sends without waiting in the library: while its `send` waits for a full
    /// queue, it holds a lock that other drivers may need too. So it is only
    /// polled once and tried again later. A cancelled `send` has sent nothing.
    async fn send(&self, token: &str, id: u64, body: Request) -> std::result::Result<(), String> {
        let deadline = Instant::now() + SEND_TIMEOUT;
        loop {
            let message = pb::ToDriver {
                id,
                service_time_ns: self.clock.now(),
                body: Some(body.clone()),
            };
            let mut frames = ZmqMessage::from(token.as_bytes().to_vec());
            frames.push_back(message.encode_to_vec().into());
            let mut sender = self.sender.clone();
            tokio::select! {
                biased;
                result = sender.send(frames) => return result.map_err(|e| e.to_string()),
                _ = std::future::ready(()) => {}
            }
            if Instant::now() > deadline {
                return Err("the driver does not read its messages".into());
            }
            sleep(Duration::from_millis(1)).await;
        }
    }

    fn expect(&self, token: &str, id: u64) -> Expected<'_> {
        let (sender, receiver) = oneshot::channel();
        let key = (token.to_string(), id);
        self.waiting.lock().unwrap().insert(key.clone(), sender);
        Expected {
            service: self,
            key,
            receiver,
        }
    }

    async fn request(
        &self,
        token: &str,
        body: Request,
        limit: Duration,
    ) -> std::result::Result<pb::ToService, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let expected = self.expect(token, id);
        self.send(token, id, body).await?;
        expected.wait(limit).await
    }

    /// Lets the driver check set values without the instrument. Says for each
    /// why it is not valid. `None` if the driver cannot check them.
    ///
    /// The driver gets a process of its own for this. So it does not matter
    /// whether the instrument is connected or what the driver is doing now.
    ///
    /// @relation(INS-013, scope=function)
    pub async fn check_values(
        &self,
        name: &str,
        values: &[driver::Values],
    ) -> Option<Vec<Option<String>>> {
        let instrument = &self.instruments[name];
        // Right after the start, the driver has not yet said whether it can.
        let deadline = Instant::now() + CHECK_TIMEOUT;
        while !instrument.checks_values.load(Ordering::Relaxed) {
            let connecting = instrument.view().connection == Connection::Connecting;
            if !connecting || Instant::now() > deadline {
                return None;
            }
            sleep(Duration::from_millis(10)).await;
        }
        let run = async {
            let _one = instrument.checking.lock().await;
            let mut child = self
                .command(instrument, "check")?
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()?;
            let mut input = child.stdin.take().expect("it is piped");
            let values = serde_json::to_vec(values)?;
            let write = async move { input.write_all(&values).await };
            let (written, output) = tokio::join!(write, child.wait_with_output());
            written?;
            let output = output?;
            if !output.status.success() {
                return Err(std::io::Error::other(output.status.to_string()));
            }
            let reasons: Vec<Option<String>> = serde_json::from_slice(&output.stdout)?;
            std::io::Result::Ok(reasons)
        };
        let problem = match timeout(CHECK_TIMEOUT, run).await {
            Ok(Ok(reasons)) if reasons.len() == values.len() => return Some(reasons),
            Ok(Ok(_)) => "the number of answers is wrong".to_string(),
            Ok(Err(error)) => error.to_string(),
            Err(_) => "it takes too long".to_string(),
        };
        log(name, &format!("the driver did not check values: {problem}"));
        None
    }

    /// Program and arguments of a driver, without the mode such as `run`.
    ///
    /// @relation(INS-004, SAF-024, scope=function)
    fn command(&self, instrument: &Instrument, mode: &str) -> std::io::Result<Command> {
        let mut command = match &instrument.config.driver {
            Driver::BuiltIn(BuiltIn::Simulated) => {
                let mut command = Command::new(std::env::current_exe()?);
                command.args(["driver", "simulated"]);
                command
            }
            Driver::Command(parts) => {
                let mut command = Command::new(&parts[0]);
                command.args(&parts[1..]);
                command
            }
        };
        let config = driver::Config {
            name: instrument.name.clone(),
            class: instrument.config.class,
            state_dir: self.state_dir.clone(),
            simulation: instrument.config.simulation.clone(),
            connection: instrument.config.connection.clone(),
        };
        command
            .arg(mode)
            .env(driver::CONFIG, serde_json::to_string(&config)?)
            // Paths in the setup are relative to its file.
            .current_dir(self.setup.path.parent().expect("the path is absolute"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .kill_on_drop(true);
        // Ctrl+C is for the service: it switches off before the drivers end.
        #[cfg(unix)]
        command.process_group(0);
        #[cfg(windows)]
        command.creation_flags(crate::cli::BACKGROUND);
        Ok(command)
    }

    /// Starts the driver and waits until it is connected to its instrument.
    async fn connect(&self, instrument: &Instrument) -> std::result::Result<String, ConnectError> {
        let mut random = [0; 16];
        getrandom::fill(&mut random).map_err(|e| e.to_string())?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let hello = self.expect(&token, 0);
        {
            let mut process = instrument.process.lock().await;
            if self.stopping.load(Ordering::SeqCst) {
                return Err("the service is stopping".to_string().into());
            }
            let child = self
                .command(instrument, "run")
                .and_then(|mut command| {
                    command
                        .env(driver::ENDPOINT, &self.endpoint)
                        .env(driver::TOKEN, &token)
                        .spawn()
                })
                .map_err(|e| format!("the driver does not start: {e}"))?;
            process.child = Some(child);
        }
        let hello = tokio::select! {
            hello = hello.wait(CONNECT_TIMEOUT) => hello?,
            reason = self.ended(instrument) => return Err(reason.into()),
        };
        let Some(Answer::Hello(hello)) = hello.body else {
            return Err("the first message of the driver is not Hello"
                .to_string()
                .into());
        };
        // @relation(ARCH-012, scope=line)
        let reason = if hello.protocol_version != pb::VERSION {
            Some(format!(
                "the service has version {} of the driver protocol, the driver has version {}",
                pb::VERSION,
                hello.protocol_version
            ))
        } else if hello.instrument_class != instrument.config.class.to_string() {
            Some(format!(
                "the driver is for the class {}, the setup says {}",
                hello.instrument_class, instrument.config.class
            ))
        } else {
            None
        };
        if let Some(reason) = reason {
            let reject = Request::Reject(pb::Reject {
                reason: reason.clone(),
            });
            let _ = self.send(&token, 0, reject).await;
            // Time to read the message and to show it.
            let _ = timeout(STOP_TIMEOUT, self.ended(instrument)).await;
            return Err(ConnectError::Rejected(reason));
        }
        instrument
            .checks_values
            .store(hello.checks_values, Ordering::Relaxed);
        let welcome = Request::Welcome(pb::Welcome {
            heartbeat_timeout_ms: HEARTBEAT_TIMEOUT.as_millis() as u32,
        });
        let connected = tokio::select! {
            answer = self.request(&token, welcome, CONNECT_TIMEOUT) => answer?,
            error = self.heartbeat(&token) => return Err(error.into()),
            reason = self.ended(instrument) => return Err(reason.into()),
        };
        let info = match connected.body {
            Some(Answer::Connected(info)) => info,
            Some(Answer::Failed(failed)) => return Err(failed.reason.into()),
            _ => return Err("the driver did not answer Connected".to_string().into()),
        };
        let mut view = instrument.view.lock().unwrap();
        view.connection = Connection::Connected;
        view.error = None;
        view.info = Some(Info {
            manufacturer: info.manufacturer,
            model: info.model,
            serial_number: info.serial_number,
            output_stays_on: info.output_stays_on,
        });
        *instrument.token.lock().unwrap() = Some(token.clone());
        Ok(token)
    }

    /// Sends the sign of life until that fails.
    ///
    /// @relation(SAF-009, scope=function)
    async fn heartbeat(&self, token: &str) -> String {
        loop {
            let message = Request::Heartbeat(pb::Heartbeat {});
            if let Err(error) = self.send(token, 0, message).await {
                return error;
            }
            sleep(HEARTBEAT).await;
        }
    }

    /// Waits until the driver ends.
    async fn ended(&self, instrument: &Instrument) -> String {
        loop {
            // Locked: it is just being ended.
            if let Ok(mut process) = instrument.process.try_lock() {
                match process.child.as_mut().map(|child| child.try_wait()) {
                    Some(Ok(None)) => {}
                    Some(Ok(Some(status))) => return format!("the driver has ended: {status}"),
                    Some(Err(error)) => return format!("the driver has ended: {error}"),
                    None => return "the driver was ended because it did not switch off".into(),
                }
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    /// Reads the instrument regularly until that fails.
    async fn measure(&self, instrument: &Instrument, token: &str) -> String {
        loop {
            let started = Instant::now();
            // A capture can take longer than an answer may take.
            let capturing = match instrument.has_output() {
                true => None,
                false => Some(instrument.commands.lock().await),
            };
            if let Err(error) = self.read(instrument, token).await {
                return error;
            }
            drop(capturing);
            sleep(MEASURING.saturating_sub(started.elapsed())).await;
        }
    }

    /// Only an error if the connection is lost.
    async fn read(
        &self,
        instrument: &Instrument,
        token: &str,
    ) -> std::result::Result<Option<State>, String> {
        let read = Request::Read(pb::Read {});
        let answer = self.request(token, read, ANSWER_TIMEOUT).await?;
        match answer.body {
            Some(Answer::PowerSupply(state)) => {
                let state = State::new(&state, answer.service_time_ns);
                instrument.store(state.clone());
                Ok(Some(state))
            }
            Some(Answer::Oscilloscope(_)) => Ok(None),
            Some(Answer::Failed(failed)) if !failed.connection_lost => Ok(None),
            Some(Answer::Failed(failed)) => Err(failed.reason),
            _ => Err("the driver gave a wrong answer".into()),
        }
    }

    /// Keeps the driver of one instrument running.
    async fn supervise(self: Arc<Self>, instrument: Arc<Instrument>) {
        loop {
            match self.connect(&instrument).await {
                Ok(token) => {
                    log(&instrument.name, "connected");
                    let info = instrument.view().info;
                    self.recorder.connection(&instrument.name, Ok(info));
                    // The sign of life comes from the same task as the
                    // measurements. If it fails, the driver switches off.
                    let reason = tokio::select! {
                        reason = self.measure(&instrument, &token) => reason,
                        reason = self.heartbeat(&token) => reason,
                        reason = self.ended(&instrument) => reason,
                    };
                    self.lost(&instrument, &token, reason).await;
                }
                Err(error) => {
                    if let Some(mut child) = instrument.process.lock().await.child.take() {
                        let _ = child.kill().await;
                    }
                    if self.stopping.load(Ordering::SeqCst) {
                        return;
                    }
                    match error {
                        ConnectError::Rejected(reason) => {
                            instrument.disconnected(Connection::Rejected, reason);
                            return;
                        }
                        ConnectError::Failed(reason) => {
                            instrument.disconnected(Connection::Lost, reason);
                        }
                    }
                }
            }
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            // Connecting again does not change anything on the instrument.
            sleep(RECONNECT).await;
        }
    }

    /// The connection to an instrument was lost or its driver has failed.
    ///
    /// @relation(SAF-007, SAF-008, scope=function)
    async fn lost(self: &Arc<Self>, instrument: &Arc<Instrument>, token: &str, reason: String) {
        instrument.disconnected(Connection::Lost, reason.clone());
        if self.stopping.load(Ordering::SeqCst) {
            return;
        }
        let message = format!("the connection to {} was lost", instrument.name);
        self.player.abort(&message);
        let mut others = JoinSet::new();
        for other in self.instruments.values() {
            if !Arc::ptr_eq(other, instrument) && other.has_output() {
                let (service, other) = (self.clone(), other.clone());
                others.spawn(async move { service.switch_off(&other).await });
            }
        }
        let result = self.force_off(instrument, Some(token)).await;
        if instrument.has_output() {
            let result = match result {
                Ok(()) => "the output was switched off".to_string(),
                Err(error) => format!("the output may still be on: {error}"),
            };
            instrument.disconnected(Connection::Lost, format!("{reason}; {result}"));
        }
        while let Some(result) = others.join_next().await {
            if let Ok(result) = result {
                let message = format!("switched off with {}: {}", instrument.name, result.detail);
                log(&result.name, &message);
            }
        }
    }

    /// Ends the driver and starts its switch-off function, if the instrument
    /// has an output.
    ///
    /// @relation(SAF-010, scope=function)
    async fn force_off(
        &self,
        instrument: &Instrument,
        token: Option<&str>,
    ) -> std::result::Result<(), String> {
        let mut process = instrument.process.lock().await;
        if let (Some(token), Some((forced, Ok(())))) = (token, &process.forced) {
            if token == forced {
                return Ok(());
            }
        }
        if let Some(mut child) = process.child.take() {
            child.kill().await.map_err(|e| e.to_string())?;
        }
        if !instrument.has_output() {
            return Ok(());
        }
        let run = async {
            let mut child = self
                .command(instrument, "switch-off")
                .and_then(|mut command| command.spawn())
                .map_err(|e| format!("the switch-off function does not start: {e}"))?;
            match timeout(SWITCH_OFF_FUNCTION_TIMEOUT, child.wait()).await {
                Ok(Ok(status)) if status.success() => Ok(()),
                Ok(Ok(status)) => Err(format!("the switch-off function has failed: {status}")),
                Ok(Err(error)) => Err(error.to_string()),
                Err(_) => Err("the switch-off function does not end".into()),
            }
        };
        let result = run.await;
        process.forced = token.map(|token| (token.to_string(), result.clone()));
        result
    }

    /// Switches off one output, with the switch-off function if the driver
    /// does not confirm in time.
    ///
    /// @relation(SAF-010, SAF-012, scope=function)
    async fn switch_off(&self, instrument: &Instrument) -> OffResult {
        let nothing = (None, None);
        let number = self.recorder.begin(&instrument.name, Action::Off, nothing);
        let result = self.switch_off_now(instrument).await;
        let error = (!result.off).then(|| result.detail.clone());
        self.recorder.end(number, error);
        result
    }

    async fn switch_off_now(&self, instrument: &Instrument) -> OffResult {
        instrument.switched_off.fetch_add(1, Ordering::SeqCst);
        let token = instrument.token();
        if let Some(token) = &token {
            let confirmed = timeout(OFF_TIMEOUT, async {
                let _switching = instrument.switching.lock().await;
                let off = Request::SwitchOff(pb::SwitchOff {});
                self.request(token, off, OFF_TIMEOUT).await
            });
            if let Ok(Ok(pb::ToService {
                service_time_ns,
                body: Some(Answer::PowerSupply(state)),
                ..
            })) = confirmed.await
            {
                if !state.output_on {
                    instrument.store(State::new(&state, service_time_ns));
                    return OffResult {
                        name: instrument.name.clone(),
                        off: true,
                        detail: "confirmed by the instrument".into(),
                    };
                }
            }
        }
        let result = self.force_off(instrument, token.as_deref()).await;
        if token.is_some() && instrument.token() == token {
            let reason = "the driver did not respond and was ended".to_string();
            instrument.disconnected(Connection::Lost, reason);
        }
        OffResult {
            name: instrument.name.clone(),
            off: result.is_ok(),
            detail: match result {
                Ok(()) => "the driver did not respond, its switch-off function was used".into(),
                Err(error) => format!("the output may still be on: {error}"),
            },
        }
    }

    /// Switches off all outputs of the setup at the same time.
    ///
    /// @relation(SAF-004, SAF-005, SAF-012, scope=function)
    pub async fn all_outputs_off(self: &Arc<Self>) -> Vec<OffResult> {
        let reason = "all outputs were switched off";
        self.player.abort(reason);
        let mut results = loop {
            let mut running = JoinSet::new();
            let outputs = self.instruments.values().filter(|i| i.has_output());
            for instrument in outputs {
                let (service, instrument) = (self.clone(), instrument.clone());
                running.spawn(async move { service.switch_off(&instrument).await });
            }
            let results = running.join_all().await;
            // A test that started in the meantime may have switched one on.
            if !self.player.abort(reason) {
                break results;
            }
        };
        results.sort_by(|a, b| a.name.cmp(&b.name));
        results
    }

    /// Switches off all outputs and ends the drivers.
    ///
    /// @relation(SAF-013, scope=function)
    pub async fn stop(self: &Arc<Self>) -> Vec<OffResult> {
        self.stopping.store(true, Ordering::SeqCst);
        let results = self.all_outputs_off().await;
        // It still uses the drivers.
        if timeout(STOP_TIMEOUT, self.player.ended()).await.is_err() {
            log("test", "does not end, the drivers are stopped anyway");
        }
        // The outputs are off. A disk that hangs must not hold up the rest.
        let recording = timeout(STOP_TIMEOUT, self.recorder.close()).await;
        if let Ok(Some(Running {
            error: Some(error), ..
        })) = recording
        {
            log("recording", &format!("not complete: {error}"));
        }
        let mut ending = JoinSet::new();
        for instrument in self.instruments.values() {
            let (service, instrument) = (self.clone(), instrument.clone());
            ending.spawn(async move {
                if let Some(token) = instrument.token() {
                    let _ = service.send(&token, 0, Request::Stop(pb::Stop {})).await;
                }
                let mut process = instrument.process.lock().await;
                if let Some(mut child) = process.child.take() {
                    if timeout(STOP_TIMEOUT, child.wait()).await.is_err() {
                        let _ = child.kill().await;
                    }
                }
            });
        }
        ending.join_all().await;
        results
    }

    /// Records an action from its beginning to its result.
    async fn recorded(
        &self,
        instrument: &Instrument,
        action: Action,
        values: (Option<f64>, Option<f64>),
        work: impl Future<Output = Result<InstrumentView>>,
    ) -> Result<InstrumentView> {
        let number = self.recorder.begin(&instrument.name, action, values);
        let result = work.await;
        let error = result.as_ref().err().map(|e| e.message.clone());
        self.recorder.end(number, error);
        result
    }

    /// The recording that is running.
    pub fn recording(&self) -> Option<Running> {
        self.recorder.running()
    }

    /// Records all instruments from now on.
    ///
    /// @relation(OPS-006, scope=function)
    pub async fn start_recording(&self) -> Result<Running> {
        let views = self.views();
        let started = self.recorder.start(&self.setup, &views).await;
        started.map_err(rejected)
    }

    /// Ends the recording. An error if it is not complete.
    ///
    /// @relation(OPS-006, scope=function)
    pub async fn stop_recording(&self) -> Result<Running> {
        let recording = self.recorder.stop().await;
        let recording = recording.ok_or_else(|| rejected("no recording is running"))?;
        match &recording.error {
            None => Ok(recording),
            Some(error) => Err(not_carried_out(format!(
                "the recording {} is not complete: {error}",
                recording.id
            ))),
        }
    }

    fn instrument(&self, name: &str) -> Result<&Arc<Instrument>> {
        self.instruments.get(name).ok_or_else(|| Error {
            kind: ErrorKind::UnknownInstrument,
            message: format!(
                "there is no instrument \"{name}\" in the setup, only: {}",
                self.instruments
                    .keys()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        })
    }

    /// An instrument whose output can be set and switched.
    fn supply(&self, name: &str) -> Result<&Arc<Instrument>> {
        let instrument = self.instrument(name)?;
        match instrument.config.class {
            Class::PowerSupply => Ok(instrument),
            Class::Oscilloscope => Err(rejected(format!(
                "{name} is an oscilloscope, use \"denlab capture {name}\""
            ))),
        }
    }

    /// Captures signals with an oscilloscope.
    ///
    /// @relation(INS-025, scope=function)
    pub async fn capture(&self, name: &str, settings: &Capture) -> Result<Waveforms> {
        let instrument = self.instrument(name)?;
        if instrument.config.class != Class::Oscilloscope {
            return Err(rejected(format!("{name} is not an oscilloscope")));
        }
        settings.check().map_err(rejected)?;
        let _command = instrument.commands.lock().await;
        let token = self.ready(instrument).await?;
        let request = Request::Capture(settings.into());
        let limit = settings.waits() + CAPTURE_TIMEOUT;
        let answer = self.request(&token, request, limit).await;
        let answer = answer.map_err(not_carried_out)?;
        let time = time_text(answer.service_time_ns);
        match answer.body {
            Some(Answer::Waveforms(waveforms)) => {
                Waveforms::new(name, time, settings, waveforms).map_err(not_carried_out)
            }
            Some(Answer::Failed(failed)) => Err(not_carried_out(failed.reason)),
            _ => Err(not_carried_out("the driver gave a wrong answer")),
        }
    }

    /// Waits while the driver of an instrument is starting.
    async fn settle(&self, instrument: &Instrument) -> InstrumentView {
        let deadline = Instant::now() + 2 * CONNECT_TIMEOUT;
        loop {
            let view = instrument.view();
            let waiting = match view.connection {
                Connection::Connecting => true,
                Connection::Connected => view.class.has_output() && view.state.is_none(),
                Connection::Lost | Connection::Rejected => false,
            };
            if !waiting || Instant::now() > deadline {
                return view;
            }
            sleep(Duration::from_millis(10)).await;
        }
    }

    pub async fn status(&self) -> Vec<InstrumentView> {
        let mut views = Vec::new();
        for instrument in self.instruments.values() {
            views.push(self.settle(instrument).await);
        }
        views
    }

    /// The current state, also of instruments that are still connecting.
    pub fn views(&self) -> Vec<InstrumentView> {
        self.instruments.values().map(|i| i.view()).collect()
    }

    pub async fn status_of(&self, name: &str) -> Result<InstrumentView> {
        Ok(self.settle(self.instrument(name)?).await)
    }

    /// Token of an instrument that can carry out commands.
    async fn ready(&self, instrument: &Instrument) -> Result<String> {
        if self.stopping.load(Ordering::SeqCst) {
            return Err(rejected("the service is stopping"));
        }
        let view = self.settle(instrument).await;
        instrument.token().ok_or_else(|| {
            let reason = view.error.unwrap_or("it is still connecting".into());
            not_carried_out(format!("{} is not connected: {reason}", instrument.name))
        })
    }

    fn state_of(&self, instrument: &Instrument, answer: pb::ToService) -> Result<InstrumentView> {
        match answer.body {
            Some(Answer::PowerSupply(state)) => {
                let state = State::new(&state, answer.service_time_ns);
                instrument.store(state.clone());
                let mut view = instrument.view();
                // What this command has done, also if another answer is newer.
                view.state = view.state.and(Some(state));
                Ok(view)
            }
            Some(Answer::Failed(failed)) => Err(not_carried_out(failed.reason)),
            _ => Err(not_carried_out("the driver gave a wrong answer")),
        }
    }

    async fn command_to(
        &self,
        instrument: &Instrument,
        token: &str,
        request: Request,
    ) -> Result<InstrumentView> {
        let answer = self
            .request(token, request, ANSWER_TIMEOUT)
            .await
            .map_err(not_carried_out)?;
        self.state_of(instrument, answer)
    }

    /// Reads the instrument now.
    pub async fn read_now(&self, name: &str) -> Result<InstrumentView> {
        let instrument = self.supply(name)?;
        let token = self.ready(instrument).await?;
        self.command_to(instrument, &token, Request::Read(pb::Read {}))
            .await
    }

    /// Sets voltage, current or both, if they are within the limits.
    ///
    /// @relation(SAF-001, INS-016, scope=function)
    pub async fn set(
        &self,
        name: &str,
        volt: Option<f64>,
        ampere: Option<f64>,
    ) -> Result<InstrumentView> {
        let instrument = self.supply(name)?;
        let work = self.set_values(instrument, User::Client, volt, ampere);
        self.recorded(instrument, Action::Set, (volt, ampere), work)
            .await
    }

    /// Like `set`, for the test that uses the instrument.
    pub(crate) async fn set_for_test(
        &self,
        name: &str,
        volt: Option<f64>,
        ampere: Option<f64>,
    ) -> Result<InstrumentView> {
        let instrument = self.instrument(name)?;
        let work = self.set_values(instrument, User::Test, volt, ampere);
        self.recorded(instrument, Action::Set, (volt, ampere), work)
            .await
    }

    /// While a test uses an instrument, only the test may change it. Everybody
    /// may switch off.
    ///
    /// The caller holds the lock for commands. So a command that has started
    /// before the test is over when the test reads the instrument.
    fn may_change(&self, instrument: &Instrument, user: User) -> Result<()> {
        if user == User::Client && self.player.uses(&instrument.name) {
            return Err(rejected(format!(
                "a test is using {}. \"denlab test stop\" ends it.",
                instrument.name
            )));
        }
        Ok(())
    }

    /// Reads an instrument when no command for it is running.
    pub(crate) async fn read_alone(&self, name: &str) -> Result<InstrumentView> {
        let instrument = self.instrument(name)?;
        let _command = instrument.commands.lock().await;
        let token = self.ready(instrument).await?;
        self.command_to(instrument, &token, Request::Read(pb::Read {}))
            .await
    }

    async fn set_values(
        &self,
        instrument: &Instrument,
        user: User,
        volt: Option<f64>,
        ampere: Option<f64>,
    ) -> Result<InstrumentView> {
        let valid = |value: Option<f64>| value.is_none_or(|v| v.is_finite() && v >= 0.0);
        if !valid(volt) || !valid(ampere) {
            return Err(rejected("a set value must not be negative"));
        }
        let limits = &instrument.config.limits;
        limits.check(volt, ampere).map_err(rejected)?;
        let _command = instrument.commands.lock().await;
        self.may_change(instrument, user)?;
        let token = self.ready(instrument).await?;
        let state = self.current(instrument, &token).await?;
        let (new_volt, new_ampere) = (
            volt.unwrap_or(state.set_volt),
            ampere.unwrap_or(state.set_ampere),
        );
        // The value that is not changed may already be above its limit. That
        // must not prevent lowering the other one.
        let power = Limits {
            voltage: Volt(f64::MAX),
            current: None,
            power: limits.power,
        };
        // A test sets one value after the other while the output is off. The old
        // other one does not matter then: switching on checks both again.
        let matters = user == User::Client || state.output_on;
        if matters && above(new_volt * new_ampere, state.set_volt * state.set_ampere) {
            power
                .check(Some(new_volt), Some(new_ampere))
                .map_err(rejected)?;
        }
        let set = Request::Set(pb::Set { volt, ampere });
        self.command_to(instrument, &token, set).await
    }

    async fn current(&self, instrument: &Instrument, token: &str) -> Result<State> {
        self.read(instrument, token)
            .await
            .map_err(not_carried_out)?
            .ok_or_else(|| not_carried_out("the instrument cannot be read"))
    }

    /// Switches on, if the set values on the instrument are within the limits.
    ///
    /// @relation(SAF-001, SAF-003, INS-016, scope=function)
    pub async fn switch_on(&self, name: &str) -> Result<InstrumentView> {
        let instrument = self.supply(name)?;
        let switched_off = instrument.switched_off.load(Ordering::SeqCst);
        let work = self.switch_on_now(instrument, User::Client, switched_off);
        self.recorded(instrument, Action::On, (None, None), work)
            .await
    }

    /// Like `switch_on`, for the test that uses the instrument. The output
    /// stays off if it was switched off since `switched_off` was read.
    pub(crate) async fn switch_on_for_test(
        &self,
        name: &str,
        switched_off: u64,
    ) -> Result<InstrumentView> {
        let instrument = self.instrument(name)?;
        let work = self.switch_on_now(instrument, User::Test, switched_off);
        self.recorded(instrument, Action::On, (None, None), work)
            .await
    }

    pub(crate) fn is_stopping(&self) -> bool {
        self.stopping.load(Ordering::SeqCst)
    }

    /// How often the output was switched off.
    pub(crate) fn switched_off(&self, name: &str) -> u64 {
        self.instruments[name].switched_off.load(Ordering::SeqCst)
    }

    /// What is known now, without waiting.
    pub(crate) fn view_of(&self, name: &str) -> InstrumentView {
        self.instruments[name].view()
    }

    /// The measurements of an instrument from now on.
    pub(crate) fn measurements(&self, name: &str) -> broadcast::Receiver<State> {
        self.instruments[name].measured.subscribe()
    }

    /// Time on the clock of the measurements.
    pub(crate) fn now_ns(&self) -> u64 {
        self.clock.now()
    }

    /// What is connected to a simulated instrument from now on.
    ///
    /// @relation(TST-016, scope=function)
    pub(crate) async fn simulate(&self, name: &str, load_ohm: Option<f64>) -> Result<()> {
        let instrument = self.instrument(name)?;
        let _command = instrument.commands.lock().await;
        let token = self.ready(instrument).await?;
        let simulate = Request::Simulate(pb::Simulate { load_ohm });
        self.command_to(instrument, &token, simulate).await?;
        Ok(())
    }

    /// Switches off one instrument for a test, without aborting the test.
    pub(crate) async fn switch_off_named(&self, name: &str) -> OffResult {
        self.switch_off(&self.instruments[name]).await
    }

    async fn switch_on_now(
        &self,
        instrument: &Instrument,
        user: User,
        switched_off: u64,
    ) -> Result<InstrumentView> {
        let _command = instrument.commands.lock().await;
        self.may_change(instrument, user)?;
        let token = self.ready(instrument).await?;
        let state = self.current(instrument, &token).await?;
        let limits = &instrument.config.limits;
        limits
            .check(Some(state.set_volt), Some(state.set_ampere))
            .map_err(|reason| rejected(format!("the output stays off: {reason}")))?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let expected = self.expect(&token, id);
        {
            // Nothing can switch off between this check and sending.
            let _switching = instrument.switching.lock().await;
            if instrument.switched_off.load(Ordering::SeqCst) != switched_off {
                return Err(rejected("the output was switched off in the meantime"));
            }
            let on = Request::SwitchOn(pb::SwitchOn {
                set_volt: state.set_volt,
                set_ampere: state.set_ampere,
                ovp_volt: Some(limits.voltage.0),
                ocp_ampere: limits.current.map(|limit| limit.0),
                opp_watt: limits.power.map(|limit| limit.0),
            });
            self.send(&token, id, on).await.map_err(not_carried_out)?;
        }
        let answer = expected
            .wait(ANSWER_TIMEOUT)
            .await
            .map_err(not_carried_out)?;
        let view = self.state_of(instrument, answer)?;
        match &view.state {
            Some(state) if state.output_on => Ok(view),
            Some(State {
                tripped: Some(tripped),
                ..
            }) => Err(not_carried_out(format!(
                "{tripped} has switched off the output"
            ))),
            _ => Err(not_carried_out("the output did not stay on")),
        }
    }

    pub async fn switch_off_one(&self, name: &str) -> Result<InstrumentView> {
        let instrument = self.supply(name)?;
        let abort = || {
            if self.player.uses(name) {
                self.player.abort(&format!("{name} was switched off"));
            }
        };
        abort();
        let result = self.switch_off(instrument).await;
        // A test may have started in the meantime.
        abort();
        match result.off {
            true => Ok(instrument.view()),
            false => Err(not_carried_out(result.detail)),
        }
    }

    /// Unlocks the controls on the instrument.
    ///
    /// @relation(INS-012, scope=function)
    pub async fn release(&self, name: &str) -> Result<InstrumentView> {
        let instrument = self.supply(name)?;
        let work = async {
            let _command = instrument.commands.lock().await;
            self.may_change(instrument, User::Client)?;
            let token = self.ready(instrument).await?;
            self.command_to(instrument, &token, Request::Release(pb::Release {}))
                .await
        };
        self.recorded(instrument, Action::Release, (None, None), work)
            .await
    }
}

/// Who sends a command.
#[derive(Clone, Copy, PartialEq)]
enum User {
    Client,
    Test,
}

enum ConnectError {
    Rejected(String),
    Failed(String),
}

impl From<String> for ConnectError {
    fn from(reason: String) -> Self {
        Self::Failed(reason)
    }
}

/// An answer that is awaited. Dropping it forgets the answer.
struct Expected<'a> {
    service: &'a Service,
    key: (String, u64),
    receiver: oneshot::Receiver<pb::ToService>,
}

impl Expected<'_> {
    async fn wait(mut self, limit: Duration) -> std::result::Result<pb::ToService, String> {
        match timeout(limit, &mut self.receiver).await {
            Ok(Ok(message)) => Ok(message),
            _ => Err("the driver does not answer".into()),
        }
    }
}

impl Drop for Expected<'_> {
    fn drop(&mut self) {
        self.service.waiting.lock().unwrap().remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> Limits {
        Limits {
            voltage: Volt(12.0),
            current: Some(Ampere(1.0)),
            power: Some(Watt(6.0)),
        }
    }

    /// @relation(SAF-001, scope=function)
    #[test]
    fn limits_apply_to_voltage_current_and_power() {
        let check = |volt, ampere| limits().check(volt, ampere);
        assert_eq!(check(Some(12.0), Some(0.5)), Ok(()));
        assert_eq!(check(None, Some(f64::from(1.0_f32))), Ok(()));
        for (volt, ampere, reason) in [
            (Some(12.001), None, "12.001 V is above the limit of 12 V"),
            (None, Some(1.001), "1.001 A is above the limit of 1 A"),
            (Some(12.0), Some(0.6), "above the limit of 6 W"),
        ] {
            let error = check(volt, ampere).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
        assert!(Limits::default().check(Some(60.1), None).is_err());
        assert!(Limits::default().check(Some(f64::NAN), None).is_err());
    }

    /// @relation(SAF-014, scope=function)
    #[test]
    fn warning_only_for_an_output_that_is_on() {
        let mut state = State::new(
            &pb::PowerSupplyState {
                output_on: true,
                set_volt: 12.0,
                set_ampere: 1.0,
                volt: 12.05,
                ampere: 0.45,
                ..Default::default()
            },
            0,
        );
        assert!(limits().warnings(&state).is_empty());
        state.set_volt = 13.0;
        assert_eq!(limits().warnings(&state).len(), 1);
        state.output_on = false;
        assert!(limits().warnings(&state).is_empty());
    }
}
