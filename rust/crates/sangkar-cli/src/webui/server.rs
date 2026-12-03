//! The WebUI HTTP transport: one loopback listener that serves the bundled dashboard and the
//! `/webui/api` JSON contract from the same origin. It owns the listener, the admission gate and the
//! shutdown order. [`WebUiApi`] owns every route decision behind it.
//!
//! # Closing
//!
//! [`ReportServer::close`] stops accepting, lets open connections finish, then takes every admission
//! permit. A handler future dropped by a client disconnect can leave its blocking call running, and
//! that call still holds its permit, so taking them all is what proves no operation is left when the
//! daemon releases its lock. The listener is owned by the serve task and drops when that task ends,
//! which `close` waits for.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener as StdTcpListener};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{ALLOW, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HOST, ORIGIN};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use serde_json::Value;
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinHandle;

use sangkar_core::config::AppConfig;
use sangkar_core::errors::AppError;
use sangkar_core::log;
use sangkar_daemon::main::ReportServer;
use sangkar_daemon::types::ReportAddress;
use sangkar_tools::index::manifest::NAME as INDEX_TOOL;

use super::WebUiApi;
use super::api::{ApiError, GRAPH_ALIAS_PREFIX, MAX_BODY_BYTES, Response as ApiResponse};
use super::assets::{self, Served};

const API_PREFIX: &str = "/webui/api/";
/// A client that stops sending a body cannot hold an admission slot past this.
const READ_DEADLINE: Duration = Duration::from_secs(10);
/// Every API operation holds one of these. Requests past the bound get 503 instead of queueing.
const MAX_IN_FLIGHT: u32 = 4;
const WORKER_THREADS: usize = 2;
const TEXT_PLAIN: &str = "text/plain; charset=utf-8";
const NO_BUNDLE: &str =
    "WebUI assets are not bundled in this build. Build with --features webui-assets.";

/// The listener's address, parsed to a literal. `localhost` is spelled as a name by callers, but
/// binds the IPv4 loopback so no DNS lookup can change the answer between check and bind.
fn loopback_ip(host: &str) -> Option<IpAddr> {
    match host {
        "127.0.0.1" | "localhost" => Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        "::1" => Some(IpAddr::V6(Ipv6Addr::LOCALHOST)),
        _ => None,
    }
}

