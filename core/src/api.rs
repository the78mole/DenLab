//! REST and WebSocket interface of the service (`docs/cli.md` lists the
//! addresses).
//!
//! @relation(ARCH-010, scope=file)

use std::future::Future;
use std::io::{BufWriter, Write};
use std::net::Ipv4Addr;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::{mpsc, watch};

use crate::capture::{Capture, Waveforms};
use crate::held::Hold;
use crate::player::{Progress, TestCheck, TestRun};
use crate::recording::{self, Entry, Format, Running};
use crate::report;
use crate::service::{rejected, Error, ErrorKind, InstrumentView, OffResults, Service, Views};
use crate::session;
use crate::setup::SetupFile;
use crate::signal::{Generate, MAX_SAMPLES};
use crate::test_file::Test;
use crate::test_store::{self, Changed, Stored};

/// Answer to `GET /api/v1/service`. The command line recognises by it that it
/// speaks to DenLab.
#[derive(Debug, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub name: String,
    pub version: String,
    pub pid: u32,
    /// Path of the setup file.
    pub setup: PathBuf,
    /// The file has changed since the service has read it.
    pub setup_changed: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Status {
    pub service: ServiceInfo,
    /// `null` if nothing is recorded.
    pub recording: Option<Running>,
    pub instruments: Vec<InstrumentView>,
}

/// Message on `GET /api/v1/live`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Live {
    pub recording: Option<Running>,
    /// The test that is running, or the last one.
    pub test: Option<TestRun>,
    pub instruments: Vec<InstrumentView>,
}

/// Answer to `GET /api/v1/recordings`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Recordings {
    pub running: Option<Running>,
    /// With the one that is running, the newest first.
    pub recordings: Vec<Entry>,
}

/// How often clients get new values at most.
const LIVE_INTERVAL: Duration = Duration::from_millis(100);
/// Without a change, they get a message after this time anyway. So they notice
/// if the service hangs.
const LIVE_REPEAT: Duration = Duration::from_millis(500);

/// How long the service waits for requests that are running when it stops.
const LAST_REQUESTS: Duration = Duration::from_secs(2);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetValues {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ampere: Option<f64>,
}

#[derive(Clone)]
struct App {
    service: Arc<Service>,
    stop: Arc<watch::Sender<bool>>,
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let status = match self.kind {
            ErrorKind::UnknownInstrument => StatusCode::NOT_FOUND,
            ErrorKind::Rejected => StatusCode::UNPROCESSABLE_ENTITY,
            ErrorKind::NotCarriedOut => StatusCode::BAD_GATEWAY,
        };
        (status, Json(json!({ "error": self }))).into_response()
    }
}

/// Runs a request to its end, even if the client goes away in the middle.
async fn complete<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> T {
    tokio::spawn(work)
        .await
        .expect("the request does not panic")
}

type View = Result<Json<InstrumentView>, Error>;
/// Of an output, or of all outputs of an instrument.
type ViewsOf = Result<Json<Views>, Error>;

fn info(service: &Service) -> ServiceInfo {
    let setup = &service.setup;
    ServiceInfo {
        name: "denlab".into(),
        version: crate::VERSION.into(),
        pid: std::process::id(),
        setup: setup.path.clone(),
        setup_changed: std::fs::read_to_string(&setup.path).ok().as_ref() != Some(&setup.text),
    }
}

async fn service_info(State(app): State<App>) -> Json<ServiceInfo> {
    Json(info(&app.service))
}

/// The parts and what is connected to what: part of the setup that the web UI draws.
///
/// @relation(MOD-010, scope=function)
async fn setup(State(app): State<App>) -> Json<serde_json::Value> {
    let setup = &app.service.setup.setup;
    Json(json!({
        "station": setup.station,
        "adapter": setup.adapter,
        "dut": setup.dut,
        "connections": setup.connections,
    }))
}

async fn status(State(app): State<App>) -> Json<Status> {
    Json(Status {
        service: info(&app.service),
        recording: app.service.recording(),
        instruments: app.service.status().await,
    })
}

