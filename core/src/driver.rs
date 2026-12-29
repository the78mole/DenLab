//! What every driver in Rust has in common: the driver protocol, the sign of
//! life and the switch-off function. A driver only implements [`PowerSupply`] or
//! [`Oscilloscope`].
//! `docs/driver-protocol.md` describes the same for other languages.
//!
//! @relation(ARCH-008, ARCH-009, SAF-009, scope=file)

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use prost::Message;
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;
use zeromq::util::PeerIdentity;
use zeromq::{DealerSocket, Socket, SocketOptions, SocketRecv, SocketSend};

use crate::protocol::{self as pb, to_driver::Body as Request, to_service::Body as Answer};
use crate::setup::{Class, Connection, Simulation};

/// Address of the service, for the driver.
pub const ENDPOINT: &str = "DENLAB_DRIVER_ENDPOINT";
/// Secret by which the service recognises the driver, used as ZeroMQ identity.
pub const TOKEN: &str = "DENLAB_DRIVER_TOKEN";
/// [`Config`] as JSON.
pub const CONFIG: &str = "DENLAB_DRIVER_CONFIG";

/// Exit code of a driver that the service has rejected.
pub const EXIT_REJECTED: u8 = 3;

/// Time until the service has answered the greeting.
const WELCOME_TIMEOUT: Duration = Duration::from_secs(10);
/// After that, the driver starts its switch-off function instead of waiting
/// any longer for its instrument.
const OFF_TIMEOUT: Duration = Duration::from_millis(500);
/// The switch-off function is the last resort, so it tries again for this time.
const RETRY: Duration = Duration::from_secs(2);

/// What a driver needs to know about its instrument.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Config {
    pub name: String,
    pub class: Class,
    /// Folder for files of the driver.
    pub state_dir: PathBuf,
    pub simulation: Simulation,
    /// Where the instrument is connected. Empty if the setup does not say it.
    #[serde(default)]
    pub connection: Option<Connection>,
}

/// Set values that are checked together.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Values {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ampere: Option<f64>,
}

/// Why a driver could not carry out a request.
#[derive(Debug)]
pub enum Failure {
    /// The instrument answers, but the request was not carried out.
    Refused(String),
    /// The instrument does not answer any more.
    Lost(String),
}

type Outcome<T> = Result<T, Failure>;

/// Driver for a power supply with one output.
///
/// @relation(INS-001, scope=class)
pub trait PowerSupply: Sized + Send + 'static {
    /// Resolution of the set values in volts and amperes. Values read back may
    /// differ by half of it.
    const RESOLUTION: (f64, f64);
    /// Whether `check` is implemented. That is recommended (INS-013).
    const CHECKS_VALUES: bool = false;

    /// Says why the instrument would not accept set values. This works without
    /// the instrument, so it has no access to one.
    fn check(_config: &Config, _values: Values) -> Result<(), String> {
        Ok(())
    }

    /// Opens the connection. This must not change anything on the instrument.
    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)>;
    fn read(&mut self) -> Outcome<pb::PowerSupplyState>;
    fn set(&mut self, volt: Option<f64>, ampere: Option<f64>) -> Outcome<()>;
    fn set_protection(
        &mut self,
        volt: Option<f64>,
        ampere: Option<f64>,
        watt: Option<f64>,
    ) -> Outcome<()>;
    fn switch(&mut self, on: bool) -> Outcome<()>;
    fn release(&mut self) -> Outcome<()>;
    /// Resistance at the output from now on, only for simulated instruments.
    fn simulate(&mut self, _load_ohm: Option<f64>) -> Outcome<()> {
        Err(Failure::Refused("the instrument is not simulated".into()))
    }
}

/// Driver for an oscilloscope. It has no output that could be switched off.
///
/// @relation(INS-025, scope=class)
pub trait Oscilloscope: Sized + Send + 'static {
    /// Opens the connection.
    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)>;
    /// Only succeeds if the instrument still answers.
    fn read(&mut self) -> Outcome<()>;
    /// Refuses settings that the instrument does not have.
    fn capture(&mut self, settings: &pb::Capture) -> Outcome<pb::Waveforms>;
}

/// What the program of a driver needs, for every class of instruments.
trait Device: Sized + Send + 'static {
    const CHECKS_VALUES: bool = false;
    /// The driver has to switch off by itself when the service is gone.
    const HAS_OUTPUT: bool;

    fn check(_config: &Config, _values: Values) -> Result<(), String> {
        Ok(())
    }
    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)>;
    fn carry_out(&mut self, request: Request) -> Outcome<Answer>;
    /// The switch-off function, with a connection of its own.
    fn switch_off(config: &Config) -> Outcome<()>;
}

struct Supply<T>(T);

