//! Command line. Commands go through the service and start it if needed.
//!
//! @relation(OPS-001, OPS-003, INS-002, scope=file)

use std::fmt;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, ExitCode, Stdio};
use std::time::{Duration, Instant};

use clap::{Args, Parser, Subcommand};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::api::{ServiceInfo, SetValues, Status};
use crate::capture::{self, Capture, Channel, Trigger, Waveforms};
use crate::held::{self, Hold};
use crate::player::{Check, Progress, TestRun, Verdict, WaitResult};
use crate::recording::{self, Format, Running};
use crate::report;
use crate::service::{Connection, Error, ErrorKind, InstrumentView, OffResults, Views};
use crate::session;
use crate::setup::{self, Class, SetupFile};
use crate::signal::{self, Generate, Shape};
use crate::test_file::{self, Test};
use crate::units::{Ampere, Hertz, Ohm, Second, Volt, Watt};

const DEFAULT_PORT: &str = "7370";
const DEFAULT_SETUP: &str = "denlab.yaml";
const START_TIMEOUT: Duration = Duration::from_secs(10);
/// Longer than the service waits for a driver that is starting.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// Starts a program on Windows without a window and without Ctrl+C from this
/// one: CREATE_NO_WINDOW and CREATE_NEW_PROCESS_GROUP.
#[cfg(windows)]
pub const BACKGROUND: u32 = 0x0800_0000 | 0x0000_0200;

/// Exit codes, documented in `docs/cli.md`. clap uses 2 for a wrong call.
///
/// @relation(OPS-002, scope=class)
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(u8)]
pub enum Exit {
    Other = 1,
    Usage = 2,
    Setup = 3,
    Rejected = 4,
    NotCarriedOut = 5,
    Service = 6,
    /// A test has run, but a measured value was not as expected.
    Failed = 7,
}

struct Failure(Exit, String);

impl Failure {
    fn new(exit: Exit, message: impl fmt::Display) -> Self {
        Self(exit, message.to_string())
    }
}

type Result<T> = std::result::Result<T, Failure>;

/// Operates lab instruments. The commands use a service, which they start in
/// the background if it is not running.
#[derive(Parser)]
#[command(name = "denlab", arg_required_else_help = true)]
struct Cli {
    #[command(flatten)]
    options: Options,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Options {
    /// Setup file [default: denlab.yaml in the current folder]
    #[arg(long, global = true, env = "DENLAB_SETUP", value_name = "FILE")]
    setup: Option<PathBuf>,
    /// Port of the service on this computer
    #[arg(long, global = true, env = "DENLAB_PORT", default_value = DEFAULT_PORT)]
    port: u16,
    /// Show results and errors as JSON
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Run the service in this terminal
    Serve {
        /// Do not offer the web UI
        #[arg(long)]
        no_web: bool,
    },
    /// Switch off all outputs and stop the service
    Stop,
    /// Show the state of all instruments or of one
    Status { instrument: Option<String> },
    /// Measure voltage and current now
    Measure { instrument: String },
    /// Set voltage, current or both
    Set {
        instrument: String,
        /// Voltage with unit, such as "5 V". Only a source measure unit can have a
        /// negative one.
        #[arg(long, required_unless_present = "current", allow_hyphen_values = true,
              value_parser = capture::parse_level)]
        voltage: Option<f64>,
        /// Highest current with unit, such as "100 mA"
        #[arg(long)]
        current: Option<Ampere>,
    },
    /// Set a current that a source measure unit holds
    ///
    /// The output then changes its voltage to reach the current. If nothing is
    /// connected, it reaches the highest or lowest voltage. "denlab set" changes back
    /// to a set voltage. Both are only possible while the output is off.
    Hold {
        instrument: String,
        /// Current with unit, such as "500 mA". It is negative if it flows into +.
        #[arg(long, allow_hyphen_values = true, value_parser = held::parse_current)]
        current: f64,
        /// The voltage does not rise above this. Only needed while the output is off,
        /// otherwise it stays as it is.
        #[arg(long)]
        highest_voltage: Option<Volt>,
        /// The voltage does not fall below this, such as "-1 V" [default: 0 V while
        /// the output is off, otherwise it stays as it is]
        #[arg(long, allow_hyphen_values = true, value_parser = capture::parse_level)]
        lowest_voltage: Option<f64>,
    },
    /// Set the signal of a function generator
    Generate(GenerateArgs),
    /// Switch on the output
    On { instrument: String },
    /// Switch off the output
    Off { instrument: String },
    /// Switch off all outputs of the setup
    ///
    /// This is NO emergency stop. It needs a working computer, connection and
    /// instrument, and does not replace protection in hardware.
    AllOff,
    /// Capture signals with an oscilloscope
    Capture(CaptureArgs),
    /// Unlock the controls on the instrument
    Release { instrument: String },
    /// Record the measurements of all instruments and what is done
    #[command(subcommand)]
    Record(Record),
    /// Work with test files
    #[command(subcommand)]
    Test(TestCommand),
    /// Check the setup file
    Check,
    /// Show the JSON Schema of the setup file
    Schema,
    /// Run a driver that DenLab contains. The service calls this.
    #[command(hide = true)]
    Driver {
        name: String,
        #[arg(value_parser = ["run", "switch-off", "check"])]
        mode: String,
    },
}

