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
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{
    ALLOW, AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, HOST, ORIGIN,
};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use axum::response::Response;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::{Semaphore, oneshot};
use tokio::task::JoinHandle;

use sangkar_core::config::{AppConfig, WebUiPassword};
use sangkar_core::errors::AppError;
use sangkar_core::log;
use sangkar_core::session;
use sangkar_daemon::main::ReportServer;
use sangkar_daemon::types::ReportAddress;
use sangkar_tools::index::manifest::NAME as INDEX_TOOL;

use super::WebUiApi;
use super::api::{ApiError, GRAPH_ALIAS_PREFIX, MAX_BODY_BYTES, Response as ApiResponse};
use super::assets::{self, Served};

const API_PREFIX: &str = "/webui/api/";
/// The one route that answers without a token, and the only one that reads a password.
const SESSION_PATH: &str = "/webui/api/session";
/// How long a failed login takes to answer. Long enough that guessing over the wire is slow, short
/// enough that a person does not think the dashboard hung. It is a delay, not a rate limiter: the
/// requests are not counted and nothing is remembered, so parallel guesses each pay it separately.
const FAILED_LOGIN_DELAY: Duration = Duration::from_millis(250);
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
    /// The WebUI's opt-in password, taken from the startup config. Unset means the listener keeps
    /// the loopback-only, no-auth behaviour it has always had.
    password: WebUiPassword,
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
            password: self.startup.webui_password.clone(),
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
                // The fact that a password is set is not a secret; the password is, and neither it
                // nor a token ever reaches a log line.
                ("auth", Value::String(auth_mode(&shared).to_owned())),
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
    if !host_allowed(&shared, &parts.headers) {
        return api_error(ApiError::InvalidArgument);
    }
    let path = parts.uri.path();
    if path.starts_with(API_PREFIX) || path.starts_with(GRAPH_ALIAS_PREFIX) {
        return api_request(&shared, parts, body).await;
    }
    static_request(&parts.method, parts.uri.path())
}

/// Which `Host` values the listener answers for, per mode.
///
/// Without a password the only accepted value is the bound authority, which is what stops a page in
/// the operator's browser from reaching the loopback listener under a rebound name. With a password
/// the tunnel — not this process — decides the name it forwards, so any single non-empty `Host` is
/// accepted and the session token, not the name, is the access control. A missing, duplicated or
/// undecodable header is refused in both modes: it names no authority at all.
fn host_allowed(shared: &Shared, headers: &HeaderMap) -> bool {
    let host = single_header(headers, &HOST);
    if shared.password.is_set() {
        return host.is_some_and(|value| !value.is_empty());
    }
    host == Some(shared.authority.as_str())
}

fn auth_mode(shared: &Shared) -> &'static str {
    if shared.password.is_set() {
        "password"
    } else {
        "none"
    }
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
    // The login route is answered before the token gate and before admission: an expired token must
    // never prevent a re-login, and the failed-login delay must not hold a slot.
    if parts.uri.path() == SESSION_PATH {
        return session_request(shared, parts, body).await;
    }
    let headers = &parts.headers;
    // Authentication is a transport gate: nothing is routed and no permit is taken without it.
    if !authorised(shared, headers) {
        return api_error(ApiError::Unauthorized);
    }
    // Origin is what stops a cross-site form or script from writing through the listener.
    if parts.method == Method::POST && (!origin_allowed(shared, headers) || !is_json(headers)) {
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

/// Whether this request carries a token this password minted, unexpired now. Always true with no
/// password configured, which is the whole of the opt-in.
fn authorised(shared: &Shared, headers: &HeaderMap) -> bool {
    let Some(password) = shared.password.as_deref() else {
        return true;
    };
    let Some(token) = single_header(headers, &AUTHORIZATION).and_then(bearer_token) else {
        return false;
    };
    session::verify(password, token, now_unix_secs())
}

/// `Bearer <token>`: a case-insensitive scheme and one whitespace-free credential. The token's own
/// shape is [`session::verify`]'s business, not this parser's.
fn bearer_token(value: &str) -> Option<&str> {
    let (scheme, credentials) = value.trim().split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") {
        return None;
    }
    let token = credentials.trim();
    (!token.is_empty() && !token.contains(char::is_whitespace)).then_some(token)
}