impl<T: PowerSupply> Device for Supply<T> {
    const CHECKS_VALUES: bool = T::CHECKS_VALUES;
    const HAS_OUTPUT: bool = true;

    fn check(config: &Config, values: Values) -> Result<(), String> {
        T::check(config, values)
    }

    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)> {
        T::connect(config).map(|(device, info)| (Self(device), info))
    }

    fn carry_out(&mut self, request: Request) -> Outcome<Answer> {
        carry_out(&mut self.0, request).map(Answer::PowerSupply)
    }

    fn switch_off(config: &Config) -> Outcome<()> {
        let (mut device, _) = T::connect(config)?;
        device.switch(false)?;
        match device.read()?.output_on {
            true => Err(Failure::Refused("the output is still on".into())),
            false => Ok(()),
        }
    }
}

struct Scope<T>(T);

impl<T: Oscilloscope> Device for Scope<T> {
    const HAS_OUTPUT: bool = false;

    fn connect(config: &Config) -> Outcome<(Self, pb::Connected)> {
        T::connect(config).map(|(device, info)| (Self(device), info))
    }

    fn carry_out(&mut self, request: Request) -> Outcome<Answer> {
        match request {
            Request::Read(_) => self.0.read()?,
            Request::Capture(settings) => {
                return self.0.capture(&settings).map(Answer::Waveforms);
            }
            Request::Stop(_) => {}
            _ => return Err(Failure::Refused("an oscilloscope cannot do that".into())),
        }
        Ok(Answer::Oscilloscope(pb::OscilloscopeState {}))
    }

    fn switch_off(_config: &Config) -> Outcome<()> {
        Ok(())
    }
}

/// Compares set values with the ones read back from the instrument.
///
/// @relation(INS-016, scope=function)
fn compare<T: PowerSupply>(
    state: &pb::PowerSupplyState,
    volt: Option<f64>,
    ampere: Option<f64>,
) -> Outcome<()> {
    for (wanted, actual, resolution, unit) in [
        (volt, state.set_volt, T::RESOLUTION.0, "V"),
        (ampere, state.set_ampere, T::RESOLUTION.1, "A"),
    ] {
        let Some(wanted) = wanted else { continue };
        // Instruments often calculate with 32 bit, so a little more than half.
        if (wanted - actual).abs() > resolution * 0.51 {
            return Err(Failure::Refused(format!(
                "the instrument is set to {actual} {unit} instead of {wanted} {unit}"
            )));
        }
    }
    Ok(())
}

fn carry_out<T: PowerSupply>(device: &mut T, request: Request) -> Outcome<pb::PowerSupplyState> {
    match request {
        Request::Read(_) => {}
        Request::Set(set) => {
            device.set(set.volt, set.ampere)?;
            let state = device.read()?;
            compare::<T>(&state, set.volt, set.ampere)?;
            return Ok(state);
        }
        // @relation(SAF-003, INS-016, scope=line)
        Request::SwitchOn(on) => {
            device.set_protection(on.ovp_volt, on.ocp_ampere, on.opp_watt)?;
            compare::<T>(&device.read()?, Some(on.set_volt), Some(on.set_ampere))?;
            device.switch(true)?;
        }
        Request::SwitchOff(_) => device.switch(false)?,
        Request::Release(_) | Request::Stop(_) => device.release()?,
        Request::Simulate(simulate) => device.simulate(simulate.load_ohm)?,
        _ => return Err(Failure::Refused("unknown request".into())),
    }
    device.read()
}

/// What the thread of the instrument has to do.
enum Job {
    Request(u64, Request),
    /// The driver itself waits for this one.
    Internal(Request, oneshot::Sender<bool>),
}

#[derive(Default)]
struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    added: Condvar,
}

impl Queue {
    fn next(&self) -> Job {
        let mut jobs = self.jobs.lock().unwrap();
        loop {
            match jobs.pop_front() {
                Some(job) => return job,
                None => jobs = self.added.wait(jobs).unwrap(),
            }
        }
    }

    /// Adds a job. Switching off goes before everything that still waits, and
    /// returns the numbers of the requests that it replaces.
    fn add(&self, job: Job) -> Vec<u64> {
        let mut jobs = self.jobs.lock().unwrap();
        let mut replaced = Vec::new();
        if let Job::Request(_, Request::SwitchOff(_)) | Job::Internal(Request::SwitchOff(_), _) =
            job
        {
            // What a simulation is connected to has nothing to do with the output.
            let stays = |job: &Job| matches!(job, Job::Request(_, Request::Simulate(_)));
            let (stay, go): (Vec<Job>, Vec<Job>) = jobs.drain(..).partition(stays);
            jobs.extend(stay);
            replaced.extend(go.into_iter().filter_map(|job| match job {
                Job::Request(id, _) => Some(id),
                Job::Internal(..) => None,
            }));
        }
        jobs.push_back(job);
        self.added.notify_one();
        replaced
    }
}