#[derive(Args)]
struct GenerateArgs {
    instrument: String,
    #[arg(long, value_enum, default_value = "sine")]
    shape: Shape,
    /// File with one period of an own waveform, instead of a shape: one number
    /// between -1 and 1 per line. The amplitude scales them.
    #[arg(long, value_name = "FILE", conflicts_with = "shape")]
    samples: Option<PathBuf>,
    /// Periods per second, such as "1 kHz"
    #[arg(long)]
    frequency: Hertz,
    /// Peak value, such as "1 V" for a signal from -1 V to 1 V
    #[arg(long)]
    amplitude: Volt,
    /// Voltage in the middle of the signal, such as "-500 mV"
    #[arg(long, default_value = "0 V", allow_hyphen_values = true,
          value_parser = capture::parse_level)]
    offset: f64,
    /// Number of periods after switching on, otherwise continuous
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    periods: Option<u32>,
}

impl GenerateArgs {
    fn signal(&self) -> Result<Generate> {
        let samples = match &self.samples {
            None => Vec::new(),
            Some(path) => std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| signal::parse_samples(&text))
                .map_err(|e| Failure(Exit::Other, format!("{}: {e}", path.display())))?,
        };
        Ok(Generate {
            shape: match self.samples {
                None => self.shape,
                Some(_) => Shape::Samples,
            },
            hertz: self.frequency.0,
            peak_volt: self.amplitude.0,
            offset_volt: self.offset,
            periods: self.periods,
            samples,
            based_on: None,
        })
    }
}

#[derive(Args)]
struct CaptureArgs {
    instrument: String,
    /// Channel, with its scale per division if it is not 1 V, such as
    /// "2=500 mV". Can be stated several times.
    #[arg(long = "channel", required = true, value_name = "NUMBER[=SCALE]",
          value_parser = capture::parse_channel)]
    channels: Vec<Channel>,
    /// Time per division, such as "500 us"
    #[arg(long, value_parser = capture::parse_time)]
    time: f64,
    /// Wait until the signal crosses this level, such as "1.5 V". Otherwise,
    /// the capture starts at once.
    #[arg(long, value_name = "LEVEL", allow_hyphen_values = true,
          value_parser = capture::parse_level)]
    trigger: Option<f64>,
    /// Channel for the trigger, otherwise the first one
    #[arg(long, value_name = "NUMBER", requires = "trigger")]
    trigger_channel: Option<u32>,
    /// Trigger on the falling edge
    #[arg(long, requires = "trigger")]
    falling: bool,
    /// Longest time to wait for the trigger, up to "10 s" [default: 2 s]
    #[arg(long, requires = "trigger", value_parser = capture::parse_time)]
    timeout: Option<f64>,
    /// New file for the samples, as JSON if its name ends with .json,
    /// otherwise as CSV
    #[arg(long, short, value_name = "FILE")]
    output: Option<PathBuf>,
}

impl CaptureArgs {
    fn settings(&self) -> Capture {
        Capture {
            channels: self.channels.clone(),
            second_per_div: self.time,
            trigger: self.trigger.map(|volt| Trigger {
                channel: self.trigger_channel.unwrap_or(self.channels[0].number),
                volt,
                falling: self.falling,
                timeout_second: self.timeout.unwrap_or(capture::default_timeout()),
            }),
        }
    }
}

