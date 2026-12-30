//! Recordings: every measurement of all instruments and what was done.
//!
//! While it runs, a recording is a file with one JSON value per line: first
//! the [`Header`], then one [`Line`] after the other. So all that was
//! measured is kept even if the service or the computer fails in the middle.
//! [`export`] makes JSON or CSV of it.
//!
//! @relation(OPS-006, scope=file)

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, SystemTimeError, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use tokio::time::timeout;

use crate::held::Held;
use crate::service::{Info, InstrumentView, State};
use crate::setup::SetupFile;
use crate::signal::Generate;

const FORMAT: &str = "denlab-recording";
/// Changes when programs that read a recording have to be changed.
const FORMAT_VERSION: u32 = 1;
const EXTENSION: &str = "jsonl";

pub(crate) fn rfc3339(time_ns: u64) -> String {
    let time = UNIX_EPOCH + Duration::from_nanos(time_ns);
    humantime::format_rfc3339_millis(time).to_string()
}

/// What was done with an instrument or happened to it.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Set,
    /// Set a current that the output holds.
    Hold,
    Generate,
    On,
    Off,
    Release,
    Connected,
    Disconnected,
}

/// What an action sets.
#[derive(Clone, Copy, Debug, Default)]
pub struct Values<'a> {
    volt: Option<f64>,
    ampere: Option<f64>,
    signal: Option<&'a Generate>,
    held: Option<Held>,
}

impl From<Held> for Values<'_> {
    fn from(held: Held) -> Self {
        Self {
            held: Some(held),
            ..Default::default()
        }
    }
}

impl From<(Option<f64>, Option<f64>)> for Values<'_> {
    fn from((volt, ampere): (Option<f64>, Option<f64>)) -> Self {
        Self {
            volt,
            ampere,
            ..Default::default()
        }
    }
}

impl<'a> From<&'a Generate> for Values<'a> {
    fn from(signal: &'a Generate) -> Self {
        Self {
            signal: Some(signal),
            ..Default::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
enum Outcome {
    Ok,
    Failed,
    /// The recording has ended before the action.
    Unknown,
}

/// Something that begins now. It is written at once, so events are in the
/// order in which they began. The [`Line::Result`] follows.
#[derive(Debug, Serialize)]
struct Event<'a> {
    /// Connects the event with its result.
    number: u64,
    time: String,
    instrument: &'a str,
    action: Action,
    /// Set values, only for [`Action::Set`].
    #[serde(skip_serializing_if = "Option::is_none")]
    volt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ampere: Option<f64>,
    /// With all samples, only for [`Action::Generate`].
    #[serde(skip_serializing_if = "Option::is_none")]
    signal: Option<&'a Generate>,
    /// Only for [`Action::Hold`].
    #[serde(skip_serializing_if = "Option::is_none")]
    held: Option<Held>,
    /// The instrument, only for [`Action::Connected`].
    #[serde(skip_serializing_if = "Option::is_none")]
    info: Option<Info>,
    result: Outcome,
    /// Why it was rejected or not carried out, or the connection was lost.
    error: Option<String>,
}

#[derive(Serialize)]
struct Header<'a> {
    format: &'a str,
    version: u32,
    id: &'a str,
    started: &'a str,
    /// Version of DenLab.
    denlab: &'a str,
    setup: Value,
    instruments: Vec<Value>,
}