/// Clock of the service, derived from the time in its messages (ARCH-011).
///
/// A message is always late, sometimes more than the one before. So the message
/// that says the latest time is the most exact one. Otherwise the clock would
/// jump back, and a new state would look older than the one before.
struct Clock {
    started: Instant,
    /// Own time of the most exact message, and by how much the service is ahead.
    best: Mutex<(i64, i64)>,
}

/// By this part of the time, a message loses exactness. It is more than two
/// clocks can differ, and still the clock never goes back.
const DRIFT: i64 = 1000;

impl Clock {
    fn set(&self, service_time_ns: u64) {
        let mut best = self.best.lock().unwrap();
        let own = self.started.elapsed().as_nanos() as i64;
        let service = service_time_ns as i64;
        if service > Self::at(*best, own) {
            *best = (own, service - own);
        }
    }
    fn at((set, offset): (i64, i64), own: i64) -> i64 {
        own + offset - (own - set) / DRIFT
    }
    fn now(&self) -> u64 {
        let best = self.best.lock().unwrap();
        Self::at(*best, self.started.elapsed().as_nanos() as i64) as u64
    }
}

fn failed(failure: Failure) -> Answer {
    let (reason, connection_lost) = match failure {
        Failure::Refused(reason) => (reason, false),
        Failure::Lost(reason) => (reason, true),
    };
    Answer::Failed(pb::Failed {
        reason,
        connection_lost,
    })
}

/// What the service has told this driver about its instrument.
pub fn config() -> Result<Config, String> {
    std::env::var(CONFIG)
        .map_err(|_| format!("{CONFIG} is not set. The service starts the drivers."))
        .and_then(|json| serde_json::from_str(&json).map_err(|e| e.to_string()))
}

/// Runs a driver as a program: `run` connects to the service, `switch-off` is
/// the switch-off function, which needs neither the service nor the driver, and
/// `check` checks set values without the instrument.
///
/// @relation(SAF-010, scope=function)
pub fn main<T: PowerSupply>(class: Class, mode: &str) -> ExitCode {
    program::<Supply<T>>(class, mode)
}

/// Like [`main`], for an oscilloscope.
pub fn oscilloscope<T: Oscilloscope>(mode: &str) -> ExitCode {
    program::<Scope<T>>(Class::Oscilloscope, mode)
}