#[derive(Subcommand)]
enum Record {
    /// Start a recording
    Start,
    /// End the recording. Switches nothing.
    Stop,
    /// Show all recordings, the newest first
    List,
    /// Write a recording as CSV or JSON
    Export {
        /// ID as "denlab record list" shows it, otherwise the newest one
        id: Option<String>,
        /// Otherwise as the name of the file says, or CSV
        #[arg(long, value_enum)]
        format: Option<Format>,
        /// New file, otherwise the output of this command
        #[arg(long, short, value_name = "FILE")]
        output: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
enum TestCommand {
    /// Make a test of a recording, to change it afterwards
    FromRecording {
        /// ID as "denlab record list" shows it, otherwise the newest one
        id: Option<String>,
        /// New file, otherwise the output of this command
        #[arg(long, short, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Check a test file with the setup. Switches nothing.
    Check { file: PathBuf },
    /// Run a test. Ctrl+C stops it.
    Run {
        file: PathBuf,
        /// Allow the test to set real instruments and switch them on
        #[arg(long)]
        real: bool,
        /// Write the result as JUnit XML, for example for a build server
        #[arg(long, value_name = "FILE")]
        junit: Option<PathBuf>,
        /// Write the result as a report for people
        #[arg(long, value_name = "FILE")]
        html: Option<PathBuf>,
    },
    /// Stop the running test and switch off its outputs
    Stop,
    /// Show the JSON Schema of the test file
    Schema,
}

pub fn main() -> ExitCode {
    // Not by clap, because the output is JSON.
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("{}", crate::version_json());
        return ExitCode::SUCCESS;
    }
    let cli = Cli::parse();
    if let Command::Driver { name, mode } = &cli.command {
        return match name.as_str() {
            "simulated" => crate::mock::main(mode),
            _ => {
                eprintln!("There is no driver \"{name}\"");
                ExitCode::from(Exit::Usage as u8)
            }
        };
    }
    match run(&cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure(exit, message)) => {
            if message.is_empty() {
                // Already shown.
            } else if cli.options.json {
                let error = serde_json::json!({ "error": { "message": message } });
                println!("{error}");
            } else {
                eprintln!("Error: {}", plain(&message));
            }
            ExitCode::from(exit as u8)
        }
    }
}

fn run(cli: &Cli) -> Result<()> {
    let options = &cli.options;
    let client = Client::new(options);
    match &cli.command {
        Command::Driver { .. } => unreachable!("handled in main"),
        Command::Serve { no_web } => return serve(options, !no_web),
        Command::Schema => print!("{}", setup::schema()),
        Command::Check => {
            let file = read_setup(&setup_path(options))?;
            let names: Vec<_> = file.setup.instruments.keys().collect();
            show(
                options,
                &serde_json::json!({ "valid": true, "instruments": names }),
                || {
                    println!("{} is valid", file.path.display());
                },
            );
        }
        Command::Record(command) => record(options, &client, command)?,
        Command::Test(command) => test(options, &client, command)?,
        Command::Stop => stop(options, &client)?,
        Command::AllOff => {
            // Whatever the setup in this folder is: all outputs off.
            if client.info()?.is_none() {
                client.start(options)?;
            }
            off_results(options, client.post("/api/v1/all-off")?)?;
        }
        Command::Status { instrument: None } => {
            client.ensure(options)?;
            let status: Status = client.get("/api/v1/status")?;
            show(options, &status, || {
                println!("Setup: {}", status.service.setup.display());
                if let Some(recording) = &status.recording {
                    print_recording("Recording", recording);
                }
                status.instruments.iter().for_each(print_instrument);
            });
        }
        Command::Status {
            instrument: Some(name),
        } => {
            client.ensure(options)?;
            show_outputs(options, &client.get(&address(name, ""))?);
        }
        Command::Measure { instrument } => {
            client.ensure(options)?;
            show_outputs(options, &client.post(&address(instrument, "/read"))?);
        }
        Command::Set {
            instrument,
            voltage,
            current,
        } => {
            client.ensure(options)?;
            let values = SetValues {
                volt: *voltage,
                ampere: current.map(|a| a.0),
            };
            show_instrument(
                options,
                &client.send(&address(instrument, "/set"), &values)?,
            );
        }
        Command::Hold {
            instrument,
            current,
            highest_voltage,
            lowest_voltage,
        } => {
            client.ensure(options)?;
            let wanted = Hold {
                ampere: *current,
                highest_volt: highest_voltage.map(|volt| volt.0),
                lowest_volt: *lowest_voltage,
            };
            show_instrument(
                options,
                &client.send(&address(instrument, "/hold"), &wanted)?,
            );
        }
        Command::Generate(arguments) => {
            let signal = arguments.signal()?;
            let wrong = |reason| Failure::new(Exit::Rejected, reason);
            signal.check().map_err(wrong)?;
            client.ensure(options)?;
            let address = address(&arguments.instrument, "/generate");
            show_instrument(options, &client.send(&address, &signal)?);
        }
        Command::On { instrument } => {
            client.ensure(options)?;
            // @relation(SAF-015, scope=line)
            let before: Views = client.get(&address(instrument, ""))?;
            let info = before.as_slice().first().and_then(|b| b.info.as_ref());
            if info.is_some_and(|info| info.output_stays_on) {
                eprintln!("Note: the output of {instrument} stays on if its connection is lost.");
            }
            warn(before.as_slice());
            show_instrument(options, &client.post(&address(instrument, "/on"))?);
        }
        Command::Off { instrument } => {
            client.ensure(options)?;
            show_outputs(options, &client.post(&address(instrument, "/off"))?);
        }
        Command::Capture(arguments) => {
            client.ensure(options)?;
            capture(options, &client, arguments)?;
        }
        Command::Release { instrument } => {
            client.ensure(options)?;
            show_outputs(options, &client.post(&address(instrument, "/release"))?);
        }
    }
    Ok(())
}

/// Shows a summary, or writes all samples to a file.
///
/// @relation(INS-025, scope=function)
fn capture(options: &Options, client: &Client, arguments: &CaptureArgs) -> Result<()> {
    let address = address(&arguments.instrument, "/capture");
    let output = arguments.output.as_deref();
    if let Some(path) = output.filter(|path| path.exists()) {
        let message = format!("{} already exists", path.display());
        return Err(Failure::new(Exit::Other, message));
    }
    let settings = arguments.settings();
    let wrong = |reason| Failure::new(Exit::Rejected, reason);
    settings.check().map_err(wrong)?;
    let limit = REQUEST_TIMEOUT + settings.waits();
    let waveforms: Waveforms = client.send_within(limit, &address, &settings)?;
    if let Some(path) = output {
        let mut text = Vec::new();
        match is_json(path) {
            true => serde_json::to_writer(&mut text, &waveforms).map_err(std::io::Error::from),
            false => waveforms.write_csv(&mut text),
        }
        .and_then(|()| File::create_new(path)?.write_all(&text))
        .map_err(|e| Failure(Exit::Other, format!("{}: {e}", path.display())))?;
    }
    show(options, &waveforms, || print_waveforms(&waveforms));
    Ok(())
}

fn address(instrument: &str, action: &str) -> String {
    // Other characters cannot be in a name, but in an address they would have
    // a meaning.
    let name: String = instrument
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    format!("/api/v1/instruments/{name}{action}")
}

fn setup_path(options: &Options) -> PathBuf {
    options.setup.clone().unwrap_or(DEFAULT_SETUP.into())
}

fn read_setup(path: &Path) -> Result<SetupFile> {
    SetupFile::read(path).map_err(|e| Failure(Exit::Setup, e))
}

/// Folder for the log of the service and for files of the drivers.
fn state_dir() -> Result<PathBuf> {
    let variable = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    variable("DENLAB_STATE_DIR")
        .or_else(|| {
            if cfg!(windows) {
                Some(variable("LOCALAPPDATA")?.join("denlab"))
            } else if cfg!(target_os = "macos") {
                Some(variable("HOME")?.join("Library/Application Support/denlab"))
            } else {
                variable("XDG_STATE_HOME")
                    .or_else(|| Some(variable("HOME")?.join(".local/state")))
                    .map(|folder| folder.join("denlab"))
            }
        })
        .and_then(|folder| std::path::absolute(folder).ok())
        .ok_or_else(|| Failure::new(Exit::Other, "DENLAB_STATE_DIR is not set"))
}

fn serve(options: &Options, web: bool) -> Result<()> {
    let path = setup_path(options);
    // Checked here too, for the exit code.
    read_setup(&path)?;
    let runtime = tokio::runtime::Runtime::new().map_err(|e| Failure::new(Exit::Other, e))?;
    let result = runtime.block_on(crate::api::serve(&path, options.port, state_dir()?, web));
    // Otherwise it would wait for a disk that hangs.
    runtime.shutdown_timeout(Duration::from_secs(1));
    match result {
        Ok(true) => Ok(()),
        Ok(false) => Err(Failure::new(
            Exit::NotCarriedOut,
            "at least one output may still be on",
        )),
        Err(error) => Err(Failure::new(Exit::Service, error)),
    }
}

fn stop(options: &Options, client: &Client) -> Result<()> {
    if client.info()?.is_none() {
        show(options, &OffResults::default(), || {
            println!("The service is not running");
        });
        return Ok(());
    }
    let result = off_results(options, client.post("/api/v1/stop")?);
    // The next command must not reach the service that is just ending.
    let deadline = Instant::now() + START_TIMEOUT;
    while client.info().is_ok_and(|info| info.is_some()) {
        if Instant::now() > deadline {
            return Err(Failure::new(Exit::Service, "the service does not end"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    result
}

/// Lists and exports without the service, so that no instrument is needed.
///
/// @relation(OPS-006, scope=function)
fn record(options: &Options, client: &Client, command: &Record) -> Result<()> {
    let folder = recording::folder(&state_dir()?);
    let unreadable = |e| Failure(Exit::Other, format!("{}: {e}", folder.display()));
    match command {
        Record::Start => {
            client.ensure(options)?;
            let recording: Running = client.post("/api/v1/recordings/start")?;
            show(options, &recording, || {
                print_recording("Recording", &recording)
            });
        }
        Record::Stop => {
            if client.info()?.is_none() {
                return Err(Failure::new(Exit::Rejected, "no recording is running"));
            }
            let recording: Running = client.post("/api/v1/recordings/stop")?;
            show(options, &recording, || {
                print_recording("Recorded", &recording);
                println!("\"denlab record export\" writes it as CSV or JSON");
            });
        }
        Record::List => {
            let recordings = recording::list(&folder).map_err(unreadable)?;
            show(options, &recordings, || {
                println!("Folder: {}", folder.display());
                for entry in &recordings {
                    let stopped = entry.stopped.as_deref();
                    println!(
                        "{}: {} to {}, {} kB",
                        entry.id,
                        entry.started,
                        stopped.unwrap_or("? (running or interrupted)"),
                        entry.size.div_ceil(1000)
                    );
                }
            });
        }
        Record::Export { id, format, output } => {
            let file = open_recording(id.as_deref())?;
            let format = format.unwrap_or(match output.as_deref().is_some_and(is_json) {
                true => Format::Json,
                false => Format::Csv,
            });
            export(file, format, output.as_deref())?;
        }
    }
    Ok(())
}

/// Opens the recording with this ID, or the newest one.
fn open_recording(id: Option<&str>) -> Result<File> {
    let folder = recording::folder(&state_dir()?);
    let unreadable = |e| Failure(Exit::Other, format!("{}: {e}", folder.display()));
    let id = match id {
        Some(id) => id.to_string(),
        None => match recording::list(&folder).map_err(unreadable)?.first() {
            Some(newest) => newest.id.clone(),
            None => return Err(Failure::new(Exit::Other, "there is no recording")),
        },
    };
    recording::open(&folder, &id).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => {
            let message = format!("there is no recording \"{id}\"");
            Failure(Exit::Usage, message)
        }
        _ => unreadable(error),
    })
}

/// Only `run` and `stop` use the service. The others cannot switch anything.
///
/// @relation(TST-005, scope=function)
fn test(options: &Options, client: &Client, command: &TestCommand) -> Result<()> {
    match command {
        TestCommand::Run {
            file,
            real,
            junit,
            html,
        } => {
            let reports = [(report::Format::Junit, junit), (report::Format::Html, html)];
            let reports = reports
                .into_iter()
                .filter_map(|(format, path)| Some((format, path.as_deref()?)));
            run_test(options, client, file, *real, reports.collect())?;
        }
        TestCommand::Stop => {
            if client.info()?.is_none() {
                return Err(Failure::new(Exit::Rejected, "no test is running"));
            }
            let run: TestRun = client.post("/api/v1/test/stop")?;
            show(options, &run, || print_test(&run));
            if run.outputs_off != Some(true) {
                // The reason is already shown.
                return Err(Failure::new(Exit::NotCarriedOut, ""));
            }
        }
        TestCommand::Schema => print!("{}", test_file::schema()),
        TestCommand::Check { file } => {
            let test = read_test(options, file)?;
            let steps: Vec<_> = test.steps.iter().map(|step| &step.name).collect();
            show(
                options,
                &serde_json::json!({ "valid": true, "steps": steps }),
                || println!("{} is valid with this setup", file.display()),
            );
        }
        TestCommand::FromRecording { id, output } => {
            let (test, notes) = session::to_test(open_recording(id.as_deref())?)
                .map_err(|e| Failure(Exit::Other, e))?;
            for note in &notes {
                eprintln!("Note: {note}");
            }
            let text = match options.json || output.as_deref().is_some_and(is_json) {
                true => serde_json::to_string_pretty(&test).expect("a test is valid JSON") + "\n",
                false => test.yaml(&notes),
            };
            match output {
                None => print!("{text}"),
                // Never overwrites a test that was changed by hand.
                Some(path) => {
                    let failure = |e| Failure(Exit::Other, format!("{}: {e}", path.display()));
                    let mut file = File::create_new(path).map_err(failure)?;
                    if let Err(error) = file.write_all(text.as_bytes()) {
                        drop(file);
                        // It is new and only half a test.
                        let _ = std::fs::remove_file(path);
                        return Err(failure(error));
                    }
                }
            }
        }
    }
    Ok(())
}

fn read_test(options: &Options, file: &Path) -> Result<Test> {
    let setup = read_setup(&setup_path(options))?.setup;
    let test = Test::read(file).map_err(|e| Failure(Exit::Setup, e))?;
    test.check(&setup)
        .map_err(|e| Failure(Exit::Setup, format!("{}: {e}", file.display())))?;
    Ok(test)
}

fn is_json(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "json")
}

/// The same for every way to write the path of a file, which may not exist yet.
fn place(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| {
        let folder = path.parent().filter(|folder| *folder != Path::new(""));
        let folder = folder.unwrap_or(Path::new(".")).canonicalize();
        match (folder, path.file_name()) {
            (Ok(folder), Some(name)) => folder.join(name),
            _ => path.into(),
        }
    })
}

/// Names come from files, and a terminal would obey control characters.
fn plain(text: &str) -> String {
    let harmless = |char: char| char == '\n' || !char.is_control();
    text.replace(|char| !harmless(char), "\u{fffd}")
}

/// Starts a test in the service and waits for its end.
///
/// @relation(TST-006, scope=function)
fn run_test(
    options: &Options,
    client: &Client,
    file: &Path,
    real: bool,
    reports: Vec<(report::Format, &Path)>,
) -> Result<()> {
    let places: Vec<_> = reports.iter().map(|(_, path)| place(path)).collect();
    if places.contains(&place(file)) {
        let message = "a report must not replace the test";
        return Err(Failure::new(Exit::Usage, message));
    }
    if matches!(&places[..], [one, other] if one == other) {
        return Err(Failure::new(Exit::Usage, "both reports have the same name"));
    }
    // If the test does not start, nobody must take an old report for its result.
    // Something else than a file, such as /dev/stdout, stays.
    for (_, path) in &reports {
        if std::fs::symlink_metadata(path).is_ok_and(|found| found.is_file()) {
            std::fs::remove_file(path)
                .map_err(|e| Failure(Exit::Other, format!("{}: {e}", path.display())))?;
        }
    }
    let test = read_test(options, file)?;
    client.ensure(options)?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| Failure::new(Exit::Other, e))?;
    runtime.block_on(async {
        // Listens before the test starts, so that no Ctrl+C is missed.
        let interrupt = tokio::signal::ctrl_c();
        tokio::pin!(interrupt);
        let _ = futures_util::poll!(&mut interrupt);
        if real {
            warn(&client.get::<Status>("/api/v1/status")?.instruments);
        }
        let mut run: TestRun = client.send(&format!("/api/v1/test/start?real={real}"), &test)?;
        let (id, mut shown) = (run.id, None);
        while run.progress == Progress::Running {
            let place = Some((run.step, run.variant.clone()));
            if place != shown && !options.json {
                let variant = run.variant.iter();
                let variant: String = variant.map(|v| format!(", model {v}")).collect();
                let (step, steps, name) = (run.step, run.steps, &run.step_name);
                say(format!("Step {step} of {steps}: {name}{variant}"));
                shown = place;
            }
            run = tokio::select! {
                _ = &mut interrupt => {
                    match client.post(&format!("/api/v1/test/stop?id={id}")) {
                        // It may have ended just before. Then its result counts.
                        Err(Failure(Exit::Rejected, message)) => {
                            match client.get::<Option<TestRun>>("/api/v1/test")? {
                                Some(run) if run.id == id => run,
                                _ => return Err(Failure(Exit::Rejected, message)),
                            }
                        }
                        stopped => stopped?,
                    }
                }
                _ = tokio::time::sleep(Duration::from_millis(100)) => {
                    match client.get::<Option<TestRun>>("/api/v1/test")? {
                        Some(run) if run.id == id => run,
                        _ => {
                            let message = "the end of the test is unknown, another one has started";
                            return Err(Failure::new(Exit::Service, message));
                        }
                    }
                }
            };
        }
        show(options, &run, || print_test(&run));
        let mut written = Ok(());
        for (format, path) in reports {
            if let Err(error) = std::fs::write(path, format.report(&run)) {
                let message = format!("the report is missing: {}: {error}", path.display());
                eprintln!("{message}");
                // Already shown, because the result of the test comes first.
                written = Err(Failure::new(Exit::Other, ""));
            }
        }
        // The reason is already shown.
        match (run.progress, run.verdict) {
            (Progress::Completed, Verdict::Failed) => Err(Failure::new(Exit::Failed, "")),
            (Progress::Completed, _) => written,
            _ => Err(Failure::new(Exit::NotCarriedOut, "")),
        }
    })
}