/// Unix seconds, the clock every token is judged against. A clock before the epoch answers 0 rather
/// than panicking on the subtraction; the token then verifies only if it really is unexpired.
fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

/// Whether the `Origin` of a POST names the same authority as the request.
///
/// Without a password that is the one advertised origin, exactly. With a password the name is the
/// tunnel's, so the answer is derived from the `Host` the request itself carried: `http` or `https`
/// on that authority, either spelling of the scheme's default port, authority compared
/// case-insensitively. Nothing with a path, a query or userinfo is an origin at all.
fn origin_allowed(shared: &Shared, headers: &HeaderMap) -> bool {
    let Some(origin) = single_header(headers, &ORIGIN) else {
        return false;
    };
    if !shared.password.is_set() {
        return origin == shared.origin;
    }
    single_header(headers, &HOST).is_some_and(|host| same_origin(origin, host))
}

/// `origin` against a `Host` value, with the scheme's default port written in on both sides.
fn same_origin(origin: &str, host: &str) -> bool {
    let Some((scheme, authority)) = origin.split_once("://") else {
        return false;
    };
    let default_port = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return false,
    };
    let (Some((host_name, host_port)), Some((origin_name, origin_port))) =
        (split_authority(host), split_authority(authority))
    else {
        return false;
    };
    host_port.unwrap_or(default_port) == origin_port.unwrap_or(default_port)
        && host_name.eq_ignore_ascii_case(&origin_name)
}

/// A `Host` or `Origin` authority as its name and optional port. Bracketed IPv6 is understood;
/// userinfo, a path, a query or a fragment is not, because neither header may carry one.
fn split_authority(authority: &str) -> Option<(String, Option<u16>)> {
    if authority.is_empty()
        || authority
            .bytes()
            .any(|byte| matches!(byte, b'/' | b'?' | b'#' | b'@' | b'\\'))
    {
        return None;
    }
    let (name, port) = match authority.strip_prefix('[') {
        // `[::1]` or `[::1]:7317`; an unbracketed IPv6 literal is not a legal authority here.
        Some(rest) => {
            let (name, after) = rest.split_once(']')?;
            if after.is_empty() {
                (name, None)
            } else {
                (name, Some(after.strip_prefix(':')?))
            }
        }
        None => match authority.rsplit_once(':') {
            Some((name, port)) => {
                // Two colons and no brackets cannot be a name and a port.
                if name.contains(':') {
                    return None;
                }
                (name, Some(port))
            }
            None => (authority, None),
        },
    };
    if name.is_empty() {
        return None;
    }
    let port = match port {
        Some(digits) => Some(digits.parse::<u16>().ok()?),
        None => None,
    };
    Some((name.to_owned(), port))
}

/// `GET` / `POST /webui/api/session`, the only API route that answers without a token.
///
/// It is answered before the semaphores on purpose: a failed login sleeps, and on this two-thread
/// runtime that sleep must not cost `/healthz` or an authorised read a slot.
async fn session_request(shared: &Shared, parts: Parts, body: Body) -> Response {
    match parts.method {
        Method::GET => json_response(200, &session_body(shared, None)),
        Method::POST => session_login(shared, parts.headers, body).await,
        _ => api_error(ApiError::MethodNotAllowed { allow: "GET, POST" }),
    }
}

/// Whether a login is needed, and the token when one was just issued. The `required` answer is not a
/// secret — it is what the dashboard asks before it shows a password form — and no password or token
/// ever appears in it beyond the one the caller just earned.
fn session_body(shared: &Shared, issued: Option<(String, u64)>) -> Value {
    match issued {
        Some((token, expires_at)) => json!({
            "required": true, "token": token, "expires_at": expires_at
        }),
        None => json!({"required": shared.password.is_set()}),
    }
}