#[derive(Serialize)]
struct Measurement<'a> {
    instrument: &'a str,
    #[serde(flatten)]
    state: &'a State,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum Line<'a> {
    Measurement(Measurement<'a>),
    Event(Event<'a>),
    Result {
        number: u64,
        result: Outcome,
        error: Option<String>,
    },
    Stopped(&'a str),
}

/// The recording that is running.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Running {
    pub id: String,
    pub started: String,
    /// Why nothing is recorded any more, for example because the disk is full.
    pub error: Option<String>,
}

/// Lines that may wait for the disk, about a minute with ten instruments.
const WAITING: usize = 10_000;
/// Time after which measurements are safe even if the computer fails.
const SYNC: Duration = Duration::from_secs(1);
/// How long a command waits for the disk.
const DISK_TIMEOUT: Duration = Duration::from_secs(5);

type Problem = Arc<Mutex<Option<String>>>;

struct Active {
    id: String,
    started_ns: u64,
    problem: Problem,
    /// Writing may take long. Switching off must not wait for it.
    lines: mpsc::SyncSender<String>,
    written: oneshot::Receiver<()>,
}

impl Active {
    fn view(&self) -> Running {
        Running {
            id: self.id.clone(),
            started: rfc3339(self.started_ns),
            error: self.problem.lock().unwrap().clone(),
        }
    }

    fn write(&self, line: &Line) {
        let mut problem = self.problem.lock().unwrap();
        // Not again after a gap, which nobody would notice.
        if problem.is_some() {
            return;
        }
        let mut text = serde_json::to_string(line).expect("a line is valid JSON");
        text.push('\n');
        if self.lines.try_send(text).is_err() {
            *problem = Some("the disk is too slow".into());
        }
    }
}

/// Folder of the recordings below the one for the files of the service.
pub fn folder(state_dir: &Path) -> PathBuf {
    state_dir.join("recordings")
}

/// Clock for all timestamps. It never jumps, even if the one of the computer
/// is set.
///
/// @relation(ARCH-011, scope=class)
#[derive(Clone, Copy)]
pub struct Clock {
    started: Instant,
    started_unix_ns: u64,
}

impl Clock {
    pub fn new() -> Result<Self, SystemTimeError> {
        Ok(Self {
            started: Instant::now(),
            started_unix_ns: SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64,
        })
    }

    pub fn now(&self) -> u64 {
        self.started_unix_ns + self.started.elapsed().as_nanos() as u64
    }
}

/// Records one session at a time.
pub struct Recorder {
    clock: Clock,
    folder: PathBuf,
    state: Mutex<RecorderState>,
    /// Also counts between recordings, so that a result never belongs to an
    /// event of another one.
    next_number: AtomicU64,
}

#[derive(Default)]
struct RecorderState {
    active: Option<Active>,
    /// The service is ending.
    closed: bool,
}

impl Recorder {
    pub fn new(state_dir: &Path, clock: Clock) -> Self {
        Self {
            clock,
            folder: folder(state_dir),
            state: Mutex::default(),
            next_number: AtomicU64::new(1),
        }
    }

    pub fn running(&self) -> Option<Running> {
        self.state.lock().unwrap().active.as_ref().map(Active::view)
    }

    /// Starts a recording. Fails if one is running. It takes everything from
    /// now on, also while its file is still being created.
    pub async fn start(
        &self,
        setup: &SetupFile,
        instruments: &[InstrumentView],
    ) -> Result<Running, String> {
        let (view, created) = {
            let mut state = self.state.lock().unwrap();
            if state.closed {
                return Err("the service is stopping".into());
            }
            if state.active.is_some() {
                return Err("a recording is already running".into());
            }
            let started_ns = self.clock.now();
            let started = rfc3339(started_ns);
            let id = id(&started);
            let header = header_line(&id, &started, setup, instruments);
            let path = self.folder.join(&id).with_extension(EXTENSION);
            let (lines, receiver) = mpsc::sync_channel(WAITING);
            let (created_sender, created) = oneshot::channel();
            let (written_sender, written) = oneshot::channel();
            let problem = Problem::default();
            let shown = problem.clone();
            // A thread of its own: the service can end even if the disk hangs.
            std::thread::spawn(move || {
                if let Err(error) = write(&path, &header, created_sender, receiver) {
                    shown.lock().unwrap().get_or_insert(error.to_string());
                }
                let _ = written_sender.send(());
            });
            let active = state.active.insert(Active {
                id,
                started_ns,
                problem,
                lines,
                written,
            });
            (active.view(), created)
        };
        let error = match timeout(DISK_TIMEOUT, created).await {
            Ok(Ok(Ok(()))) => return Ok(view),
            Ok(Ok(Err(error))) => error.to_string(),
            _ => "the disk does not respond".into(),
        };
        let mut state = self.state.lock().unwrap();
        if state.active.as_ref().is_some_and(|a| a.id == view.id) {
            state.active = None;
        }
        Err(format!(
            "cannot record in {}: {error}",
            self.folder.display()
        ))
    }

    /// Ends the recording and waits until it is written. `None` if there was
    /// none.
    pub async fn stop(&self) -> Option<Running> {
        let active = self.state.lock().unwrap().active.take()?;
        active.write(&Line::Stopped(&rfc3339(self.clock.now())));
        let mut view = active.view();
        let Active {
            problem,
            lines,
            written,
            ..
        } = active;
        drop(lines);
        let in_time = timeout(DISK_TIMEOUT, written).await.is_ok();
        view.error = problem.lock().unwrap().take();
        if !in_time {
            view.error
                .get_or_insert("the disk does not respond".to_string());
        }
        Some(view)
    }

    /// Like [`Recorder::stop`], and nothing can be recorded any more.
    pub async fn close(&self) -> Option<Running> {
        self.state.lock().unwrap().closed = true;
        self.stop().await
    }

    pub fn measurement(&self, instrument: &str, time_ns: u64, state: &State) {
        if let Some(active) = &self.state.lock().unwrap().active {
            // One that was still under way when the recording began.
            if time_ns >= active.started_ns {
                active.write(&Line::Measurement(Measurement { instrument, state }));
            }
        }
    }

    /// An action begins. [`Recorder::end`] needs the number returned.
    pub fn begin<'a>(
        &self,
        instrument: &str,
        action: Action,
        values: impl Into<Values<'a>>,
    ) -> u64 {
        self.begin_all(&[instrument], action, values)[0]
    }

    /// The same action for several instruments, at exactly the same time.
    pub fn begin_all<'a>(
        &self,
        instruments: &[&str],
        action: Action,
        values: impl Into<Values<'a>>,
    ) -> Vec<u64> {
        let Values {
            volt,
            ampere,
            signal,
            held,
        } = values.into();
        let state = self.state.lock().unwrap();
        // Within the lock, so that the lines are in order.
        let time = rfc3339(self.clock.now());
        let begin = |instrument: &&str| {
            let number = self.next_number.fetch_add(1, Ordering::Relaxed);
            if let Some(active) = &state.active {
                active.write(&Line::Event(Event {
                    number,
                    time: time.clone(),
                    instrument,
                    action,
                    volt,
                    ampere,
                    signal,
                    held,
                    info: None,
                    result: Outcome::Unknown,
                    error: None,
                }));
            }
            number
        };
        instruments.iter().map(begin).collect()
    }

    pub fn end(&self, number: u64, error: Option<String>) {
        if let Some(active) = &self.state.lock().unwrap().active {
            active.write(&Line::Result {
                number,
                result: match error {
                    None => Outcome::Ok,
                    Some(_) => Outcome::Failed,
                },
                error,
            });
        }
    }

    /// The connection to an instrument was made, or lost for a reason.
    pub fn connection(&self, instrument: &str, connection: Result<Option<Info>, String>) {
        if let Some(active) = &self.state.lock().unwrap().active {
            let (action, info, error) = match connection {
                Ok(info) => (Action::Connected, info, None),
                Err(reason) => (Action::Disconnected, None, Some(reason)),
            };
            active.write(&Line::Event(Event {
                number: self.next_number.fetch_add(1, Ordering::Relaxed),
                time: rfc3339(self.clock.now()),
                instrument,
                action,
                volt: None,
                ampere: None,
                signal: None,
                held: None,
                info,
                result: Outcome::Ok,
                error,
            }));
        }
    }
}