fn say(text: String) {
    println!("{}", plain(&text));
}

fn print_check(check: &Check) {
    let time = match check.capture {
        Some(_) => format!("at {}", Second(check.from)),
        None => format!("from {} to {}", Second(check.from), Second(check.to)),
    };
    say(format!(
        "  Step {}, {} of {} {time}: {}, measured {}, expected {} ({})",
        check.step,
        check.quantity,
        check.place(),
        check.verdict,
        check.measured(),
        check.expected(),
        check.mode,
    ));
}

/// @relation(TST-015, scope=function)
/// Shows the warnings before something is switched on.
///
/// @relation(INS-021, scope=function)
fn warn(views: &[InstrumentView]) {
    for view in views {
        for warning in &view.warnings {
            eprintln!("WARNING: {}: {}", view.name, plain(warning));
        }
    }
}

fn print_test(run: &TestRun) {
    let print_wait = |wait: &WaitResult, model: &str| {
        say(format!(
            "  Step {}{model}, waiting at {} for {}: {}, {}",
            wait.step,
            Second(wait.at),
            wait.condition(),
            wait.verdict,
            wait.result(),
        ));
    };
    for synced in &run.synced {
        say(format!(
            "  Step {}, {synced}: {}",
            synced.step,
            synced.path()
        ));
    }
    run.waits.iter().for_each(|wait| print_wait(wait, ""));
    run.checks.iter().for_each(print_check);
    for variant in &run.variants {
        let model = format!(" with the model {}", variant.name);
        variant
            .waits
            .iter()
            .for_each(|wait| print_wait(wait, &model));
        say(format!(
            "  Step {} with the model {}: {}, {}",
            variant.step,
            variant.name,
            variant.verdict,
            variant.result(),
        ));
    }
    match (&run.progress, &run.error) {
        (Progress::Aborted, error) => {
            let error = error.as_deref().unwrap_or("no reason given");
            say(format!("{}: {}: {error}", run.outcome(), run.name));
        }
        _ => say(format!("{}: {}", run.outcome(), run.name)),
    }
    // Smaller ones are normal on a computer.
    if run.delay > 0.1 {
        println!("  WARNING:  a change came {:.1} s too late", run.delay);
    }
}

