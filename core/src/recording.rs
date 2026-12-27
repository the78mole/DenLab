//! Recordings: every measurement of all instruments and what was done.
//!
//! While it runs, a recording is a file with one JSON value per line: first
//! the [`Header`], then one [`Line`] after the other. So all that was
//! measured is kept even if the service or the computer fails in the middle.
//! [`export`] makes JSON or CSV of it.
//!
//! @relation(OPS-006, scope=file)

use std::fmt;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::service::{InstrumentView, State};
use crate::setup::SetupFile;

const FORMAT: &str = "denlab-recording";
/// Changes when programs that read a recording have to be changed.
const FORMAT_VERSION: u32 = 1;
const EXTENSION: &str = "jsonl";

fn rfc3339(time_ns: u64) -> String {
    let time = UNIX_EPOCH + Duration::from_nanos(time_ns);
    humantime::format_rfc3339_millis(time).to_string()
}

/// What was done with an instrument or happened to it.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Set,
    On,
    Off,
    Release,
    Connected,
    Disconnected,
}

#[derive(Debug, Serialize)]
pub struct Event {
    /// When it began, on the clock of the service.
    pub time: String,
    pub instrument: String,
    pub action: Action,
    /// Set values, only for [`Action::Set`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ampere: Option<f64>,
    /// Why it was rejected or not carried out, or the connection was lost.
    pub error: Option<String>,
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
    Event(&'a Event),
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

struct Active {
    id: String,
    started_ns: u64,
    error: Arc<Mutex<Option<String>>>,
    /// Writing may take long. Switching off must not wait for it.
    lines: mpsc::Sender<String>,
    writer: JoinHandle<()>,
}

impl Active {
    fn view(&self) -> Running {
        Running {
            id: self.id.clone(),
            started: rfc3339(self.started_ns),
            error: self.error.lock().unwrap().clone(),
        }
    }

    fn write(&self, line: &Line) {
        let mut text = serde_json::to_string(line).expect("a line is valid JSON");
        text.push('\n');
        // The writer has ended after an error, which `view` shows.
        let _ = self.lines.send(text);
    }
}

/// Folder of the recordings below the one for the files of the service.
pub fn folder(state_dir: &Path) -> PathBuf {
    state_dir.join("recordings")
}

/// Records one session at a time.
pub struct Recorder {
    folder: PathBuf,
    active: Mutex<Option<Active>>,
}

impl Recorder {
    pub fn new(state_dir: &Path) -> Self {
        Self {
            folder: folder(state_dir),
            active: Mutex::default(),
        }
    }

    pub fn running(&self) -> Option<Running> {
        self.active.lock().unwrap().as_ref().map(Active::view)
    }

    /// Starts a recording. Fails if one is running.
    pub fn start(
        &self,
        now_ns: u64,
        setup: &SetupFile,
        instruments: &[InstrumentView],
    ) -> Result<Running, String> {
        let mut active = self.active.lock().unwrap();
        if active.is_some() {
            return Err("a recording is already running".into());
        }
        let started = rfc3339(now_ns);
        let error = |e: io::Error| format!("cannot record in {}: {e}", self.folder.display());
        std::fs::create_dir_all(&self.folder).map_err(error)?;
        let (id, mut file) = create(&self.folder, &started).map_err(error)?;
        let header = Header {
            format: FORMAT,
            version: FORMAT_VERSION,
            id: &id,
            started: &started,
            denlab: crate::VERSION,
            // The hash is the version of the setup. The text makes it possible
            // to understand the recording after the file has changed.
            setup: json!({
                "file": setup.path.file_name().map(|name| name.to_string_lossy()),
                "sha256": hash(&setup.text),
                "text": setup.text,
            }),
            instruments: instruments
                .iter()
                .map(|i| json!({ "name": i.name, "class": i.class, "info": i.info }))
                .collect(),
        };
        let mut first = serde_json::to_string(&header).expect("a header is valid JSON");
        first.push('\n');
        file.write_all(first.as_bytes()).map_err(error)?;

        let (lines, receiver) = mpsc::channel::<String>();
        let failed = Arc::new(Mutex::new(None));
        let writer = {
            let failed = failed.clone();
            std::thread::spawn(move || {
                for line in receiver {
                    if let Err(error) = file.write_all(line.as_bytes()) {
                        *failed.lock().unwrap() = Some(error.to_string());
                        return;
                    }
                }
            })
        };
        let new = active.insert(Active {
            id,
            started_ns: now_ns,
            error: failed,
            lines,
            writer,
        });
        Ok(new.view())
    }

    /// Ends the recording and waits until it is written. `None` if there was
    /// none.
    pub fn stop(&self, now_ns: u64) -> Option<Running> {
        let active = self.active.lock().unwrap().take()?;
        active.write(&Line::Stopped(&rfc3339(now_ns)));
        let Active {
            id,
            started_ns,
            error,
            lines,
            writer,
        } = active;
        drop(lines);
        let _ = writer.join();
        let error = error.lock().unwrap().take();
        Some(Running {
            id,
            started: rfc3339(started_ns),
            error,
        })
    }

    pub fn measurement(&self, instrument: &str, time_ns: u64, state: &State) {
        if let Some(active) = &*self.active.lock().unwrap() {
            // One that was still under way when the recording began.
            if time_ns >= active.started_ns {
                active.write(&Line::Measurement(Measurement { instrument, state }));
            }
        }
    }

    pub fn event(
        &self,
        instrument: &str,
        time_ns: u64,
        action: Action,
        values: (Option<f64>, Option<f64>),
        error: Option<String>,
    ) {
        if let Some(active) = &*self.active.lock().unwrap() {
            if time_ns >= active.started_ns {
                active.write(&Line::Event(&Event {
                    time: rfc3339(time_ns),
                    instrument: instrument.into(),
                    action,
                    volt: values.0,
                    ampere: values.1,
                    error,
                }));
            }
        }
    }
}

fn hash(text: &str) -> String {
    let hash = Sha256::digest(text.as_bytes());
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Creates the file, named after the time in UTC, such as `20261227-013000`.
fn create(folder: &Path, started: &str) -> io::Result<(String, File)> {
    let digits: String = started.chars().filter(char::is_ascii_digit).collect();
    let time = format!("{}-{}", &digits[..8], &digits[8..14]);
    let mut number = 1;
    loop {
        let id = match number {
            1 => time.clone(),
            _ => format!("{time}-{number}"),
        };
        match File::create_new(folder.join(&id).with_extension(EXTENSION)) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            result => return Ok((id, result?)),
        }
    }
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
    entries.sort_by(|a, b| (&b.started, &b.id).cmp(&(&a.started, &a.id)));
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

fn header(reader: &mut impl BufRead) -> io::Result<Value> {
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
const UNITS: [(&str, &str); 5] = [
    ("volt", "V"),
    ("ampere", "A"),
    ("watt", "W"),
    ("set_volt", "V"),
    ("set_ampere", "A"),
];

/// Columns after the time, with their names in a measurement.
const COLUMNS: [(&str, &str); 9] = [
    ("instrument", "instrument"),
    ("output_on", "output_on"),
    ("voltage_V", "volt"),
    ("current_A", "ampere"),
    ("power_W", "watt"),
    ("set_voltage_V", "set_volt"),
    ("set_current_A", "set_ampere"),
    ("regulation", "regulation"),
    ("tripped", "tripped"),
];

/// Writes a recording as JSON or CSV, also one that is still running or was
/// interrupted. It is never as a whole in memory, because it may be long.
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
struct Lines(BufReader<File>);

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
    for line in lines {
        let measurement = &line?["measurement"];
        if measurement.is_null() {
            continue;
        }
        let elapsed = time(&measurement["time"]).duration_since(started);
        let seconds = elapsed.unwrap_or_default().as_secs_f64();
        let text = measurement["time"].as_str().unwrap_or_default();
        write!(out, "{text},{seconds:.3}")?;
        for (_, name) in COLUMNS {
            // No text contains a comma or a quotation mark: names, CV, OVP.
            match &measurement[name] {
                Value::Null => write!(out, ",")?,
                Value::String(text) => write!(out, ",{text}")?,
                value => write!(out, ",{value}")?,
            }
        }
        writeln!(out, ",{setup}")?;
    }
    Ok(())
}

fn full(header: &Value, lines: Lines, out: &mut impl Write) -> io::Result<()> {
    let (mut events, mut stopped) = (Vec::new(), Value::Null);
    writeln!(out, "{{")?;
    for (name, value) in header.as_object().expect("checked in header()") {
        writeln!(out, "{}: {value},", json!(name))?;
    }
    let units = std::collections::BTreeMap::from(UNITS);
    writeln!(out, "\"units\": {},", json!(units))?;
    write!(out, "\"measurements\": [")?;
    let mut separator = "\n";
    for line in lines {
        let mut line = line?;
        if !line["measurement"].is_null() {
            write!(out, "{separator}{}", line["measurement"])?;
            separator = ",\n";
        } else if !line["event"].is_null() {
            events.push(line["event"].take());
        } else if !line["stopped"].is_null() {
            stopped = line["stopped"].take();
        }
    }
    // An event is written when it is done, but its time is when it began.
    events.sort_by(|a, b| a["time"].as_str().cmp(&b["time"].as_str()));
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
            "2026-12-27T00:00:01.500Z,1.500,supply,true,5.0,,,5.0,0.1,CV,,abc"
        );
        assert_eq!(csv.lines().count(), 2);
        let json: Value = serde_json::from_str(&exported(&text, Format::Json).unwrap()).unwrap();
        assert_eq!(json["measurements"].as_array().unwrap().len(), 1);
        assert_eq!(json["stopped"], Value::Null);
    }

    #[test]
    fn events_are_in_order_of_time() {
        let event =
            |time| format!("{{\"event\":{{\"time\":\"2026-12-27T00:00:0{time}.000Z\"}}}}\n");
        let text = format!("{HEADER}\n{}{}", event(2), event(1));
        let json: Value = serde_json::from_str(&exported(&text, Format::Json).unwrap()).unwrap();
        assert_eq!(json["events"][0]["time"], "2026-12-27T00:00:01.000Z");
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