/// ID after the time in UTC, such as `20261227-013000-123`. IDs in alphabetical
/// order are in order of time.
fn id(started: &str) -> String {
    let digits: String = started.chars().filter(char::is_ascii_digit).collect();
    format!("{}-{}-{}", &digits[..8], &digits[8..14], &digits[14..])
}

fn header_line(
    id: &str,
    started: &str,
    setup: &SetupFile,
    instruments: &[InstrumentView],
) -> String {
    let header = Header {
        format: FORMAT,
        version: FORMAT_VERSION,
        id,
        started,
        denlab: crate::VERSION,
        // The hash is the version of the setup. The text makes it possible to
        // understand the recording after the file has changed.
        setup: json!({
            "file": setup.path.file_name().map(|name| name.to_string_lossy()),
            "sha256": hash(&setup.text),
            "text": setup.text,
        }),
        instruments: instruments
            .iter()
            .map(|i| {
                json!({
                    "name": i.name,
                    "class": i.class,
                    "connection": i.connection,
                    "error": i.error,
                    "info": i.info,
                })
            })
            .collect(),
    };
    serde_json::to_string(&header).expect("a header is valid JSON") + "\n"
}

/// Writes the file until all senders are gone.
fn write(
    path: &Path,
    header: &str,
    created: oneshot::Sender<io::Result<()>>,
    lines: mpsc::Receiver<String>,
) -> io::Result<()> {
    let result = create(path).and_then(|mut file| {
        file.write_all(header.as_bytes())?;
        file.sync_data()?;
        Ok(file)
    });
    let mut file = match result {
        Ok(file) => file,
        Err(error) => {
            let _ = created.send(Err(error));
            return Ok(());
        }
    };
    let _ = created.send(Ok(()));
    let mut synced = Instant::now();
    for line in lines {
        file.write_all(line.as_bytes())?;
        if synced.elapsed() >= SYNC {
            file.sync_data()?;
            synced = Instant::now();
        }
    }
    file.sync_data()
}