fn program<T: Device>(class: Class, mode: &str) -> ExitCode {
    let config = match config() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    if mode == "check" {
        return check_all::<T>(&config);
    }
    if mode == "switch-off" {
        let started = Instant::now();
        loop {
            match T::switch_off(&config) {
                Ok(()) => return ExitCode::SUCCESS,
                Err(_) if started.elapsed() < RETRY => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(Failure::Refused(reason) | Failure::Lost(reason)) => {
                    eprintln!("{}: switching off failed: {reason}", config.name);
                    return ExitCode::FAILURE;
                }
            }
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the runtime starts");
    match runtime.block_on(run::<T>(class, config.clone())) {
        Ok(code) => {
            // Without waiting for an instrument that hangs.
            runtime.shutdown_background();
            code
        }
        Err(error) => {
            eprintln!("{}: {error}", config.name);
            ExitCode::FAILURE
        }
    }
}

/// Reads a list of set values and writes for each why it is not valid, or null.
///
/// @relation(INS-013, scope=function)
fn check_all<T: Device>(config: &Config) -> ExitCode {
    let values: Vec<Values> = match serde_json::from_reader(std::io::stdin()) {
        Ok(values) if T::CHECKS_VALUES => values,
        Ok(_) => return ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{}: {error}", config.name);
            return ExitCode::FAILURE;
        }
    };
    let reasons: Vec<_> = values
        .into_iter()
        .map(|values| T::check(config, values).err())
        .collect();
    println!("{}", serde_json::json!(reasons));
    ExitCode::SUCCESS
}

async fn run<T: Device>(
    class: Class,
    config: Config,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let mut options = SocketOptions::default();
    options.peer_identity(PeerIdentity::try_from(std::env::var(TOKEN)?.into_bytes())?);
    let mut socket = DealerSocket::with_options(options);
    socket.connect(&std::env::var(ENDPOINT)?).await?;
    let hello = pb::ToService {
        reply_to: 0,
        service_time_ns: 0,
        body: Some(Answer::Hello(pb::Hello {
            protocol_version: pb::VERSION,
            instrument_class: class.to_string(),
            checks_values: T::CHECKS_VALUES,
        })),
    };
    socket.send(hello.encode_to_vec().into()).await?;
    let (mut sender, mut receiver) = socket.split();

    let clock = Arc::new(Clock {
        started: Instant::now(),
        best: Mutex::default(),
    });
    let queue = Arc::new(Queue::default());
    let connected = Arc::new(AtomicBool::new(false));
    let (answers, mut answered) = mpsc::unbounded_channel::<pb::ToService>();
    let answer = {
        let clock = clock.clone();
        move |reply_to, body| {
            // An error only means that the driver is ending.
            let _ = answers.send(pb::ToService {
                reply_to,
                service_time_ns: clock.now(),
                body: Some(body),
            });
        }
    };
    tokio::spawn(async move {
        while let Some(message) = answered.recv().await {
            if sender.send(message.encode_to_vec().into()).await.is_err() {
                break;
            }
        }
    });

    let mut limit = WELCOME_TIMEOUT;
    let mut last_message = Instant::now();
    loop {
        // Everything except the sign of life waits in the thread of the
        // instrument, so an instrument that hangs does not delay this.
        let remaining = limit.saturating_sub(last_message.elapsed());
        let frames = match timeout(remaining, receiver.recv()).await {
            Ok(Ok(frames)) => frames,
            // A connection that was reset, as on Windows when the service is
            // gone. The time without a sign of life counts all the same.
            Ok(Err(_)) if last_message.elapsed() < limit => {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
            Ok(Err(_)) | Err(_) => {
                eprintln!("{}: the service does not respond", config.name);
                if T::HAS_OUTPUT && connected.load(Ordering::Acquire) {
                    switch_off_alone(&queue).await?;
                }
                return Ok(ExitCode::FAILURE);
            }
        };
        let Some(message) = frames
            .get(0)
            .and_then(|frame| pb::ToDriver::decode(&frame[..]).ok())
        else {
            continue;
        };
        last_message = Instant::now();
        clock.set(message.service_time_ns);
        match message.body {
            Some(Request::Welcome(welcome)) => {
                limit = Duration::from_millis(welcome.heartbeat_timeout_ms.into());
                let (queue, config) = (queue.clone(), config.clone());
                let (answer, connected) = (answer.clone(), connected.clone());
                std::thread::spawn(move || {
                    let mut device = match T::connect(&config) {
                        Ok((device, info)) => {
                            connected.store(true, Ordering::Release);
                            answer(message.id, Answer::Connected(info));
                            device
                        }
                        Err(failure) => return answer(message.id, failed(failure)),
                    };
                    loop {
                        match queue.next() {
                            Job::Request(id, request) => {
                                let result = device.carry_out(request);
                                answer(id, result.unwrap_or_else(failed));
                            }
                            Job::Internal(request, done) => {
                                let _ = done.send(device.carry_out(request).is_ok());
                            }
                        }
                    }
                });
            }
            Some(Request::Reject(reject)) => {
                eprintln!("{}: {}", config.name, reject.reason);
                return Ok(ExitCode::from(EXIT_REJECTED));
            }
            Some(Request::Stop(stop)) => {
                internal(&queue, Request::Stop(stop)).await;
                return Ok(ExitCode::SUCCESS);
            }
            Some(Request::Heartbeat(_)) | None => {}
            Some(request) => {
                for id in queue.add(Job::Request(message.id, request)) {
                    let reason = "replaced by switching off".to_string();
                    answer(id, failed(Failure::Refused(reason)));
                }
            }
        }
    }
}

async fn internal(queue: &Queue, request: Request) -> bool {
    let (done, wait) = oneshot::channel();
    queue.add(Job::Internal(request, done));
    matches!(timeout(OFF_TIMEOUT, wait).await, Ok(Ok(true)))
}

/// The service is gone (SAF-009).
async fn switch_off_alone(queue: &Queue) -> std::io::Result<()> {
    if internal(queue, Request::SwitchOff(pb::SwitchOff {})).await {
        internal(queue, Request::Stop(pb::Stop {})).await;
        return Ok(());
    }
    // This process still holds the connection, so it ends without waiting for
    // the function.
    let mut arguments: Vec<_> = std::env::args_os().skip(1).collect();
    arguments.pop();
    std::process::Command::new(std::env::current_exe()?)
        .args(arguments)
        .arg("switch-off")
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// @relation(ARCH-011, scope=function)
    #[test]
    fn clock_does_not_go_back_after_a_late_message() {
        let clock = Clock {
            started: Instant::now(),
            best: Mutex::default(),
        };
        const SENT: u64 = 1_800_000_000_000_000_000;
        clock.set(SENT);
        let before = clock.now();
        // It was sent 50 ms ago.
        clock.set(SENT - 50_000_000);
        assert!(clock.now() >= before);
        clock.set(SENT + 50_000_000);
        assert!(clock.now() >= SENT + 50_000_000);
    }
}