fn export(recording: File, format: Format, output: Option<&Path>) -> Result<()> {
    let write = |out: &mut dyn Write| {
        let mut out = BufWriter::new(out);
        recording::export(recording, format, &mut out)?;
        out.flush()
    };
    let Some(path) = output else {
        return match write(&mut std::io::stdout().lock()) {
            // The program that reads it, such as "head", has seen enough.
            Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => Ok(()),
            result => result.map_err(|e| Failure::new(Exit::Other, e)),
        };
    };
    let failure = |e| Failure(Exit::Other, format!("{}: {e}", path.display()));
    // Never overwrites measurements.
    let mut file = File::create_new(path).map_err(failure)?;
    write(&mut file).map_err(failure)
}

fn print_recording(what: &str, recording: &Running) {
    println!("{what}: {} since {}", recording.id, recording.started);
    if let Some(error) = &recording.error {
        println!("  WARNING:  nothing is recorded any more: {error}");
    }
}

struct Client {
    agent: ureq::Agent,
    base: String,
}

impl Client {
    fn new(options: &Options) -> Self {
        let config = ureq::Agent::config_builder()
            // The service is on this computer, so never through a proxy.
            .proxy(None)
            .http_status_as_error(false)
            .timeout_global(Some(REQUEST_TIMEOUT))
            .build();
        Self {
            agent: config.into(),
            base: format!("http://127.0.0.1:{}", options.port),
        }
    }