/// Creates the file, which only this user may read.
fn create(path: &Path) -> io::Result<File> {
    let mut folder = std::fs::DirBuilder::new();
    let mut file = File::options();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        folder.mode(0o700);
        file.mode(0o600);
    }
    folder
        .recursive(true)
        .create(path.parent().expect("the path has a folder"))?;
    file.write(true).create_new(true).open(path)
}

pub(crate) fn hash(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A recording that can be exported.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub started: String,
    /// `null` while it is running, or if the service was ended by force.
    pub stopped: Option<String>,
    /// Size of the file in bytes.
    pub size: u64,
}

/// All recordings, the newest first.
pub fn list(folder: &Path) -> io::Result<Vec<Entry>> {
    let files = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        files => files?,
    };
    let mut entries = Vec::new();
    for file in files {
        let path = file?.path();
        if path.extension().is_some_and(|e| e == EXTENSION) {
            // Other files, or one that is just being created.
            if let Ok(entry) = entry(&path) {
                entries.push(entry);
            }
        }
    }
    entries.sort_by(|a, b| b.id.cmp(&a.id));
    Ok(entries)
}

fn entry(path: &Path) -> io::Result<Entry> {
    let mut reader = BufReader::new(File::open(path)?);
    let header = header(&mut reader)?;
    let text = |name: &str| header[name].as_str().unwrap_or_default().to_string();
    let mut file = reader.into_inner();
    let size = file.metadata()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(100)))?;
    let mut end = Vec::new();
    file.read_to_end(&mut end)?;
    let last = end.strip_suffix(b"\n").unwrap_or_default();
    let last = last.rsplit(|byte| *byte == b'\n').next().unwrap_or(last);
    let last: Value = serde_json::from_slice(last).unwrap_or_default();
    Ok(Entry {
        id: text("id"),
        started: text("started"),
        stopped: last["stopped"].as_str().map(Into::into),
        size,
    })
}

pub(crate) fn header(reader: &mut impl BufRead) -> io::Result<Value> {
    let invalid = |reason: String| io::Error::new(io::ErrorKind::InvalidData, reason);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let header: Value =
        serde_json::from_str(&line).map_err(|e| invalid(format!("not a recording: {e}")))?;
    if header["format"] != FORMAT {
        return Err(invalid("not a recording of DenLab".into()));
    }
    if header["version"] != FORMAT_VERSION {
        return Err(invalid(format!(
            "the recording has version {} of the format, this program reads version {FORMAT_VERSION}",
            header["version"]
        )));
    }
    Ok(header)
}

#[derive(Clone, Copy, Debug, PartialEq, clap::ValueEnum, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// Everything: measurements, what was done, setup and instruments
    Json,
    /// Table of the measurements
    Csv,
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::Json => "json",
            Self::Csv => "csv",
        })
    }
}

/// Opens a recording. An ID that could lead out of the folder is not found.
pub fn open(folder: &Path, id: &str) -> io::Result<File> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return Err(io::ErrorKind::NotFound.into());
    }
    File::open(folder.join(id).with_extension(EXTENSION))
}