async fn session_login(shared: &Shared, headers: HeaderMap, body: Body) -> Response {
    let Some(password) = shared.password.as_deref() else {
        // Nothing to log in to: no body is read, no origin is asked for and nothing is granted.
        return json_response(200, &session_body(shared, None));
    };
    // Origin before the password: a cross-site form must not learn whether a guess was right. The
    // media type is part of the same gate: a simple cross-site form cannot send `application/json`,
    // so the rule forces a preflight this listener never answers with CORS headers. Our own client
    // and every documented `curl` send it.
    if !origin_allowed(shared, &headers) || !is_json(&headers) {
        return api_error(ApiError::InvalidArgument);
    }
    if declared_length(&headers).is_some_and(|length| length > MAX_BODY_BYTES) {
        return api_error(ApiError::BodyTooLarge);
    }
    let bytes = match read_body(body).await {
        Ok(bytes) => bytes,
        Err(response) => return response,
    };
    let Some(supplied) = password_of(&bytes) else {
        return api_error(ApiError::InvalidArgument);
    };
    if !session::password_matches(password, &supplied) {
        tokio::time::sleep(FAILED_LOGIN_DELAY).await;
        return api_error(ApiError::IncorrectPassword);
    }
    let issued = session::mint(password, now_unix_secs());
    json_response(200, &session_body(shared, Some(issued)))
}

/// The one accepted login body: a JSON object with exactly one key, `password`, holding a string.
/// Anything else is a malformed request, not a wrong password, so it answers 400 rather than 401.
fn password_of(bytes: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let fields = value.as_object()?;
    if fields.len() != 1 {
        return None;
    }
    Some(fields.get("password")?.as_str()?.to_owned())
}

