//! Trial: ZeroMQ and Protobuf between a service in Rust and drivers in Python.
//!
//! `driver-protocol-trial ipc|tcp` starts mock drivers, measures and checks how
//! service and drivers behave after errors. It prints a Markdown table and ends
//! with an error if a check fails.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use prost::Message;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout, timeout_at};
use zeromq::{RouterSendHalf, RouterSocket, Socket, SocketRecv, SocketSend, ZmqMessage};

pub mod pb {
    include!(concat!(env!("OUT_DIR"), "/denlab.driver.v1.rs"));
}
use pb::{to_driver::Body as Command_, to_service::Body as Answer};

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;

const PROTOCOL_VERSION: u32 = 1;
const HEARTBEAT: Duration = Duration::from_millis(50);
const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(250);
const REPLY_TIMEOUT: Duration = Duration::from_millis(250);
/// A driver that stops reading fills its queue. Sending must not wait for it.
const SEND_TIMEOUT: Duration = Duration::from_millis(50);
/// OPS-007: at least 5 measurements per second.
const MEASURING_LIMIT: Duration = Duration::from_millis(200);
/// SAF-012: time until the outputs of a driver are off. A driver that has not
/// confirmed by then counts as not responding.
const OFF_LIMIT: Duration = Duration::from_millis(200);
/// SAF-012: the same for a driver that does not respond.
const OFF_LIMIT_SILENT: Duration = Duration::from_millis(500);
/// Received messages waiting for the service. Drivers have to wait beyond that.
const RECEIVE_QUEUE: usize = 1024;
const START_TIMEOUT: Duration = Duration::from_secs(30);

struct Received {
    driver: Vec<u8>,
    message: pb::ToService,
    raw_bytes: usize,
}

/// A driver that the service has started on its own computer.
struct LocalDriver {
    name: String,
    process: Child,
    /// Runs the switch-off function of the driver (SAF-010).
    switch_off: Command,
}

struct Service {
    endpoint: String,
    sender: RouterSendHalf,
    received: mpsc::Receiver<Received>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    started: Instant,
    next_id: AtomicU64,
}