/// Units of the values in measurements and events.
const UNITS: [(&str, &str); 10] = [
    ("volt", "V"),
    ("ampere", "A"),
    ("watt", "W"),
    ("set_volt", "V"),
    ("set_ampere", "A"),
    ("hertz", "Hz"),
    ("peak_volt", "V"),
    ("offset_volt", "V"),
    ("highest_volt", "V"),
    ("lowest_volt", "V"),
];

/// Columns after the time, with their places in a measurement.
const COLUMNS: [(&str, &str); 17] = [
    ("instrument", "instrument"),
    ("output_on", "output_on"),
    ("voltage_V", "volt"),
    ("current_A", "ampere"),
    ("power_W", "watt"),
    ("set_voltage_V", "set_volt"),
    ("set_current_A", "set_ampere"),
    ("regulation", "regulation"),
    ("tripped", "tripped"),
    ("signal", "signal/shape"),
    ("frequency_Hz", "signal/hertz"),
    ("amplitude_V", "signal/peak_volt"),
    ("offset_V", "signal/offset_volt"),
    ("periods", "signal/periods"),
    ("held_current_A", "held/ampere"),
    ("highest_voltage_V", "held/highest_volt"),
    ("lowest_voltage_V", "held/lowest_volt"),
];

/// Writes a recording as JSON or CSV, also one that is still running or was
/// interrupted. The measurements are never all in memory, because it may be long.
pub fn export(recording: File, format: Format, out: &mut impl Write) -> io::Result<()> {
    let mut reader = BufReader::new(recording);
    let header = header(&mut reader)?;
    let lines = Lines(reader);
    match format {
        Format::Csv => csv(&header, lines, out),
        Format::Json => full(&header, lines, out),
    }
}

/// The lines after the header. An incomplete one at the end is left out: it is
/// just being written, or the service was ended in the middle of it.
pub(crate) struct Lines(pub(crate) BufReader<File>);

impl Iterator for Lines {
    type Item = io::Result<Value>;
    fn next(&mut self) -> Option<Self::Item> {
        let mut line = Vec::new();
        match self.0.read_until(b'\n', &mut line) {
            Err(error) => Some(Err(error)),
            Ok(_) if !line.ends_with(b"\n") => None,
            Ok(_) => Some(serde_json::from_slice(&line).map_err(Into::into)),
        }
    }
}

/// Everything in a recording apart from its measurements.
pub(crate) struct Events {
    /// With their results, in the order of their lines.
    pub events: Vec<Value>,
    /// `null` if the recording is still running or was interrupted.
    pub stopped: Value,
}

/// Reads a recording. There may be very many measurements, so `measured` takes
/// them one by one.
pub(crate) fn read_lines(
    lines: Lines,
    mut measured: impl FnMut(Value) -> io::Result<()>,
) -> io::Result<Events> {
    let (mut events, mut stopped) = (Vec::new(), Value::Null);
    let mut places = BTreeMap::new();
    for line in lines {
        let mut line = line?;
        if !line["measurement"].is_null() {
            measured(line["measurement"].take())?;
        } else if let Some(number) = line["event"]["number"].as_u64() {
            places.insert(number, events.len());
            events.push(line["event"].take());
        } else if let Some(number) = line["result"]["number"].as_u64() {
            // Otherwise it began before the recording.
            if let Some(place) = places.get(&number) {
                let event: &mut Value = &mut events[*place];
                event["result"] = line["result"]["result"].take();
                event["error"] = line["result"]["error"].take();
            }
        } else if !line["stopped"].is_null() {
            stopped = line["stopped"].take();
        }
    }
    Ok(Events { events, stopped })
}

/// Number of measurements within which the order can be wrong.
const REORDER: usize = 1000;

/// Brings measurements in order of time. The drivers measure independently, so
/// a line can be some answers late.
#[derive(Default)]
struct InOrder {
    held: BTreeMap<(String, u64), Value>,
    count: u64,
}

