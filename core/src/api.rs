//! REST interface of the service (`docs/cli.md` lists the addresses).
//!
//! @relation(ARCH-010, scope=file)

use std::future::Future;
use std::net::Ipv4Addr;
use std::path::{Path as FilePath, PathBuf};
use std::sync::Arc;
use std::time::Duration;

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

/// Rejects requests that a web page in the browser of the user could send: a
/// foreign page has an `Origin`, and one that redirects its own name to this
/// computer has a foreign `Host`.
///
/// @relation(SAF-020, scope=function)
async fn only_local(request: Request, next: Next) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|host| host.to_str().ok())
        .unwrap_or_default();
    let name = host.rsplit_once(':').map_or(host, |(name, _)| name);
    if !matches!(name, "127.0.0.1" | "localhost") || headers.contains_key(header::ORIGIN) {
        let message = "only programs on this computer may use the service";
        return (StatusCode::FORBIDDEN, message).into_response();
    }
    next.run(request).await
}

fn router(app: App) -> Router {
    Router::new()
        .route("/api/v1/service", get(service_info))
        .route("/api/v1/status", get(status))
        .route("/api/v1/all-off", post(all_off))
        .route("/api/v1/stop", post(stop))
        .route("/api/v1/instruments/{name}", get(status_of))
        .route("/api/v1/instruments/{name}/read", post(read))
        .route("/api/v1/instruments/{name}/set", post(set))
        .route("/api/v1/instruments/{name}/on", post(on))
        .route("/api/v1/instruments/{name}/off", post(off))
        .route("/api/v1/instruments/{name}/release", post(release))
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
        axum::serve(listener, router(app))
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