impl Drop for Service {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

/// Sends to one driver without waiting in the library: while `send` waits for a
/// full queue, it holds a lock that other drivers may need too. So it is only
/// polled once and tried again later. A cancelled `send` has sent nothing.
async fn send(mut sender: RouterSendHalf, driver: String, message: pb::ToDriver) -> Result<()> {
    let mut frames = ZmqMessage::from(driver.into_bytes());
    frames.push_back(message.encode_to_vec().into());
    let deadline = Instant::now() + SEND_TIMEOUT;
    loop {
        tokio::select! {
            biased;
            result = sender.send(frames.clone()) => return Ok(result?),
            _ = std::future::ready(()) => {}
        }
        if Instant::now() > deadline {
            return Err("driver does not read its messages".into());
        }
        sleep(Duration::from_millis(1)).await;
    }
}

impl Service {
    async fn bind(endpoint: &str) -> Result<Self> {
        let mut socket = RouterSocket::new();
        let endpoint = socket.bind(endpoint).await?.to_string();
        let (sender, mut receiver) = socket.split();
        let (forward, received) = mpsc::channel(RECEIVE_QUEUE);
        let reader = tokio::spawn(async move {
            loop {
                let frames = match receiver.recv().await {
                    Ok(frames) => frames.into_vec(),
                    // The end of a driver is not an error here, so this one stays.
                    Err(error) => {
                        eprintln!("receiver ended: {error}");
                        break;
                    }
                };
                let Some(message) = frames
                    .get(1)
                    .and_then(|f| pb::ToService::decode(&f[..]).ok())
                else {
                    continue;
                };
                let received = Received {
                    driver: frames[0].to_vec(),
                    message,
                    raw_bytes: frames.get(2).map_or(0, |f| f.len()),
                };
                if forward.send(received).await.is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            endpoint,
            sender,
            received,
            tasks: vec![reader],
            started: Instant::now(),
            next_id: AtomicU64::new(1),
        })
    }

    fn message(&self, body: Command_) -> pb::ToDriver {
        pb::ToDriver {
            id: self.next_id.fetch_add(1, Ordering::Relaxed),
            service_time_ns: self.started.elapsed().as_nanos() as u64,
            body: Some(body),
        }
    }

    async fn send(&self, driver: &str, body: Command_) -> Result<u64> {
        let message = self.message(body);
        let id = message.id;
        send(self.sender.clone(), driver.into(), message).await?;
        Ok(id)
    }

    /// Waits for the greeting of a driver and answers it.
    async fn accept(&mut self) -> Result<std::result::Result<String, String>> {
        let hello = timeout(START_TIMEOUT, self.received.recv())
            .await
            .map_err(|_| "driver did not connect")?
            .ok_or("receiver ended")?;
        let driver = String::from_utf8(hello.driver)?;
        let Some(Answer::Hello(hello)) = hello.message.body else {
            return Err("first message is not a greeting".into());
        };
        if hello.protocol_version != PROTOCOL_VERSION {
            let reason = format!(
                "service has protocol version {PROTOCOL_VERSION}, driver has {}",
                hello.protocol_version
            );
            let body = Command_::Reject(pb::Reject {
                reason: reason.clone(),
            });
            self.send(&driver, body).await?;
            return Ok(Err(reason));
        }
        let heartbeat_timeout_ms = HEARTBEAT_TIMEOUT.as_millis() as u32;
        self.send(
            &driver,
            Command_::Welcome(pb::Welcome {
                heartbeat_timeout_ms,
            }),
        )
        .await?;

        let (sender, started, name) = (self.sender.clone(), self.started, driver.clone());
        self.tasks.push(tokio::spawn(async move {
            loop {
                let message = pb::ToDriver {
                    id: 0,
                    service_time_ns: started.elapsed().as_nanos() as u64,
                    body: Some(Command_::Heartbeat(pb::Heartbeat {})),
                };
                if send(sender.clone(), name.clone(), message).await.is_err() {
                    break;
                }
                sleep(HEARTBEAT).await;
            }
        }));
        Ok(Ok(driver))
    }

    /// Next answer to the request `id`. Answers to other requests are dropped:
    /// the trial has only one request at a time.
    async fn answer(&mut self, id: u64, limit: Duration) -> Result<Received> {
        timeout(limit, async {
            loop {
                match self.received.recv().await {
                    Some(received) if received.message.reply_to == id => return Ok(received),
                    Some(_) => {}
                    None => return Err("receiver ended".into()),
                }
            }
        })
        .await
        .map_err(|_| "no answer in time")?
    }

    async fn request(&mut self, driver: &str, body: Command_) -> Result<Received> {
        let id = self.send(driver, body).await?;
        self.answer(id, REPLY_TIMEOUT).await
    }

    /// "All Outputs Off" for the drivers on this computer (SAF-012). Ends every
    /// driver that does not confirm in time and starts its switch-off function
    /// (SAF-010). Returns the names of these drivers.
    async fn all_outputs_off(&mut self, drivers: &mut [LocalDriver]) -> Result<Vec<String>> {
        let deadline = tokio::time::Instant::now() + OFF_LIMIT;
        let mut waiting = HashMap::new();
        let mut sending = JoinSet::new();
        for driver in drivers.iter() {
            let message = self.message(switch_off());
            waiting.insert(message.id, driver.name.clone());
            // A driver whose queue is full does not confirm, so no error is lost.
            sending.spawn(send(self.sender.clone(), driver.name.clone(), message));
        }
        while !waiting.is_empty() {
            match timeout_at(deadline, self.received.recv()).await {
                Ok(Some(received)) => {
                    if matches!(received.message.body, Some(Answer::Done(_))) {
                        waiting.remove(&received.message.reply_to);
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }

        let silent: Vec<String> = waiting.into_values().collect();
        let mut running = Vec::new();
        for driver in drivers.iter_mut().filter(|d| silent.contains(&d.name)) {
            driver.process.kill().await?;
            running.push(driver.switch_off.spawn()?);
        }
        for mut process in running {
            if !process.wait().await?.success() {
                return Err("switch-off function failed".into());
            }
        }
        Ok(silent)
    }
}

struct Trial {
    transport: String,
    directory: PathBuf,
    python: String,
    script: PathBuf,
    count: u32,
    rows: Vec<(String, String, bool)>,
}

impl Trial {
    fn report(&mut self, name: &str, value: String, passed: bool) {
        eprintln!("{} {name}: {value}", if passed { "ok  " } else { "FAIL" });
        self.rows.push((name.into(), value, passed));
    }

    async fn service(&mut self) -> Result<Service> {
        self.count += 1;
        let endpoint = match self.transport.as_str() {
            "ipc" => format!(
                "ipc://{}",
                self.directory
                    .join(format!("{}.sock", self.count))
                    .display()
            ),
            _ => "tcp://127.0.0.1:0".into(),
        };
        Service::bind(&endpoint).await
    }

    fn instrument(&self, name: &str) -> PathBuf {
        self.directory.join(format!("{}-{name}.state", self.count))
    }

    fn driver(&self, service: &Service, name: &str, arguments: &[&str]) -> Result<Child> {
        Ok(Command::new(&self.python)
            .arg(&self.script)
            .args([
                "--endpoint",
                &service.endpoint,
                "--name",
                name,
                "--instrument",
            ])
            .arg(self.instrument(name))
            .args(arguments)
            .stderr(if arguments.is_empty() {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .kill_on_drop(true)
            .spawn()?)
    }

    /// Starts a driver, waits for its greeting and switches its output on.
    async fn driver_on(&self, service: &mut Service, name: &str) -> Result<LocalDriver> {
        let process = self.driver(service, name, &[])?;
        service.accept().await??;
        service.request(name, switch_on()).await?;
        let mut switch_off = Command::new(&self.python);
        switch_off
            .arg(&self.script)
            .args(["--switch-off", "--instrument"])
            .arg(self.instrument(name));
        Ok(LocalDriver {
            name: name.into(),
            process,
            switch_off,
        })
    }
}

fn is_on(instrument: &Path) -> bool {
    std::fs::read_to_string(instrument).is_ok_and(|state| state == "on")
}

/// Time until the output of the instrument is off.
async fn time_until_off(instrument: &Path, since: Instant) -> Result<Duration> {
    while is_on(instrument) {
        if since.elapsed() > Duration::from_secs(10) {
            return Err("output is still on after 10 s".into());
        }
        sleep(Duration::from_millis(1)).await;
    }
    Ok(since.elapsed())
}

fn switch_on() -> Command_ {
    Command_::SetOutput(pb::SetOutput {
        on: true,
        volt: 12.0,
    })
}

fn switch_off() -> Command_ {
    Command_::SetOutput(pb::SetOutput {
        on: false,
        volt: 0.0,
    })
}

fn percentile(sorted: &[Duration], percent: usize) -> Duration {
    sorted[(sorted.len() * percent / 100).min(sorted.len() - 1)]
}

fn ms(duration: Duration) -> String {
    format!("{:.0} ms", duration.as_secs_f64() * 1e3)
}

async fn version_mismatch(trial: &mut Trial) -> Result<()> {
    let mut service = trial.service().await?;
    let mut driver = trial.driver(&service, "future", &["--protocol-version", "99"])?;
    let answer = service.accept().await?;
    let status = timeout(START_TIMEOUT, driver.wait()).await??;
    let passed = answer.is_err() && status.code() == Some(3);
    trial.report(
        "Other protocol version",
        answer.err().unwrap_or("accepted".into()),
        passed,
    );
    Ok(())
}

async fn performance(trial: &mut Trial) -> Result<()> {
    let mut service = trial.service().await?;
    let mut child = trial.driver(&service, "mock", &[])?;
    let driver = service.accept().await??;

    let mut times = Vec::new();
    for _ in 0..10_000 {
        let start = Instant::now();
        service
            .request(&driver, Command_::ReadMeasurement(pb::ReadMeasurement {}))
            .await?;
        times.push(start.elapsed());
    }
    times.sort();
    let slowest = times[times.len() - 1];
    let value = format!(
        "{:.0} µs median, {:.0} µs 99 %, {:.1} ms maximum",
        percentile(&times, 50).as_secs_f64() * 1e6,
        percentile(&times, 99).as_secs_f64() * 1e6,
        slowest.as_secs_f64() * 1e3
    );
    trial.report(
        "Read a measurement (10,000 times)",
        value,
        slowest <= MEASURING_LIMIT,
    );

    let (chunks, chunk_bytes) = (500, 1 << 20);
    let start = Instant::now();
    let id = service
        .send(
            &driver,
            Command_::StreamRaw(pb::StreamRaw {
                chunks,
                chunk_bytes,
            }),
        )
        .await?;
    let mut bytes = 0;
    let mut in_order = true;
    for expected in 0..chunks {
        let received = service.answer(id, Duration::from_secs(10)).await?;
        bytes += received.raw_bytes;
        in_order &=
            matches!(received.message.body, Some(Answer::RawChunk(c)) if c.index == expected);
    }
    let rate = bytes as f64 / start.elapsed().as_secs_f64() / 1e6;
    let complete = bytes == (chunks * chunk_bytes) as usize && in_order;
    trial.report(
        "Raw data (500 messages of 1 MiB)",
        format!("{rate:.0} MB/s"),
        complete,
    );

    let mut times = Vec::new();
    for _ in 0..200 {
        service.request(&driver, switch_on()).await?;
        let start = Instant::now();
        service.request(&driver, switch_off()).await?;
        times.push(start.elapsed());
    }
    times.sort();
    let slowest = times[times.len() - 1];
    let off = !is_on(&trial.instrument("mock"));
    let value = format!(
        "{:.1} ms median, {:.1} ms maximum",
        percentile(&times, 50).as_secs_f64() * 1e3,
        slowest.as_secs_f64() * 1e3
    );
    trial.report("Switch off (200 times)", value, off && slowest <= OFF_LIMIT);
    child.kill().await?;
    Ok(())
}

async fn off_behind_raw_data(trial: &mut Trial) -> Result<()> {
    let mut service = trial.service().await?;
    let mut drivers = [trial.driver_on(&mut service, "mock").await?];
    let instrument = trial.instrument("mock");
    let was_on = is_on(&instrument);
    let stream = Command_::StreamRaw(pb::StreamRaw {
        chunks: 500,
        chunk_bytes: 1 << 20,
    });
    service.send("mock", stream).await?;

    let start = Instant::now();
    let silent = service.all_outputs_off(&mut drivers).await?;
    let off = time_until_off(&instrument, start).await?;
    let (how, limit) = if silent.is_empty() {
        ("by the driver", OFF_LIMIT)
    } else {
        ("by the switch-off function", OFF_LIMIT_SILENT)
    };
    trial.report(
        "Switch off behind 500 MiB of raw data",
        format!("off after {} {how}", ms(off)),
        was_on && off <= limit,
    );
    Ok(())
}

async fn crash(trial: &mut Trial) -> Result<()> {
    let mut service = trial.service().await?;
    let mut first = trial.driver(&service, "first", &[])?;
    service.accept().await??;
    let _second = trial.driver(&service, "second", &[])?;
    service.accept().await??;
    first.kill().await?;
    let mut answers = 0;
    for _ in 0..100 {
        let read = Command_::ReadMeasurement(pb::ReadMeasurement {});
        answers += service.request("second", read).await.is_ok() as u32;
    }
    // A restarted driver with the same name must be able to connect again.
    let _again = trial.driver(&service, "first", &[])?;
    service.accept().await??;
    let restarted = service
        .request("first", Command_::ReadMeasurement(pb::ReadMeasurement {}))
        .await
        .is_ok();
    let value = format!("other driver answers {answers} of 100, restart works: {restarted}");
    trial.report("Driver crashes", value, answers == 100 && restarted);
    Ok(())
}

/// "All Outputs Off" with three drivers: one works, one hangs, and one hangs
/// with a full queue, so that the service cannot even send to it.
async fn hang(trial: &mut Trial) -> Result<()> {
    let mut service = trial.service().await?;
    let mut drivers = Vec::new();
    for name in ["working", "hanging", "full"] {
        drivers.push(trial.driver_on(&mut service, name).await?);
    }
    for name in ["hanging", "full"] {
        service.send(name, Command_::Hang(pb::Hang {})).await?;
    }
    let filler = Command_::Reject(pb::Reject {
        reason: "x".repeat(1 << 10),
    });
    // The library keeps up to 100,000 messages for each driver.
    let mut full = false;
    for _ in 0..200_000 {
        if service.send("full", filler.clone()).await.is_err() {
            full = true;
            break;
        }
    }
    let instruments: Vec<_> = drivers.iter().map(|d| trial.instrument(&d.name)).collect();
    let were_on = instruments.iter().all(|i| is_on(i));

    let start = Instant::now();
    let mut watching = Vec::new();
    for instrument in instruments {
        watching.push(tokio::spawn(async move {
            time_until_off(&instrument, start).await
        }));
    }
    let mut silent = service.all_outputs_off(&mut drivers).await?;
    let mut off = Vec::new();
    for watch in watching {
        off.push(watch.await??);
    }
    silent.sort();
    let (working, hanging) = (off[0], off[1].max(off[2]));
    let value = format!(
        "working driver off after {}, hanging ones after {}, of which {} waiting for an answer; queue full: {full}",
        ms(working),
        ms(hanging),
        ms(OFF_LIMIT)
    );
    trial.report(
        "All off, 2 of 3 drivers hang",
        value,
        were_on
            && full
            && silent == ["full", "hanging"]
            && working <= OFF_LIMIT
            && hanging <= OFF_LIMIT_SILENT,
    );
    Ok(())
}

async fn service_lost(trial: &mut Trial) -> Result<()> {
    let mut service = trial.service().await?;
    let mut child = trial.driver(&service, "mock", &[])?;
    let driver = service.accept().await??;
    service.request(&driver, switch_on()).await?;
    let instrument = trial.instrument("mock");
    // Longer than the timeout: the signs of life alone keep the output on.
    sleep(HEARTBEAT_TIMEOUT * 4).await;
    let was_on = is_on(&instrument);

    let start = Instant::now();
    drop(service);
    let off = time_until_off(&instrument, start).await?;
    let status = timeout(START_TIMEOUT, child.wait()).await??;
    let value = format!("off after {}, timeout {}", ms(off), ms(HEARTBEAT_TIMEOUT));
    trial.report(
        "Service is gone",
        value,
        was_on && status.success() && off <= OFF_LIMIT_SILENT,
    );
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let transport = std::env::args().nth(1).unwrap_or_default();
    if transport != "ipc" && transport != "tcp" {
        return Err("Usage: driver-protocol-trial ipc|tcp".into());
    }
    // The simulated instruments are files. Right after compiling, Linux can stop
    // for a second to write to the disk, and the drivers would answer too late.
    // So the files are only in memory there.
    let memory = std::path::Path::new("/dev/shm");
    let parent = match cfg!(target_os = "linux") && memory.is_dir() {
        true => memory.to_path_buf(),
        false => std::env::temp_dir(),
    };
    let directory = parent.join(format!("denlab-{}", std::process::id()));
    std::fs::create_dir_all(&directory)?;
    let mut trial = Trial {
        transport: transport.clone(),
        directory: directory.clone(),
        python: std::env::var("PYTHON").unwrap_or("python3".into()),
        script: Path::new(env!("CARGO_MANIFEST_DIR")).join("driver/mock_driver.py"),
        count: 0,
        rows: Vec::new(),
    };

    macro_rules! run {
        ($($scenario:ident),*) => {$(
            if let Err(error) = $scenario(&mut trial).await {
                trial.report(stringify!($scenario), format!("aborted: {error}"), false);
            }
        )*};
    }
    run!(
        version_mismatch,
        performance,
        off_behind_raw_data,
        crash,
        hang,
        service_lost
    );
    std::fs::remove_dir_all(&directory).ok();

    println!(
        "### {} {}, {transport}\n",
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!("| Check | Result | Passed |\n| --- | --- | --- |");
    for (name, value, passed) in &trial.rows {
        println!(
            "| {name} | {value} | {} |",
            if *passed { "yes" } else { "**no**" }
        );
    }
    println!();
    if trial.rows.iter().all(|(_, _, passed)| *passed) {
        Ok(())
    } else {
        Err("at least one check failed".into())
    }
}