impl InOrder {
    /// Takes the next one and returns one that is due.
    fn next(&mut self, measurement: Value) -> Option<Value> {
        let time = measurement["time"].as_str().unwrap_or_default().into();
        self.count += 1;
        self.held.insert((time, self.count), measurement);
        match self.held.len() > REORDER {
            true => self.held.pop_first().map(|(_, first)| first),
            false => None,
        }
    }

    fn rest(self) -> impl Iterator<Item = Value> {
        self.held.into_values()
    }
}

fn csv(header: &Value, lines: Lines, out: &mut impl Write) -> io::Result<()> {
    let time = |text: &Value| {
        let text = text.as_str().unwrap_or_default();
        humantime::parse_rfc3339(text).unwrap_or(SystemTime::UNIX_EPOCH)
    };
    let started = time(&header["started"]);
    let setup = header["setup"]["sha256"].as_str().unwrap_or_default();
    write!(out, "time,seconds")?;
    for (column, _) in COLUMNS {
        write!(out, ",{column}")?;
    }
    writeln!(out, ",setup_sha256")?;
    let mut row = |measurement: Value| -> io::Result<()> {
        let elapsed = time(&measurement["time"]).duration_since(started);
        let seconds = elapsed.unwrap_or_default().as_secs_f64();
        let text = measurement["time"].as_str().unwrap_or_default();
        write!(out, "{text},{seconds:.3}")?;
        for (_, name) in COLUMNS {
            // No text contains a comma or a quotation mark: CV, OVP and names,
            // which the setup only allows with a-z, 0-9, - and _.
            match measurement.pointer(&format!("/{name}")) {
                None | Some(Value::Null) => write!(out, ",")?,
                Some(Value::String(text)) => write!(out, ",{text}")?,
                Some(value) => write!(out, ",{value}")?,
            }
        }
        writeln!(out, ",{setup}")
    };
    let mut measurements = InOrder::default();
    for line in lines {
        let measurement = line?["measurement"].take();
        if !measurement.is_null() {
            if let Some(due) = measurements.next(measurement) {
                row(due)?;
            }
        }
    }
    measurements.rest().try_for_each(row)
}

