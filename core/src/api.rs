//! REST and WebSocket interface of the service (`docs/cli.md` lists the
//! addresses).
//!
//! @relation(ARCH-010, scope=file)

use std::future::Future;
use std::net::Ipv4Addr;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::Notify;

use crate::service::{Error, ErrorKind, InstrumentView, OffResult, Service};
use crate::setup::SetupFile;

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
    pub instruments: Vec<InstrumentView>,
}

/// Message on `GET /api/v1/live`.
#[derive(Debug, Serialize, Deserialize)]
pub struct Live {
    pub instruments: Vec<InstrumentView>,
}

/// How often clients get new values at most.
const LIVE_INTERVAL: Duration = Duration::from_millis(100);
/// Without a change, they get a message after this time anyway. So they notice
/// if the service hangs.
const LIVE_REPEAT: Duration = Duration::from_millis(500);

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetValues {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volt: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ampere: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OffResults {
    pub outputs: Vec<OffResult>,
}

#[derive(Clone)]
struct App {
    service: Arc<Service>,
    stop: Arc<Notify>,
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

/// What is connected to what: part of the setup that the web UI draws.
///
/// @relation(MOD-010, scope=function)
async fn setup(State(app): State<App>) -> Json<serde_json::Value> {
    let setup = &app.service.setup.setup;
    Json(json!({ "dut": setup.dut, "connections": setup.connections }))
}

async fn status(State(app): State<App>) -> Json<Status> {
    Json(Status {
        service: info(&app.service),
        instruments: app.service.status().await,
    })
}

async fn status_of(State(app): State<App>, Path(name): Path<String>) -> View {
    app.service.status_of(&name).await.map(Json)
}

async fn read(State(app): State<App>, Path(name): Path<String>) -> View {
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

async fn on(State(app): State<App>, Path(name): Path<String>) -> View {
    complete(async move { app.service.switch_on(&name).await })
        .await
        .map(Json)
}

async fn off(State(app): State<App>, Path(name): Path<String>) -> View {
    complete(async move { app.service.switch_off_one(&name).await })
        .await
        .map(Json)
}

async fn release(State(app): State<App>, Path(name): Path<String>) -> View {
    complete(async move { app.service.release(&name).await })
        .await
        .map(Json)
}

async fn all_off(State(app): State<App>) -> Json<OffResults> {
    let outputs = complete(async move { app.service.all_outputs_off().await }).await;
    Json(OffResults { outputs })
}

async fn stop(State(app): State<App>) -> Json<OffResults> {
    let outputs = complete(async move {
        let outputs = app.service.stop().await;
        app.stop.notify_one();
        outputs
    })
    .await;
    Json(OffResults { outputs })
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
                let live = Live { instruments: service.views() };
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
        .route("/api/v1/stop", post(stop))
        .route("/api/v1/instruments/{name}", get(status_of))
        .route("/api/v1/instruments/{name}/read", post(read))
        .route("/api/v1/instruments/{name}/set", post(set))
        .route("/api/v1/instruments/{name}/on", post(on))
        .route("/api/v1/instruments/{name}/off", post(off))
        .route("/api/v1/instruments/{name}/release", post(release));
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
    let stop = Arc::new(Notify::new());
    let app = App {
        service: service.clone(),
        stop: stop.clone(),
    };
    let server = tokio::spawn(async move {
        let stopped = stop.clone();
        axum::serve(listener, router(app, web))
            .with_graceful_shutdown(async move { stopped.notified().await })
            .await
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
    for output in off.iter().filter(|output| !output.off) {
        eprintln!("{}: {}", output.name, output.detail);
    }
    // Answers to requests that are still running.
    let _ = tokio::time::timeout(Duration::from_millis(100), &mut server).await;
    Ok(off.iter().all(|output| output.off))
}