async fn status_of(State(app): State<App>, Path(name): Path<String>) -> ViewsOf {
    app.service.status_of(&name).await.map(Json)
}

async fn read(State(app): State<App>, Path(name): Path<String>) -> ViewsOf {
    app.service.read_now(&name).await.map(Json)
}

async fn set(
    State(app): State<App>,
    Path(name): Path<String>,
    Json(values): Json<SetValues>,
) -> View {
    complete(async move { app.service.set(&name, values.volt, values.ampere).await })
        .await
        .map(Json)
}

async fn hold(State(app): State<App>, Path(name): Path<String>, Json(wanted): Json<Hold>) -> View {
    complete(async move { app.service.hold(&name, wanted).await })
        .await
        .map(Json)
}

async fn on(State(app): State<App>, Path(name): Path<String>) -> View {
    complete(async move { app.service.switch_on(&name).await })
        .await
        .map(Json)
}

async fn off(State(app): State<App>, Path(name): Path<String>) -> ViewsOf {
    complete(async move { app.service.switch_off_one(&name).await })
        .await
        .map(Json)
}

async fn release(State(app): State<App>, Path(name): Path<String>) -> ViewsOf {
    complete(async move { app.service.release(&name).await })
        .await
        .map(Json)
}

/// @relation(INS-031, scope=function)
async fn generate(
    State(app): State<App>,
    Path(name): Path<String>,
    Json(signal): Json<Generate>,
) -> View {
    complete(async move { app.service.generate(&name, &signal).await })
        .await
        .map(Json)
}

/// @relation(INS-025, scope=function)
async fn capture(
    State(app): State<App>,
    Path(name): Path<String>,
    Json(settings): Json<Capture>,
) -> Result<Json<Waveforms>, Error> {
    complete(async move { app.service.capture(&name, &settings).await })
        .await
        .map(Json)
}

async fn all_off(State(app): State<App>) -> Json<OffResults> {
    Json(complete(async move { app.service.all_outputs_off().await }).await)
}

async fn stop(State(app): State<App>) -> Json<OffResults> {
    let results = complete(async move {
        let results = app.service.stop().await;
        app.stop.send_replace(true);
        results
    })
    .await;
    Json(results)
}

async fn start_recording(State(app): State<App>) -> Result<Json<Running>, Error> {
    complete(async move { app.service.start_recording().await })
        .await
        .map(Json)
}

async fn stop_recording(State(app): State<App>) -> Result<Json<Running>, Error> {
    complete(async move { app.service.stop_recording().await })
        .await
        .map(Json)
}

/// The test that is running, or the last one. `null` if there was none.
async fn test_state(State(app): State<App>) -> Json<Option<TestRun>> {
    Json(app.service.player.view())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StopTest {
    /// Number of the test. Without it, the one that is running.
    id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartTest {
    /// Real instruments are allowed.
    #[serde(default)]
    real: bool,
}

async fn start_test(
    State(app): State<App>,
    Query(options): Query<StartTest>,
    Json(test): Json<Test>,
) -> Result<Json<TestRun>, Error> {
    complete(async move { app.service.start_test(test, options.real).await })
        .await
        .map(Json)
}

/// The result of the last test as a file.
///
/// @relation(TST-021, scope=function)
async fn test_report(
    State(app): State<App>,
    Path((id, format)): Path<(u64, report::Format)>,
) -> Response {
    let run = app.service.player.view();
    let ended = |run: &TestRun| run.id == id && run.progress != Progress::Running;
    let Some(run) = run.filter(ended) else {
        let message = "there is only a report of the last test, after its end";
        return (StatusCode::NOT_FOUND, message).into_response();
    };
    let (content_type, end) = match format {
        report::Format::Junit => ("application/xml", "xml"),
        report::Format::Html => ("text/html; charset=utf-8", "html"),
    };
    let time = run.started.replace([':', '.'], "-");
    let name = format!("attachment; filename=\"denlab-test-{time}.{end}\"");
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CONTENT_DISPOSITION, name.as_str()),
            (header::CACHE_CONTROL, "no-store"),
        ],
        format.report(&run),
    )
        .into_response()
}