/// The `Host` value a request must carry: the caller's spelling and the bound port, bracketed for IPv6.
fn authority(host: &str, port: u16) -> String {
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// State every request handler reads. The API handle is shared with the blocking calls it spawns.
struct Shared {
    api: Arc<WebUiApi>,
    authority: String,
    origin: String,
    /// Bounds every operation that reaches the API.
    general: Arc<Semaphore>,
    /// One `index` run at a time, because it writes the published index.
    index: Arc<Semaphore>,
}

pub struct WebUiServer {
    startup: AppConfig,
    running: Option<Running>,
}

struct Running {
    runtime: Runtime,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
    shared: Arc<Shared>,
}

impl WebUiServer {
    #[must_use]
    pub fn new(startup: AppConfig) -> Self {
        Self {
            startup,
            running: None,
        }
    }
}

impl ReportServer for WebUiServer {
    fn start(&mut self, host: &str, port: u16) -> Result<ReportAddress, AppError> {
        if self.running.is_some() {
            return Err(AppError::internal("WebUI server already started"));
        }
        let ip = loopback_ip(host).ok_or_else(|| {
            AppError::internal(format!("WebUI server binds loopback only, not \"{host}\""))
        })?;
        let listener = StdTcpListener::bind((ip, port)).map_err(|error| {
            AppError::internal(format!("could not bind {host}:{port}: {error}"))
        })?;
        listener
            .set_nonblocking(true)
            .map_err(|error| AppError::internal(error.to_string()))?;
        // Read back before anything is shared: `port: 0` is only an address once the kernel answers.
        let bound = listener
            .local_addr()
            .map_err(|error| AppError::internal(error.to_string()))?
            .port();
        let runtime = Builder::new_multi_thread()
            .worker_threads(WORKER_THREADS)
            .thread_name("sangkar-webui")
            .enable_all()
            .build()
            .map_err(|error| AppError::internal(error.to_string()))?;
        let authority = authority(host, bound);
        let shared = Arc::new(Shared {
            api: Arc::new(WebUiApi::new(self.startup.clone())),
            origin: format!("http://{authority}"),
            authority,
            general: Arc::new(Semaphore::new(MAX_IN_FLIGHT as usize)),
            index: Arc::new(Semaphore::new(1)),
        });
        let (stop, stopped) = oneshot::channel();
        let task = {
            // Enter the runtime so the std listener registers with its reactor.
            let _entered = runtime.enter();
            let listener = TcpListener::from_std(listener)
                .map_err(|error| AppError::internal(error.to_string()))?;
            runtime.spawn(serve(listener, Arc::clone(&shared), stopped))
        };
        let url = format!("http://{}/", shared.authority);
        log::info(
            "WebUI server listening",
            &[
                ("url", Value::String(url.clone())),
                ("port", Value::from(bound)),
            ],
        );
        self.running = Some(Running {
            runtime,
            stop,
            task,
            shared,
        });
        Ok(ReportAddress {
            url,
            host: host.to_owned(),
            port: bound,
        })
    }

    fn close(&mut self) {
        let Some(Running {
            runtime,
            stop,
            task,
            shared,
        }) = self.running.take()
        else {
            return;
        };
        let _ = stop.send(());
        // Drain on the runtime and wait on a std channel. `block_on` would panic when the daemon's
        // shutdown runs inside another Tokio context, and a runtime cannot be dropped there either.
        let (drained, done) = std::sync::mpsc::channel();
        runtime.spawn(async move {
            let _ = task.await;
            // Holding every slot means no operation admitted before the stop is still running.
            let _all = shared.general.acquire_many(MAX_IN_FLIGHT).await;
            let _ = drained.send(());
        });
        let _ = done.recv();
        runtime.shutdown_background();
    }
}

impl Drop for WebUiServer {
    fn drop(&mut self) {
        ReportServer::close(self);
    }
}

async fn serve(listener: TcpListener, shared: Arc<Shared>, stopped: oneshot::Receiver<()>) {
    let app = Router::new().fallback(dispatch).with_state(shared);
    let result = axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = stopped.await;
        })
        .await;
    if let Err(error) = result {
        log::warn(
            "WebUI server stopped with an error",
            &[("error", Value::String(error.to_string()))],
        );
    }
}

async fn dispatch(State(shared): State<Arc<Shared>>, request: Request) -> Response {
    let (parts, body) = request.into_parts();
    // Checked before routing, so a rebound name never reaches a handler.
    if single_header(&parts.headers, &HOST) != Some(shared.authority.as_str()) {
        return api_error(ApiError::InvalidArgument);
    }
    let path = parts.uri.path();
    if path.starts_with(API_PREFIX) || path.starts_with(GRAPH_ALIAS_PREFIX) {
        return api_request(&shared, parts, body).await;
    }
    static_request(&parts.method, parts.uri.path())
}

fn static_request(method: &Method, path: &str) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return api_error(ApiError::MethodNotAllowed { allow: "GET, HEAD" });
    }
    let head = method == Method::HEAD;
    if path == "/healthz" {
        return raw(200, TEXT_PLAIN, "no-store", None, Body::from("ok"));
    }
    match assets::serve(path) {
        Served::Unavailable => raw(503, TEXT_PLAIN, "no-store", None, Body::from(NO_BUNDLE)),
        Served::Found(asset) => raw(
            200,
            asset.content_type,
            "no-cache",
            None,
            if head {
                Body::empty()
            } else {
                Body::from(asset.body)
            },
        ),
        Served::NotFound => api_error(ApiError::NotFound),
    }
}