/// A hand-built JSON response. `no-store` is not a choice here: each of these bodies carries a
/// credential state, and a shared cache must never replay one to another client.
fn json_response(status: u16, body: &Value) -> Response {
    raw(
        status,
        "application/json",
        "no-store",
        None,
        Body::from(body.to_string()),
    )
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

    /// The password every password-mode case configures. A value no response could contain by
    /// accident, so the redaction assertions mean something.
    const PASSWORD: &str = "tunnel-pass-9f3a2b7c1d";

    /// [`fixture`] with the WebUI password set, which is the only thing that changes mode.
    fn secured(password: &str) -> (Scratch, AppConfig) {
        let (scratch, mut config) = fixture();
        config.webui_password = WebUiPassword::new(Some(password.to_owned()));
        (scratch, config)
    }

    fn token_for(password: &str) -> String {
        session::mint(password, now_unix_secs()).0
    }

    /// A token minted an hour before its own window closed, so no clock skew rescues it.
    fn expired_token_for(password: &str) -> String {
        let long_ago = now_unix_secs().saturating_sub(session::SESSION_TTL_SECS + 3_600);
        session::mint(password, long_ago).0
    }

    /// One request with `Authorization` added after the request line, body and length untouched.
    fn with_bearer(request: &str, token: &str) -> String {
        let (line, rest) = request.split_once("\r\n").expect("a request line");
        format!("{line}\r\nAuthorization: Bearer {token}\r\n{rest}")
    }

    fn login(host: &str, origin: &str, body: &str) -> String {
        post_to(SESSION_PATH, host, origin, "application/json", body)
    }

    fn body_of(text: &str) -> Value {
        let (_, body) = text.split_once("\r\n\r\n").expect("headers, then a body");
        serde_json::from_str(body).unwrap_or_else(|error| panic!("{error}: {body}"))
    }

    /// A password-mode response, with the assertion every one of them owes: the configured password
    /// is never echoed back.
    fn checked(text: String) -> String {
        assert!(
            !text.contains(PASSWORD),
            "the response echoed the password: {text}"
        );
        text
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
    fn a_bearer_token_does_not_relax_the_default_host_check() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        // A token means nothing while no password is configured: the name is still the only check.
        let request = with_bearer(
            &get("evil.example", "/webui/api/projects"),
            &token_for(PASSWORD),
        );
        let (status, text) = exchange(port, request.as_bytes());
        assert_eq!(status, 400, "{text}");
        assert!(text.contains("invalid_argument"), "{text}");
        server.close();
    }

    #[test]
    fn a_tunnel_host_is_accepted_only_with_a_valid_token() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        // The name the tunnel forwards is not the authority this process bound.
        let tunnel = "abc.trycloudflare.com";
        let request = get(tunnel, "/webui/api/projects");
        let token = token_for(PASSWORD);
        let (authorised, authorised_text) =
            exchange(port, with_bearer(&request, &token).as_bytes());
        let (bare, bare_text) = exchange(port, request.as_bytes());
        let (wrong_password, wrong_text) = exchange(
            port,
            with_bearer(&request, &token_for("another password")).as_bytes(),
        );
        let (garbage, garbage_text) =
            exchange(port, with_bearer(&request, "not-a-token").as_bytes());
        assert_eq!(authorised, 200, "{}", checked(authorised_text));
        assert_eq!((bare, wrong_password, garbage), (401, 401, 401));
        for text in [bare_text, wrong_text, garbage_text] {
            let text = checked(text);
            assert!(text.contains("unauthorized"), "{text}");
            assert!(text.contains("Authentication required."), "{text}");
            assert!(text.contains("no-store"), "{text}");
        }
        server.close();
    }

    #[test]
    fn static_assets_and_the_session_probe_need_no_token() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let (health, health_text) = exchange(port, get(&host, "/healthz").as_bytes());
        let (root, root_text) = exchange(port, get(&host, "/").as_bytes());
        let (probe, probe_text) = exchange(port, get(&host, SESSION_PATH).as_bytes());
        assert_eq!(health, 200);
        assert!(health_text.ends_with("ok"), "{health_text}");
        // Without the bundle the static layer answers 503; either way the auth gate did not run.
        let expected_root = if cfg!(feature = "webui-assets") {
            200
        } else {
            503
        };
        assert_eq!(root, expected_root, "{root_text}");
        let probe_text = checked(probe_text);
        assert_eq!(probe, 200, "{probe_text}");
        assert_eq!(body_of(&probe_text), json!({"required": true}));
        assert!(probe_text.contains("no-store"), "{probe_text}");
        server.close();
    }

    #[test]
    fn a_correct_password_mints_a_token_that_authorises() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let body = format!(r#"{{"password":"{PASSWORD}"}}"#);
        let (status, text) = exchange(port, login(&host, &origin, &body).as_bytes());
        let text = checked(text);
        assert_eq!(status, 200, "{text}");
        assert!(text.contains("no-store"), "{text}");
        let issued = body_of(&text);
        assert_eq!(issued["required"], json!(true));
        let token = issued["token"].as_str().expect("a token").to_owned();
        let expires_at = issued["expires_at"].as_u64().expect("an expiry");
        assert!(expires_at > now_unix_secs(), "{expires_at}");
        assert!(expires_at <= now_unix_secs() + session::SESSION_TTL_SECS);

        let (authorised, authorised_text) = exchange(
            port,
            with_bearer(&get(&host, "/webui/api/projects"), &token).as_bytes(),
        );
        assert_eq!(authorised, 200, "{}", checked(authorised_text));
        server.close();
    }

    #[test]
    fn a_wrong_password_answers_after_the_delay_and_never_with_a_token() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let started = Instant::now();
        let (status, text) = exchange(
            port,
            login(&host, &origin, r#"{"password":"wrong"}"#).as_bytes(),
        );
        let elapsed = started.elapsed();
        let text = checked(text);
        assert_eq!(status, 401, "{text}");
        assert!(
            elapsed >= FAILED_LOGIN_DELAY,
            "the refusal answered in {elapsed:?}"
        );
        assert!(text.contains("unauthorized"), "{text}");
        assert!(text.contains("Incorrect password."), "{text}");
        assert!(!text.contains("token"), "{text}");
        assert!(text.contains("no-store"), "{text}");
        server.close();
    }

    #[test]
    fn a_malformed_login_body_is_refused_before_the_password() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let cases = [
            "",
            "{}",
            "not json",
            "[]",
            r#"{"password":1}"#,
            r#"{"password":null}"#,
            // One key only: an extra member is not "the password, and something else".
            r#"{"password":"x","extra":"y"}"#,
            r#"{"passphrase":"x"}"#,
        ];
        for body in cases {
            let (status, text) = exchange(port, login(&host, &origin, body).as_bytes());
            let text = checked(text);
            assert_eq!(status, 400, "{body}: {text}");
            assert!(text.contains("invalid_argument"), "{body}: {text}");
        }
        server.close();
    }

    #[test]
    fn the_login_post_keeps_the_json_rule() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let body = format!(r#"{{"password":"{PASSWORD}"}}"#);
        // A simple cross-site form cannot set this media type, so the rule forces the preflight a
        // rebinding page cannot get past; the Origin gate alone matches its own Host.
        let request = post_to(SESSION_PATH, &host, &origin, "text/plain", &body);
        let (status, text) = exchange(port, request.as_bytes());
        let text = checked(text);
        assert_eq!(status, 400, "{text}");
        assert!(text.contains("invalid_argument"), "{text}");

        let request = login(&host, &origin, &body);
        let (status, text) = exchange(port, request.as_bytes());
        let text = checked(text);
        assert_eq!(status, 200, "{text}");
        assert!(body_of(&text)["token"].is_string(), "{text}");
        server.close();
    }

    #[test]
    fn a_stale_token_never_blocks_a_re_login() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let stale = expired_token_for(PASSWORD);
        let refused = exchange(
            port,
            with_bearer(&get(&host, "/webui/api/projects"), &stale).as_bytes(),
        );
        assert_eq!(refused.0, 401, "{}", checked(refused.1));

        let body = format!(r#"{{"password":"{PASSWORD}"}}"#);
        let request = with_bearer(&login(&host, &origin, &body), &stale);
        let (status, text) = exchange(port, request.as_bytes());
        let text = checked(text);
        assert_eq!(status, 200, "{text}");
        let fresh = body_of(&text)["token"]
            .as_str()
            .expect("a token")
            .to_owned();
        assert_ne!(fresh, stale);
        assert_eq!(
            exchange(
                port,
                with_bearer(&get(&host, "/webui/api/projects"), &fresh).as_bytes()
            )
            .0,
            200
        );
        server.close();
    }

    #[test]
    fn the_session_probe_says_not_required_without_a_password() {
        let (_scratch, config) = fixture();
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let (probe, probe_text) = exchange(port, get(&host, SESSION_PATH).as_bytes());
        assert_eq!(probe, 200, "{probe_text}");
        assert_eq!(body_of(&probe_text), json!({"required": false}));
        assert!(probe_text.contains("no-store"), "{probe_text}");

        let (login, login_text) = exchange(
            port,
            login(&host, &origin, r#"{"password":"anything"}"#).as_bytes(),
        );
        assert_eq!(login, 200, "{login_text}");
        assert_eq!(body_of(&login_text), json!({"required": false}));
        server.close();
    }

    #[test]
    fn password_mode_derives_the_origin_from_the_request_host() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let tunnel = "abc.trycloudflare.com";
        let wrong = r#"{"password":"wrong"}"#;
        // The tunnel's own origin passes the gate, so the answer is the password refusal, not 400.
        for origin in [
            "https://abc.trycloudflare.com",
            "https://abc.trycloudflare.com:443",
            "http://abc.trycloudflare.com",
            "http://ABC.TryCloudflare.com",
        ] {
            let (status, text) = exchange(port, login(tunnel, origin, wrong).as_bytes());
            let text = checked(text);
            assert_eq!(status, 401, "{origin}: {text}");
            assert!(text.contains("Incorrect password."), "{origin}: {text}");
        }
        // Anything else is a cross-origin write and never reaches the password comparison.
        for origin in [
            "https://other.example",
            "https://abc.trycloudflare.com:8443",
            "https://abc.trycloudflare.com.evil.example",
            "ftp://abc.trycloudflare.com",
            "https://abc.trycloudflare.com/path",
            "https://user@abc.trycloudflare.com",
            "https://abc.trycloudflare.com?x=1",
            "null",
        ] {
            let (status, text) = exchange(port, login(tunnel, origin, wrong).as_bytes());
            let text = checked(text);
            assert_eq!(status, 400, "{origin}: {text}");
            assert!(text.contains("invalid_argument"), "{origin}: {text}");
        }
        // A missing Origin is a mismatch too.
        let missing = format!(
            "POST {SESSION_PATH} HTTP/1.1\r\nHost: {tunnel}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{wrong}",
            wrong.len()
        );
        assert_eq!(exchange(port, missing.as_bytes()).0, 400);
        server.close();
    }

    #[test]
    fn a_password_mode_post_reaches_routing_only_with_a_token_and_its_own_origin() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let tunnel = "abc.trycloudflare.com";
        let token = token_for(PASSWORD);
        let post = |origin: &str| {
            with_bearer(
                &post_to("/webui/api/tools", tunnel, origin, "application/json", "{}"),
                &token,
            )
        };
        // `/webui/api/tools` is GET-only, so 405 is the proof the request reached routing.
        let (status, text) = exchange(port, post("https://abc.trycloudflare.com").as_bytes());
        let text = checked(text);
        assert_eq!(status, 405, "{text}");
        assert!(text.to_ascii_lowercase().contains("allow: get"), "{text}");
        // A token does not make a cross-origin write acceptable.
        assert_eq!(
            exchange(port, post("https://evil.example").as_bytes()).0,
            400
        );

        // A duplicated Host names no authority at all, with or without a token.
        let duplicate = format!(
            "GET /healthz HTTP/1.1\r\nHost: {tunnel}\r\nHost: evil.example\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(exchange(port, duplicate.as_bytes()).0, 400);
        let empty = format!(
            "GET /healthz HTTP/1.1\r\nHost: \r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n"
        );
        assert_eq!(exchange(port, empty.as_bytes()).0, 400);
        server.close();
    }

    #[test]
    fn a_failed_login_does_not_hold_an_admission_slot() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let request = login(&host, &origin, r#"{"password":"wrong"}"#);
        let login = thread::spawn(move || exchange(port, request.as_bytes()));
        // Let the login reach its sleep before the health check is timed.
        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        let (health, _) = exchange(port, get(&host, "/healthz").as_bytes());
        let elapsed = started.elapsed();
        let (login_status, login_text) = login.join().unwrap();
        assert_eq!((health, login_status), (200, 401), "{login_text}");
        assert!(
            elapsed < Duration::from_millis(200),
            "healthz answered in {elapsed:?} while a login slept"
        );
        server.close();
    }

    #[test]
    fn no_response_ever_contains_the_password() {
        let (_scratch, config) = secured(PASSWORD);
        let (mut server, address) = start(config, "127.0.0.1");
        let port = address.port;
        let host = format!("127.0.0.1:{port}");
        let origin = format!("http://{host}");
        let token = token_for(PASSWORD);
        let right = format!(r#"{{"password":"{PASSWORD}"}}"#);
        let both = format!(r#"{{"password":"{PASSWORD}","extra":1}}"#);
        let requests = [
            get(&host, "/healthz"),
            get(&host, "/"),
            get(&host, SESSION_PATH),
            login(&host, &origin, &right),
            login(&host, &origin, r#"{"password":"wrong"}"#),
            login(&host, &origin, &both),
            get(&host, "/webui/api/projects"),
            with_bearer(&get(&host, "/webui/api/projects"), &token),
            with_bearer(&get(&host, "/webui/api/projects"), "bogus"),
            get("evil.example", "/webui/api/projects"),
        ];
        for request in &requests {
            let (_, text) = exchange(port, request.as_bytes());
            assert!(
                !text.contains(PASSWORD),
                "a response echoed the password: {text}"
            );
        }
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

    /// How long a closed listener gets to start refusing connections. On unix the socket is gone
    /// as soon as the last handle closes, so 1 s covers a parallel test's retained copy; a Windows
    /// loopback listener stays bound for seconds after the process exits, so the same wait is 5 s
    /// there. The Windows figure is platform headroom, not a measurement taken in this tree.
    const PORT_RELEASE_DEADLINE: Duration = Duration::from_secs(if cfg!(windows) { 5 } else { 1 });

    fn assert_port_released(port: u16) {
        // A worker spawned by a parallel test may retain a copy until exec closes it.
        let started = Instant::now();
        let address = ([127, 0, 0, 1], port).into();
        loop {
            match TcpStream::connect_timeout(&address, Duration::from_millis(50)) {
                Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => return,
                _ => {
                    let waited = started.elapsed();
                    assert!(
                        waited < PORT_RELEASE_DEADLINE,
                        "port {port} did not close within {waited:?} \
                         (deadline {PORT_RELEASE_DEADLINE:?})"
                    );
                }
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
