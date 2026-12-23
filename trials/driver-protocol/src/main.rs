//! Trial: ZeroMQ and Protobuf between a service in Rust and drivers in Python.
//!
//! `driver-protocol-trial ipc|tcp` starts mock drivers, measures and checks how
//! service and drivers behave after errors. It prints a Markdown table and ends
//! with an error if a check fails.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use prost::Message;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, Mutex};
use tokio::time::{sleep, timeout};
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
const START_TIMEOUT: Duration = Duration::from_secs(30);

struct Received {
    driver: Vec<u8>,
    message: pb::ToService,
    raw_bytes: usize,
}

struct Service {
    endpoint: String,
    sender: Arc<Mutex<RouterSendHalf>>,
    received: mpsc::UnboundedReceiver<Received>,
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

async fn send(sender: &Mutex<RouterSendHalf>, driver: &[u8], message: pb::ToDriver) -> Result<()> {
    let mut frames = ZmqMessage::from(driver.to_vec());
    frames.push_back(message.encode_to_vec().into());
    Ok(sender.lock().await.send(frames).await?)
}

impl Service {
    async fn bind(endpoint: &str) -> Result<Self> {
        let mut socket = RouterSocket::new();
        let endpoint = socket.bind(endpoint).await?.to_string();
        let (sender, mut receiver) = socket.split();
        let (forward, received) = mpsc::unbounded_channel();
        let reader = tokio::spawn(async move {
            loop {
                let frames = match receiver.recv().await {
                    Ok(frames) => frames.into_vec(),
                    // A driver that ends abruptly is reported as an error here.
                    Err(_) => continue,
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
                if forward.send(received).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            endpoint,
            sender: Arc::new(Mutex::new(sender)),
            received,
            tasks: vec![reader],
            started: Instant::now(),
            next_id: AtomicU64::new(1),
        })
    }

    async fn send(&self, driver: &str, body: Command_) -> Result<u64> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let message = pb::ToDriver {
            id,
            service_time_ns: self.started.elapsed().as_nanos() as u64,
            body: Some(body),
        };
        send(&self.sender, driver.as_bytes(), message).await?;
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
                if send(&sender, name.as_bytes(), message).await.is_err() {
                    break;
                }
                sleep(HEARTBEAT).await;
            }
        }));
        Ok(Ok(driver))
    }

    /// Next answer to the request `id`. Answers to other requests are dropped.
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
    let value = format!(
        "{:.0} µs median, {:.0} µs 99 %, {:.1} ms maximum",
        percentile(&times, 50).as_secs_f64() * 1e6,
        percentile(&times, 99).as_secs_f64() * 1e6,
        times[times.len() - 1].as_secs_f64() * 1e3
    );
    trial.report("Read a measurement (10,000 times)", value, true);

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
    trial.report("Switch off (200 times)", value, off);

    service.request(&driver, switch_on()).await?;
    let stream = Command_::StreamRaw(pb::StreamRaw {
        chunks,
        chunk_bytes,
    });
    service.send(&driver, stream).await?;
    let start = Instant::now();
    let id = service.send(&driver, switch_off()).await?;
    service.answer(id, Duration::from_secs(10)).await?;
    trial.report(
        "Switch off behind 500 MiB of raw data",
        ms(start.elapsed()),
        true,
    );
    child.kill().await?;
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

async fn hang(trial: &mut Trial) -> Result<()> {
    let mut service = trial.service().await?;
    let mut child = trial.driver(&service, "mock", &[])?;
    let driver = service.accept().await??;
    service.request(&driver, switch_on()).await?;
    service.send(&driver, Command_::Hang(pb::Hang {})).await?;
    let instrument = trial.instrument("mock");
    let was_on = is_on(&instrument);

    let start = Instant::now();
    let answered = service.request(&driver, switch_off()).await.is_ok();
    child.kill().await?;
    let status = Command::new(&trial.python)
        .arg(&trial.script)
        .args(["--switch-off", "--instrument"])
        .arg(&instrument)
        .status()
        .await?;
    let off = time_until_off(&instrument, start).await?;
    let value = format!(
        "off after {}, of which {} waiting for an answer",
        ms(off),
        ms(REPLY_TIMEOUT)
    );
    trial.report(
        "Driver hangs",
        value,
        was_on && !answered && status.success(),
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
    trial.report("Service is gone", value, was_on && status.success());
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let transport = std::env::args().nth(1).unwrap_or_default();
    if transport != "ipc" && transport != "tcp" {
        return Err("Usage: driver-protocol-trial ipc|tcp".into());
    }
    let directory = std::env::temp_dir().join(format!("denlab-{}", std::process::id()));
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
    run!(version_mismatch, performance, crash, hang, service_lost);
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