    /// The running service, or `None` if there is none.
    fn info(&self) -> Result<Option<ServiceInfo>> {
        let other = || {
            let message = format!("{} is used by another program", self.base);
            Failure(Exit::Service, message)
        };
        match self
            .agent
            .get(format!("{}/api/v1/service", self.base))
            .call()
        {
            Ok(mut response) => match response.body_mut().read_json::<ServiceInfo>() {
                Ok(info) if info.name == "denlab" => Ok(Some(info)),
                _ => Err(other()),
            },
            Err(ureq::Error::Io(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => {
                Ok(None)
            }
            Err(ureq::Error::ConnectionFailed) => Ok(None),
            Err(_) => Err(other()),
        }
    }

    /// Starts the service if needed. If it runs with another setup, the same
    /// name could mean another instrument, so that is an error.
    fn ensure(&self, options: &Options) -> Result<()> {
        let Some(info) = self.info()? else {
            return self.start(options);
        };
        let path = setup_path(options);
        if options.setup.is_some() || path.exists() {
            let wanted = read_setup(&path)?.path;
            if wanted != info.setup {
                return Err(Failure(
                    Exit::Service,
                    format!(
                        "the service is running with {} instead of {}. \"denlab stop\" stops it.",
                        info.setup.display(),
                        wanted.display()
                    ),
                ));
            }
        }
        if info.setup_changed {
            eprintln!(
                "Warning: {} has changed since the service was started. \
                 It applies after \"denlab stop\".",
                info.setup.display()
            );
        }
        Ok(())
    }

    /// Starts the service in the background.
    ///
    /// @relation(OPS-009, scope=function)
    fn start(&self, options: &Options) -> Result<()> {
        let error = |e: std::io::Error| Failure(Exit::Service, format!("cannot start: {e}"));
        let setup = read_setup(&setup_path(options))?.path;
        let folder = state_dir()?;
        std::fs::create_dir_all(&folder).map_err(error)?;
        let log = folder.join(format!("service-{}.log", options.port));
        let file = File::create(&log).map_err(error)?;
        let mut command = Process::new(std::env::current_exe().map_err(error)?);
        command
            .arg("serve")
            .arg("--setup")
            .arg(setup)
            .args(["--port", &options.port.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(file);
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        {
            std::os::windows::process::CommandExt::creation_flags(&mut command, BACKGROUND);
            keep_output();
        }
        let mut service = command.spawn().map_err(error)?;
        let deadline = Instant::now() + START_TIMEOUT;
        loop {
            // Also if another command has just started one.
            if self.info()?.is_some() {
                return Ok(());
            }
            let ended = service.try_wait().map_err(error)?.is_some();
            if ended || Instant::now() > deadline {
                let text = std::fs::read_to_string(&log).unwrap_or_default();
                let reason = text.lines().last().unwrap_or("no reason given");
                return Err(Failure(
                    Exit::Service,
                    format!(
                        "the service does not start: {reason} (see {})",
                        log.display()
                    ),
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.answer(self.agent.get(format!("{}{path}", self.base)).call())
    }

    fn post<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        let request = self.agent.post(format!("{}{path}", self.base));
        self.answer(request.send_empty())
    }

    fn send<T: DeserializeOwned>(&self, path: &str, values: &impl Serialize) -> Result<T> {
        self.send_within(REQUEST_TIMEOUT, path, values)
    }

    fn send_within<T: DeserializeOwned>(
        &self,
        limit: Duration,
        path: &str,
        values: &impl Serialize,
    ) -> Result<T> {
        let request = self.agent.post(format!("{}{path}", self.base));
        let request = request.config().timeout_global(Some(limit)).build();
        self.answer(request.send_json(values))
    }

    fn answer<T: DeserializeOwned>(
        &self,
        response: std::result::Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<T> {
        let service = |e: ureq::Error| Failure(Exit::Service, format!("{}: {e}", self.base));
        let mut response = response.map_err(service)?;
        let success = response.status().is_success();
        let mut body: Value = response.body_mut().read_json().map_err(service)?;
        if !success {
            let error: Error = serde_json::from_value(body["error"].take())
                .map_err(|e| Failure::new(Exit::Service, e))?;
            let exit = match error.kind {
                ErrorKind::UnknownInstrument => Exit::Usage,
                ErrorKind::Rejected => Exit::Rejected,
                ErrorKind::NotCarriedOut => Exit::NotCarriedOut,
            };
            return Err(Failure(exit, error.message));
        }
        serde_json::from_value(body).map_err(|e| Failure::new(Exit::Service, e))
    }
}

/// Otherwise the service would inherit the output of this command, and a
/// program that reads it would wait until the service ends.
#[cfg(windows)]
fn keep_output() {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for handle in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: both functions accept any handle, also a missing one, and
        // only the flag for inheriting changes.
        unsafe { SetHandleInformation(GetStdHandle(handle), HANDLE_FLAG_INHERIT, 0) };
    }
}

fn show<T: Serialize>(options: &Options, value: &T, text: impl FnOnce()) {
    if options.json {
        let json = serde_json::to_string_pretty(value).expect("the result is valid JSON");
        println!("{json}");
    } else {
        text();
    }
}

fn show_instrument(options: &Options, view: &InstrumentView) {
    show(options, view, || print_instrument(view));
}

/// Of an output, or of all outputs of an instrument.
fn show_outputs(options: &Options, views: &Views) {
    show(options, views, || {
        views.as_slice().iter().for_each(print_instrument);
    });
}

/// @relation(INS-018, scope=function)
fn or_unknown(what: &str, value: Option<impl std::fmt::Display>) -> String {
    value.map_or(format!("{what} unknown"), |value| value.to_string())
}

fn print_instrument(view: &InstrumentView) {
    let connection = match view.connection {
        Connection::Connecting => "connecting",
        Connection::Connected => "connected",
        Connection::Lost => "not connected, state unknown",
        Connection::Rejected => "driver rejected, state unknown",
    };
    println!("{} ({}): {connection}", view.name, view.class);
    if let Some(error) = &view.error {
        println!("  {error}");
    }
    let ratings = view.ratings.as_ref();
    let unswitchable = ratings.is_some_and(|ratings| ratings.unswitchable);
    if unswitchable && view.state.is_none() {
        println!("  Output:   may be on, DenLab cannot switch it");
    }
    // @relation(SAF-017, scope=line)
    let together = ratings.map_or(&[][..], |ratings| &ratings.switched_with);
    if !together.is_empty() {
        let address = |output| format!("{}.{output}", view.instrument);
        let others: Vec<_> = together.iter().map(address).collect();
        println!("  Switches: only together with {}", others.join(", "));
    }
    if let Some(state) = &view.state {
        let regulation = state.regulation.as_deref().unwrap_or_default();
        let output = match state.output_on {
            _ if unswitchable => "may be on, DenLab cannot switch it",
            true => "on",
            false => "off",
        };
        println!(
            "{}",
            format!("  Output:   {output} {regulation}").trim_end()
        );
        if let Some(tripped) = &state.tripped {
            println!("  Tripped:  {tripped}");
        }
        if view.class == Class::FunctionGenerator {
            println!("  Signal:   {}", or_unknown("signal", state.signal));
        } else {
            match &state.held {
                Some(held) => println!("  Set:      {held}"),
                None => println!(
                    "  Set:      {}, {}",
                    or_unknown("voltage", state.set_volt.map(Volt)),
                    or_unknown("current", state.set_ampere.map(Ampere))
                ),
            }
            // @relation(INS-023, scope=line)
            if view.class == Class::SourceMeasureUnit && state.at_limit == Some(true) {
                let what = if state.held.is_some() {
                    "voltage"
                } else {
                    "current"
                };
                println!("  Limited:  the {what} has reached its limit");
            }
            println!(
                "  Measured: {}, {}, {}",
                or_unknown("voltage", state.volt.map(Volt)),
                or_unknown("current", state.ampere.map(Ampere)),
                or_unknown("power", state.watt.map(Watt))
            );
            // @relation(INS-022, scope=line)
            let watt = state
                .watt
                .filter(|_| view.class == Class::SourceMeasureUnit);
            if let Some(watt) = watt.filter(|watt| *watt != 0.0) {
                let direction = if watt < 0.0 { "absorbs" } else { "delivers" };
                println!("  Direction: the output {direction} power");
            }
        }
        if state.controls_locked {
            println!(
                "  Controls: locked, \"denlab release {}\" unlocks them",
                view.name
            );
        }
    }
    if view.class.has_output() {
        print_limits(view);
    }
    for warning in &view.warnings {
        println!("  WARNING:  {warning}");
    }
}

fn print_limits(view: &InstrumentView) {
    let limits = &view.limits;
    print!("  Limits:   {}", Volt(limits.volt));
    if let Some(volt) = limits.negative_volt.filter(|volt| *volt > 0.0) {
        print!(", {}", Volt(-volt));
    }
    if let Some(ampere) = limits.ampere {
        print!(", {}", Ampere(ampere));
    }
    if let Some(ampere) = limits
        .ampere_in
        .filter(|_| limits.ampere_in != limits.ampere)
    {
        print!(", {} into +", Ampere(ampere));
    }
    if let Some(watt) = limits.watt {
        print!(", {}", Watt(watt));
    }
    // @relation(SAF-028, scope=line)
    if let Some(volt) = limits.lowest_volt {
        print!(", at least {} while it absorbs power", Volt(volt));
    }
    println!();
    // @relation(INS-031, scope=line)
    if view.class == Class::FunctionGenerator {
        match limits.load_ohm {
            Some(ohm) => println!("  Load:     {}, all voltages are those with it", Ohm(ohm)),
            None => println!("  Load:     not stated, all voltages are those without a load"),
        }
    }
    let ratings = view.ratings.as_ref();
    if let Some(ratings) = ratings.filter(|ratings| !ratings.is_unknown()) {
        println!("  Ratings:  {ratings}");
    }
    if let Some(watt) = view.total_watt {
        println!(
            "  Together: {} for all outputs of the instrument",
            Watt(watt)
        );
    }
    // @relation(SAF-015, SAF-026, scope=line)
    for note in &view.notes {
        println!("  Note:     {note}");
    }
}

fn print_waveforms(waveforms: &Waveforms) {
    let samples = waveforms.channels[0].volt.len();
    println!(
        "{}: {samples} samples, one every {:.6e} s",
        waveforms.instrument, waveforms.sample_interval_second
    );
    for channel in &waveforms.channels {
        let lowest = channel.volt.iter().copied().fold(f32::MAX, f32::min);
        let highest = channel.volt.iter().copied().fold(f32::MIN, f32::max);
        println!(
            "  Channel {}: {lowest:.4} V to {highest:.4} V",
            channel.number
        );
        if channel.clipped {
            println!("  WARNING:  the signal is outside the range, choose a larger scale");
        }
    }
}

fn off_results(options: &Options, results: OffResults) -> Result<()> {
    show(options, &results, || {
        for output in &results.outputs {
            let state = if output.off { "off" } else { "NOT CONFIRMED" };
            println!("{}: {state}, {}", output.name, output.detail);
        }
        for name in &results.not_switchable {
            println!("{name}: NOT SWITCHABLE, the output may still be on");
        }
        for output in &results.not_disconnected {
            println!("Note: the output of {} {}", output.name, output.detail);
        }
    });
    match results.outputs.iter().all(|output| output.off) {
        true => Ok(()),
        // With --json, the results already say it.
        false if options.json => Err(Failure::new(Exit::NotCarriedOut, "")),
        false => Err(Failure::new(
            Exit::NotCarriedOut,
            "at least one output may still be on",
        )),
    }
}