async fn stop_test(
    State(app): State<App>,
    Query(options): Query<StopTest>,
) -> Result<Json<TestRun>, Error> {
    complete(async move { app.service.stop_test(options.id).await })
        .await
        .map(Json)
}

/// Reads or writes files without holding up other requests.
async fn with_files<T: Send + 'static>(
    app: App,
    work: impl FnOnce(&Service, &FilePath) -> Result<T, Error> + Send + 'static,
) -> Result<Json<T>, Error> {
    let work = move || work(&app.service, &test_store::folder(&app.service.setup.path));
    let result = tokio::task::spawn_blocking(work).await;
    result.expect("reading files does not panic").map(Json)
}

async fn tests(State(app): State<App>) -> Result<Json<Vec<String>>, Error> {
    with_files(app, |_, folder| test_store::list(folder)).await
}

async fn read_test(
    State(app): State<App>,
    Path(name): Path<String>,
) -> Result<Json<Stored>, Error> {
    let read = move |service: &Service, folder: &FilePath| {
        test_store::read(folder, &name, &service.setup.setup)
    };
    with_files(app, read).await
}

async fn write_test(
    State(app): State<App>,
    Path(name): Path<String>,
    Json(new): Json<Changed>,
) -> Result<Json<Stored>, Error> {
    let write = move |service: &Service, folder: &FilePath| {
        test_store::write(folder, &name, new, &service.setup.setup)
    };
    with_files(app, write).await
}

/// @relation(TST-034, TST-035, scope=function)
async fn check_test(State(app): State<App>, Json(test): Json<Test>) -> Json<TestCheck> {
    Json(app.service.check_test(&test).await)
}

/// Makes a test of a recording, without saving it.
///
/// @relation(TST-005, scope=function)
async fn recorded_test(
    State(app): State<App>,
    Path(id): Path<String>,
) -> Result<Json<serde_json::Value>, Error> {
    let convert = move |service: &Service, _: &FilePath| {
        if service.recording().is_some_and(|running| running.id == id) {
            return Err(rejected("the recording is still running"));
        }
        let file = recording::open(&recording::folder(&service.state_dir), &id)
            .map_err(|e| rejected(format!("the recording cannot be read: {e}")))?;
        let (test, notes) = session::to_test(file).map_err(rejected)?;
        Ok(json!({ "test": test, "notes": notes }))
    };
    with_files(app, convert).await
}