async fn api_request(shared: &Shared, parts: Parts, body: Body) -> Response {
    let headers = &parts.headers;
    // Origin is what stops a cross-site form or script from writing through the loopback listener.
    if parts.method == Method::POST
        && (single_header(headers, &ORIGIN) != Some(shared.origin.as_str()) || !is_json(headers))
    {
        return api_error(ApiError::InvalidArgument);
    }
    if declared_length(headers).is_some_and(|length| length > MAX_BODY_BYTES) {
        return api_error(ApiError::BodyTooLarge);
    }
    let index = parts.method == Method::POST && is_index_run(parts.uri.path());
    let Ok(general) = Arc::clone(&shared.general).try_acquire_owned() else {
        return api_error(ApiError::Busy);
    };
    let index_permit = if index {
        match Arc::clone(&shared.index).try_acquire_owned() {
            Ok(permit) => Some(permit),
            Err(_) => return api_error(ApiError::Busy),
        }
    } else {
        None
    };
    let bytes = match read_body(body).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let method = parts.method.as_str().to_owned();
    let target = parts
        .uri
        .path_and_query()
        .map_or("/", |value| value.as_str())
        .to_owned();
    let api = Arc::clone(&shared.api);
    let result = tokio::task::spawn_blocking(move || {
        // The permits move into the blocking call so they stay held until it returns, even after the
        // client has gone and this future was dropped.
        let _permits = (general, index_permit);
        api.handle(&method, &target, &bytes)
    })
    .await;
    match result {
        Ok(response) => from_api(response),
        Err(_) => api_error(ApiError::Internal),
    }
}

/// Reads at most [`MAX_BODY_BYTES`] before the deadline. Oversize is 413. Anything else is 400.
async fn read_body(body: Body) -> Result<Vec<u8>, Response> {
    let read =
        tokio::time::timeout(READ_DEADLINE, Limited::new(body, MAX_BODY_BYTES).collect()).await;
    match read {
        Ok(Ok(collected)) => Ok(collected.to_bytes().to_vec()),
        Ok(Err(error)) if error.downcast_ref::<LengthLimitError>().is_some() => {
            Err(api_error(ApiError::BodyTooLarge))
        }
        Ok(Err(_)) | Err(_) => Err(api_error(ApiError::InvalidArgument)),
    }
}

/// `POST /webui/api/projects/<id>/tools/index`, the one route that writes the published index.
fn is_index_run(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(API_PREFIX) else {
        return false;
    };
    matches!(
        rest.split('/').collect::<Vec<_>>().as_slice(),
        ["projects", _, "tools", tool] if *tool == INDEX_TOOL
    )
}

/// The value of a header that appears exactly once. Duplicates are refused, not guessed at.
fn single_header<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    match (values.next(), values.next()) {
        (Some(value), None) => value.to_str().ok(),
        _ => None,
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    single_header(headers, &CONTENT_TYPE)
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
}

fn declared_length(headers: &HeaderMap) -> Option<usize> {
    headers.get(CONTENT_LENGTH)?.to_str().ok()?.parse().ok()
}

fn api_error(error: ApiError) -> Response {
    from_api(ApiResponse::error(error))
}

fn from_api(response: ApiResponse) -> Response {
    raw(
        response.status,
        response.content_type,
        response.cache_control,
        response.allow,
        Body::from(response.body.to_string()),
    )
}