fn full(header: &Value, lines: Lines, out: &mut impl Write) -> io::Result<()> {
    writeln!(out, "{{")?;
    for (name, value) in header.as_object().expect("checked in header()") {
        writeln!(out, "{}: {value},", json!(name))?;
    }
    let units = BTreeMap::from(UNITS);
    writeln!(out, "\"units\": {},", json!(units))?;
    write!(out, "\"measurements\": [")?;
    let mut separator = "\n";
    let mut write_one = |measurement: Value| {
        write!(out, "{separator}{measurement}")?;
        separator = ",\n";
        io::Result::Ok(())
    };
    let mut measurements = InOrder::default();
    let Events {
        mut events,
        stopped,
    } = read_lines(lines, |measurement| {
        let due = measurements.next(measurement);
        due.map_or(Ok(()), &mut write_one)
    })?;
    measurements.rest().try_for_each(write_one)?;
    let order = |event: &Value| (event["time"].to_string(), event["number"].as_u64());
    events.sort_by_key(order);
    writeln!(out, "\n],\n\"events\": [")?;
    for (i, event) in events.iter().enumerate() {
        let separator = if i + 1 < events.len() { "," } else { "" };
        writeln!(out, "{event}{separator}")?;
    }
    writeln!(out, "],\n\"stopped\": {stopped}\n}}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: &str = r#"{"format":"denlab-recording","version":1,"id":"1","started":"2026-12-27T00:00:00.000Z","setup":{"sha256":"abc"}}"#;
    const MEASUREMENT: &str = r#"{"measurement":{"instrument":"supply","time":"2026-12-27T00:00:01.500Z","output_on":true,"volt":5.0,"ampere":null,"watt":null,"set_volt":5.0,"set_ampere":0.1,"regulation":"CV","tripped":null}}"#;

    fn exported(text: &str, format: Format) -> io::Result<String> {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("1.jsonl"), text).unwrap();
        let mut out = Vec::new();
        export(open(folder.path(), "1")?, format, &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[test]
    fn interrupted_recording_is_readable() {
        let text = format!("{HEADER}\n{MEASUREMENT}\n{{\"measurement\":{{\"instr");
        let csv = exported(&text, Format::Csv).unwrap();
        assert_eq!(
            csv.lines().nth(1).unwrap(),
            "2026-12-27T00:00:01.500Z,1.500,supply,true,5.0,,,5.0,0.1,CV,,,,,,,,,,abc"
        );
        assert_eq!(csv.lines().count(), 2);
        let json: Value = serde_json::from_str(&exported(&text, Format::Json).unwrap()).unwrap();
        assert_eq!(json["measurements"].as_array().unwrap().len(), 1);
        assert_eq!(json["stopped"], Value::Null);
    }

    #[test]
    fn events_get_their_results() {
        let event = |number, time| {
            format!("{{\"event\":{{\"number\":{number},\"time\":\"2026-12-27T00:00:0{time}.000Z\",\"result\":\"unknown\"}}}}\n")
        };
        let result = "{\"result\":{\"number\":7,\"result\":\"failed\",\"error\":\"no\"}}\n";
        let foreign = result.replace('7', "1");
        let text = format!("{HEADER}\n{foreign}{}{}{result}", event(7, 1), event(8, 1));
        let json: Value = serde_json::from_str(&exported(&text, Format::Json).unwrap()).unwrap();
        let events = json["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(
            (&events[0]["result"], &events[0]["error"]),
            (&json!("failed"), &json!("no"))
        );
        assert_eq!(events[1]["result"], "unknown");
    }

    #[test]
    fn measurements_are_in_order_of_time() {
        let late = MEASUREMENT.replace("01.500", "01.400");
        let text = format!("{HEADER}\n{MEASUREMENT}\n{late}\n");
        let csv = exported(&text, Format::Csv).unwrap();
        assert!(csv.lines().nth(1).unwrap().contains(",1.400,"), "{csv}");
        let json: Value = serde_json::from_str(&exported(&text, Format::Json).unwrap()).unwrap();
        assert_eq!(json["measurements"][1]["time"], "2026-12-27T00:00:01.500Z");
    }

    /// A gap in the middle would not be noticed.
    #[test]
    fn nothing_is_recorded_after_the_disk_was_too_slow() {
        let (lines, receiver) = mpsc::sync_channel(1);
        let active = Active {
            id: String::new(),
            started_ns: 0,
            problem: Problem::default(),
            lines,
            written: oneshot::channel().1,
        };
        active.write(&Line::Stopped("1"));
        assert_eq!(active.view().error, None);
        active.write(&Line::Stopped("2"));
        assert!(active.view().error.is_some());
        receiver.recv().unwrap();
        active.write(&Line::Stopped("3"));
        assert!(receiver.try_recv().is_err());
    }

    /// The service must be able to end, and a new recording must be possible.
    #[tokio::test]
    async fn folder_that_cannot_be_written_is_an_error() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("recordings"), "a file").unwrap();
        std::fs::write(
            folder.path().join("lab.yaml"),
            "instruments: {a: {class: PowerSupply, driver: simulated}}",
        )
        .unwrap();
        let setup = SetupFile::read(&folder.path().join("lab.yaml")).unwrap();
        let recorder = Recorder::new(folder.path(), Clock::new().unwrap());
        let error = recorder.start(&setup, &[]).await.unwrap_err();
        assert!(error.contains("cannot record in"), "{error}");
        assert!(recorder.running().is_none());
        std::fs::remove_file(folder.path().join("recordings")).unwrap();
        recorder.start(&setup, &[]).await.unwrap();
        assert_eq!(recorder.close().await.unwrap().error, None);
        let error = recorder.start(&setup, &[]).await.unwrap_err();
        assert!(error.contains("stopping"), "{error}");
    }

    #[test]
    fn damaged_or_foreign_files_are_an_error() {
        for text in [
            String::new(),
            "{}\n".into(),
            HEADER.replace(":1,", ":2,"),
            format!("{HEADER}\nx\n{MEASUREMENT}\n"),
        ] {
            assert!(exported(&text, Format::Csv).is_err(), "{text}");
        }
    }

    #[test]
    fn ids_do_not_lead_out_of_the_folder() {
        for id in ["", "../1", "/etc/passwd", "1.jsonl", "a"] {
            let error = open(Path::new("."), id).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{id}");
        }
    }
}