/// Why a recording cannot be read.
fn unreadable(error: std::io::Error) -> Response {
    let status = match error.kind() {
        std::io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    let message = format!("the recording cannot be read: {error}");
    (status, message).into_response()
}

async fn recordings(State(app): State<App>) -> Response {
    let running = app.service.recording();
    let folder = recording::folder(&app.service.state_dir);
    let read = tokio::task::spawn_blocking(move || recording::list(&folder)).await;
    match read.expect("listing recordings does not panic") {
        Ok(recordings) => Json(Recordings {
            running,
            recordings,
        })
        .into_response(),
        Err(error) => unreadable(error),
    }
}

/// Sends a recording piece by piece, because it may be long.
///
/// @relation(OPS-006, scope=function)
async fn download(State(app): State<App>, Path((id, format)): Path<(String, Format)>) -> Response {
    let folder = recording::folder(&app.service.state_dir);
    let file = match recording::open(&folder, &id) {
        Ok(file) => file,
        Err(error) => return unreadable(error),
    };
    let (sender, receiver) = mpsc::channel(4);
    tokio::task::spawn_blocking(move || {
        let mut out = BufWriter::with_capacity(1 << 16, Pieces(sender.clone()));
        let result = recording::export(file, format, &mut out).and_then(|()| out.flush());
        if let Err(error) = result {
            // Breaks off, so that the browser does not take it as complete.
            let _ = sender.blocking_send(Err(error));
        }
    });
    let pieces = futures_util::stream::unfold(receiver, |mut receiver| async {
        receiver.recv().await.map(|piece| (piece, receiver))
    });
    let content_type = match format {
        Format::Json => "application/json",
        Format::Csv => "text/csv; charset=utf-8",
    };
    let name = format!("attachment; filename=\"denlab-{id}.{format}\"");
    (
        [
            (header::CONTENT_TYPE, content_type),
            (header::CONTENT_DISPOSITION, name.as_str()),
            (header::CACHE_CONTROL, "no-store"),
        ],
        Body::from_stream(pieces),
    )
        .into_response()
}

/// Passes on what is written to it.
struct Pieces(mpsc::Sender<std::io::Result<Vec<u8>>>);

impl Write for Pieces {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        // The client has gone away.
        let gone = |_| std::io::ErrorKind::BrokenPipe;
        self.0.blocking_send(Ok(data.to_vec())).map_err(gone)?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Sends the state of all instruments whenever it has changed.
///
/// @relation(ARCH-010, OPS-005, scope=function)
async fn live(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.on_upgrade(move |socket| send_live(app.service, socket))
}

async fn send_live(service: Arc<Service>, mut socket: WebSocket) {
    let mut interval = tokio::time::interval(LIVE_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last = (String::new(), tokio::time::Instant::now());
    loop {
        tokio::select! {
            _ = interval.tick() => {
                let live = Live {
                    recording: service.recording(),
                    test: service.player.view(),
                    instruments: service.views(),
                };
                let text = serde_json::to_string(&live).expect("a view is valid JSON");
                if text == last.0 && last.1.elapsed() < LIVE_REPEAT {
                    continue;
                }
                last = (text.clone(), tokio::time::Instant::now());
                if socket.send(Message::Text(text.into())).await.is_err() {
                    return;
                }
            }
            // Clients send nothing. This notices when they go away.
            message = socket.recv() => {
                if !matches!(message, Some(Ok(_))) {
                    return;
                }
            }
        }
    }
}

/// Files of the web UI.
///
/// @relation(ARCH-003, OPS-003, scope=function)
async fn web_file(request: Request) -> Response {
    // Older browsers do not count the WebSocket as part of 'self'.
    // `only_local` has checked the host.
    let host = request.headers().get(header::HOST);
    let host = host.and_then(|host| host.to_str().ok()).unwrap_or_default();
    let policy =
        format!("default-src 'self'; connect-src 'self' ws://{host}; frame-ancestors 'none'");
    let name = request.uri().path().trim_start_matches('/');
    let name = if name.is_empty() { "index.html" } else { name };
    match crate::web::file(name) {
        Some(content) => (
            [
                (
                    header::CONTENT_TYPE,
                    crate::web::content_type(name).to_string(),
                ),
                (header::CACHE_CONTROL, "no-cache".into()),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
                // Another page must not show the UI in a frame and lead the
                // user to click on something in it.
                (header::X_FRAME_OPTIONS, "DENY".into()),
                (header::CONTENT_SECURITY_POLICY, policy),
            ],
            content,
        )
            .into_response(),
        None if name == "index.html" => {
            let message = "This program does not contain the web UI.";
            (StatusCode::NOT_FOUND, message).into_response()
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Rejects requests that a foreign web page in the browser of the user could
/// send: it has another `Origin` than the service, and one that redirects its
/// own name to this computer has a foreign `Host`.
///
/// @relation(SAF-020, scope=function)
async fn only_local(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .unwrap_or_default();
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    let own = format!("http://{host}");
    let foreign = headers
        .get_all(header::ORIGIN)
        .iter()
        .any(|origin| origin.as_bytes() != own.as_bytes());
    if !matches!(name, "127.0.0.1" | "localhost") || foreign {
        let message = "only programs on this computer may use the service";
        return (StatusCode::FORBIDDEN, message).into_response();
    }
    next.run(request).await
}

fn router(app: App, web: bool) -> Router {
    let router = Router::new()
        .route("/api/v1/live", get(live))
        .route("/api/v1/service", get(service_info))
        .route("/api/v1/setup", get(setup))
        .route("/api/v1/status", get(status))
        .route("/api/v1/all-off", post(all_off))
        .route("/api/v1/recordings", get(recordings))
        .route("/api/v1/recordings/start", post(start_recording))
        .route("/api/v1/recordings/stop", post(stop_recording))
        .route("/api/v1/recordings/{id}/test", get(recorded_test))
        .route("/api/v1/recordings/{id}/{format}", get(download))
        .route("/api/v1/test/{id}/{format}", get(test_report))
        .route("/api/v1/tests", get(tests))
        .route("/api/v1/tests/{name}", get(read_test).put(write_test))
        .route("/api/v1/test/check", post(check_test))
        .route("/api/v1/test", get(test_state))
        .route("/api/v1/test/start", post(start_test))
        .route("/api/v1/test/stop", post(stop_test))
        .route("/api/v1/stop", post(stop))
        .route("/api/v1/instruments/{name}", get(status_of))
        .route("/api/v1/instruments/{name}/read", post(read))
        .route("/api/v1/instruments/{name}/set", post(set))
        .route("/api/v1/instruments/{name}/hold", post(hold))
        .route("/api/v1/instruments/{name}/on", post(on))
        .route("/api/v1/instruments/{name}/off", post(off))
        .route("/api/v1/instruments/{name}/release", post(release))
        // Every sample can have about 25 characters as JSON.
        .route(
            "/api/v1/instruments/{name}/generate",
            post(generate).layer(DefaultBodyLimit::max(32 * MAX_SAMPLES)),
        )
        .route("/api/v1/instruments/{name}/capture", post(capture));
    let router = match web {
        true => router.fallback(get(web_file)),
        false => router,
    };
    router
        .layer(middleware::from_fn(only_local))
        .with_state(app)
}

/// Waits for Ctrl+C or for the system to end the program.
async fn signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = signal(SignalKind::terminate())?;
        let mut hangup = signal(SignalKind::hangup())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = terminate.recv() => {}
            _ = hangup.recv() => {}
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows;
        let (mut close, mut shutdown) = (windows::ctrl_close()?, windows::ctrl_shutdown()?);
        let mut interrupt = windows::ctrl_break()?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result?,
            _ = close.recv() => {}
            _ = shutdown.recv() => {}
            _ = interrupt.recv() => {}
        }
    }
    Ok(())
}

/// Runs the service until it is stopped. Returns whether all outputs were
/// switched off.
///
/// @relation(ARCH-013, SAF-013, SAF-020, scope=function)
pub async fn serve(
    setup: &FilePath,
    port: u16,
    state_dir: PathBuf,
    web: bool,
) -> Result<bool, Box<dyn std::error::Error>> {
    let setup = SetupFile::read(setup)?;
    // First of all: it fails if a service is already running, and then no
    // driver may start.
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(|e| format!("port {port} on this computer is not available: {e}"))?;
    let service = Service::start(setup, state_dir).await?;
    let address = listener.local_addr()?;
    eprintln!(
        "DenLab {} at http://{address} with {}",
        crate::VERSION,
        service.setup.path.display()
    );
    let stop = Arc::new(watch::Sender::new(false));
    let app = App {
        service: service.clone(),
        stop: stop.clone(),
    };
    let server = tokio::spawn(async move {
        let stopped = |mut stop: watch::Receiver<bool>| async move {
            let _ = stop.wait_for(|stop| *stop).await;
        };
        let requests = axum::serve(listener, router(app, web))
            .with_graceful_shutdown(stopped(stop.subscribe()));
        tokio::select! {
            result = requests => result,
            // A download that nobody continues must not keep the service.
            _ = async {
                stopped(stop.subscribe()).await;
                tokio::time::sleep(LAST_REQUESTS).await;
            } => Ok(()),
        }
    });
    tokio::pin!(server);
    let off = tokio::select! {
        // Stopped by a request, which has switched off and reported it.
        result = &mut server => {
            result??;
            return Ok(true);
        }
        result = signal() => {
            result?;
            eprintln!("Switching off all outputs");
            service.stop().await
        }
    };
    for output in off.outputs.iter().filter(|output| !output.off) {
        eprintln!("{}: {}", output.name, output.detail);
    }
    // Answers to requests that are still running.
    let _ = tokio::time::timeout(Duration::from_millis(100), &mut server).await;
    Ok(off.outputs.iter().all(|output| output.off))
}