fn raw(
    status: u16,
    content_type: &'static str,
    cache_control: &'static str,
    allow: Option<&'static str>,
    body: Body,
) -> Response {
    let mut response = Response::new(body);
    *response.status_mut() =
        StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let headers = response.headers_mut();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
    if let Some(allow) = allow {
        headers.insert(ALLOW, HeaderValue::from_static(allow));
    }
    response
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;
    use std::{fs, process, thread};

    use sangkar_core::config::load_config;

    use super::*;

    const INDEX_PATH: &str = "/webui/api/projects/none/tools/index";

    /// Removes the scratch tree a fixture created, on every exit path of a test.
    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn fixture() -> (Scratch, AppConfig) {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "sangkar-webui-server-{}-{}",
            process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let home = root.join("home");
        fs::create_dir_all(&home).unwrap();
        let config = load_config(
            &[
                format!("--repo-root={}", root.join("launch").display()),
                format!("--data-dir={}", root.join("data").display()),
            ],
            &|name| match name {
                "HOME" | "SANGKAR_HOME" => Some(home.display().to_string()),
                "SANGKAR_TELEMETRY" => Some("off".to_owned()),
                _ => None,
            },
            &root,
        )
        .unwrap();
        (Scratch(root), config)
    }

    fn start(config: AppConfig, host: &str) -> (WebUiServer, ReportAddress) {
        let mut server = WebUiServer::new(config);
        let address = server.start(host, 0).unwrap();
        (server, address)
    }

    fn shared(server: &WebUiServer) -> Arc<Shared> {
        Arc::clone(&server.running.as_ref().unwrap().shared)
    }

    /// Writes raw bytes and returns the status and the full response text. A write the server cut
    /// short is tolerated, because the response it sent before closing is what each case asserts.
    fn exchange(port: u16, request: &[u8]) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let _ = stream.write_all(request);
        let mut raw = Vec::new();
        let _ = stream.read_to_end(&mut raw);
        let text = String::from_utf8_lossy(&raw).into_owned();
        let status = text
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse().ok())
            .unwrap_or(0);
        (status, text)
    }

    fn get(host: &str, path: &str) -> String {
        format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n")
    }

    fn post(host: &str, origin: &str, content_type: &str, body: &str) -> String {
        post_to(INDEX_PATH, host, origin, content_type, body)
    }

    fn post_to(path: &str, host: &str, origin: &str, content_type: &str, body: &str) -> String {
        format!(
            "POST {path} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn ephemeral_address_is_read_back_and_serves_healthz() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        assert_ne!(port, 0);
        assert_eq!(address.url, format!("http://127.0.0.1:{port}/"));
        let (status, text) = exchange(
            port,
            get(&format!("127.0.0.1:{port}"), "/healthz").as_bytes(),
        );
        assert_eq!(status, 200);
        assert!(text.ends_with("ok"));
        server.close();
    }

    #[test]
    fn host_must_be_the_advertised_authority() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "localhost");
        let port = address.port;
        assert_eq!(address.url, format!("http://localhost:{port}/"));
        let accepted = exchange(
            port,
            get(&format!("localhost:{port}"), "/healthz").as_bytes(),
        )
        .0;
        // The socket is 127.0.0.1, but the advertised name is `localhost`, so the exact match refuses it.
        let other_spelling = exchange(
            port,
            get(&format!("127.0.0.1:{port}"), "/healthz").as_bytes(),
        )
        .0;
        let rebound = exchange(
            port,
            get(&format!("evil.example:{port}"), "/healthz").as_bytes(),
        )
        .0;
        let missing = exchange(port, b"GET /healthz HTTP/1.1\r\nConnection: close\r\n\r\n").0;
        assert_eq!(
            (accepted, other_spelling, rebound, missing),
            (200, 400, 400, 400)
        );
        server.close();
    }

    #[test]
    fn only_loopback_hosts_bind() {
        let (_scratch, config) = fixture();
        let mut server = WebUiServer::new(config);
        assert!(server.start("0.0.0.0", 0).is_err());
        assert!(server.start("example.com", 0).is_err());
        assert!(server.running.is_none());
    }

    #[cfg(not(feature = "webui-assets"))]
    #[test]
    fn root_is_503_without_bundle() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        let host = format!("127.0.0.1:{}", address.port);
        let get_root = exchange(address.port, get(&host, "/").as_bytes()).0;
        let head_root = exchange(
            address.port,
            format!("HEAD / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .0;
        assert_eq!((get_root, head_root), (503, 503));
        server.close();
    }

    #[test]
    fn post_needs_same_origin_and_json() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let cross_origin = exchange(
            port,
            post(&host, "http://evil.example", "application/json", "{}").as_bytes(),
        );
        let wrong_type = exchange(port, post(&host, &origin, "text/plain", "{}").as_bytes());
        // `/webui/api/projects` is GET-only, so a checked POST reaches routing and gets 405 with Allow.
        let (status, text) = exchange(
            port,
            post_to(
                "/webui/api/projects",
                &host,
                &origin,
                "application/json; charset=utf-8",
                "{}",
            )
            .as_bytes(),
        );
        assert_eq!(cross_origin.0, 400);
        assert!(cross_origin.1.contains("invalid_argument"));
        assert_eq!(wrong_type.0, 400);
        assert_eq!(status, 405, "{text}");
        assert!(text.to_ascii_lowercase().contains("allow: get"), "{text}");
        server.close();
    }

    #[test]
    fn oversized_body_is_refused_before_the_handler() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let declared = format!(
            "POST {INDEX_PATH} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            MAX_BODY_BYTES + 1
        );
        let by_length = exchange(port, declared.as_bytes());
        let chunk = "a".repeat(MAX_BODY_BYTES + 1);
        let streamed = format!(
            "POST {INDEX_PATH} HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{chunk}\r\n0\r\n\r\n",
            chunk.len()
        );
        let by_stream = exchange(port, streamed.as_bytes());
        assert_eq!(by_length.0, 413);
        assert!(by_length.1.contains("body_too_large"));
        assert_eq!(by_stream.0, 413, "{}", by_stream.1);
        server.close();
    }

    #[test]
    fn admission_refuses_when_slots_are_full() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let held = Arc::clone(&shared(&server).general)
            .try_acquire_many_owned(MAX_IN_FLIGHT)
            .unwrap();
        let (busy, text) = exchange(port, get(&host, "/webui/api/tools").as_bytes());
        assert_eq!(busy, 503);
        assert!(text.contains("\"busy\""));
        drop(held);
        assert_eq!(
            exchange(port, get(&host, "/webui/api/tools").as_bytes()).0,
            200
        );
        server.close();
    }

    #[test]
    fn second_index_run_is_busy_while_others_proceed() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let held = Arc::clone(&shared(&server).index)
            .try_acquire_owned()
            .unwrap();
        let index = exchange(
            port,
            post(&host, &origin, "application/json", "{}").as_bytes(),
        );
        let other = exchange(port, get(&host, "/webui/api/tools").as_bytes()).0;
        drop(held);
        assert_eq!((index.0, other), (503, 200));
        server.close();
    }

    #[test]
    fn close_waits_for_an_admitted_operation() {
        let (_scratch, config) = fixture();
        let (mut server, _address) = start(config, "127.0.0.1");
        let held = Arc::clone(&shared(&server).general)
            .try_acquire_many_owned(MAX_IN_FLIGHT)
            .unwrap();
        let releaser = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(held);
        });
        let started = Instant::now();
        server.close();
        assert!(started.elapsed() >= Duration::from_millis(150));
        releaser.join().unwrap();
    }

    #[test]
    fn close_and_drop_release_the_port() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        server.close();
        server.close();
        assert_port_released(address.port);

        let (_scratch, config) = fixture();
        let (server, address) = start(config, "127.0.0.1");
        drop(server);
        assert_port_released(address.port);
    }

    fn assert_port_released(port: u16) {
        // A worker spawned by a parallel test may retain a copy until exec closes it.
        let deadline = Instant::now() + Duration::from_secs(1);
        let address = ([127, 0, 0, 1], port).into();
        loop {
            match TcpStream::connect_timeout(&address, Duration::from_millis(50)) {
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => return,
                _ => assert!(Instant::now() < deadline, "port {port} did not close"),
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
