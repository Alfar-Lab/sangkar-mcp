//! Pure routing and JSON responses. The HTTP adapter must check same-origin before reading a
//! body, and stop reading once the body limit is exceeded. No registry, graph, or log I/O here.

use std::path::Path;

use sangkar_core::cursor::{Cursor, CursorExpectation, CursorPayload, CursorResult};
use sangkar_core::envelope::Envelope;
use sangkar_core::errors::{AppError, ErrorCode};
use sangkar_core::paths::strip_verbatim;
use sangkar_domain::diff::sha256_hex;
use sangkar_store::read::graph::{Bounds, MAX_NODES};
use sangkar_telemetry::report::is_since_literal;
use serde::Serialize;
use serde_json::{Map, Value, json};

pub const MAX_BODY_BYTES: usize = 64 * 1024;
pub const TREE_PAGE_SIZE: usize = 100;
const PREFIX: &str = "/webui/api/";
const TREE_CURSOR_TOOL: &str = "webui.tree";
pub const VIEWPORT_DEFAULT_LIMIT: usize = 2_000;
/// `graph/health/orphans` page size when the request names none; the handler returns at most this.
pub const ORPHAN_PAGE_DEFAULT: usize = 100;
/// The largest orphan page a request may ask for.
pub const ORPHAN_PAGE_MAX: usize = 200;
/// The most dependents `graph/node/:id/blast` lists, and the default when the request names none.
pub const BLAST_DEPENDENTS_MAX: usize = 500;
/// The deepest hop a blast request may name; `depth=all` walks unbounded.
pub const BLAST_DEPTH_MAX: u16 = 64;
/// The longest `q` an orphan filter accepts, so a request cannot force a 2 000-row scan of a
/// megabyte pattern.
pub const MAX_QUERY_CHARS: usize = 200;
pub const GRAPH_ALIAS_PREFIX: &str = "/api/graph/";
const VIEWPORT_KEYS: &[&str] = &["min_x", "max_x", "min_y", "max_y", "limit", "types"];
const ORPHANS_KEYS: &[&str] = &["q", "after", "limit"];
const BLAST_KEYS: &[&str] = &["depth", "limit"];
const ALIAS_VIEWPORT_KEYS: &[&str] = &[
    "project_id",
    "min_x",
    "max_x",
    "min_y",
    "max_y",
    "limit",
    "types",
];

/// Parsed `viewport` query. Bounds are finite and ordered; `limit` is 1..=MAX_NODES.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewportQuery {
    pub bounds: Bounds,
    pub limit: usize,
    pub types: Vec<String>,
}

/// Parsed `graph/health/orphans` query: a text filter, an offset and a page size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrphansQuery {
    /// Matched case-insensitively against `qn` or `path` after trimming; never longer than
    /// [`MAX_QUERY_CHARS`].
    pub q: Option<String>,
    /// An offset into the filtered candidate list, so two pages of one generation cannot overlap.
    pub after: Option<usize>,
    /// 1..=[`ORPHAN_PAGE_MAX`].
    pub limit: usize,
}

/// Parsed `graph/node/:id/blast` query: how far the walk may go and how many dependents to list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlastQuery {
    /// `None` walks every hop; `Some(n)` keeps hops `<= n`, for `n` in 1..=[`BLAST_DEPTH_MAX`].
    pub depth: Option<u16>,
    /// 1..=[`BLAST_DEPENDENTS_MAX`].
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ProjectId(String);

impl ProjectId {
    /// Hash the registry's exact UTF-8 spelling, without canonicalizing again or using lossy text.
    ///
    /// The spelling is scrubbed first (see [`id_input`]): one producer hands out `\\?\C:\repo`
    /// and another `C:\repo`, and a project id that depended on which one a route happened to see
    /// would name one directory twice — or refuse the id the dashboard holds.
    #[must_use]
    pub fn from_canonical_root(root: &str) -> Self {
        Self(sha256_hex(id_input(root).as_bytes()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn parse(raw: &str) -> Result<Self, ApiError> {
        if raw.len() == 64 && raw.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
            Ok(Self(raw.to_owned()))
        } else {
            Err(ApiError::InvalidArgument)
        }
    }
}

/// The project-id input: the root without the `\\?\` verbatim marker, in the case-folded,
/// `/`-separated form NTFS itself compares.
///
/// The registry hands out [`sangkar_core::registry::canonical_root`]'s spelling, so only the marker
/// and the caller's case can differ between two spellings of one directory — `fs::canonicalize`
/// reports the on-disk case, a temp dir handed to a test does not. Off Windows there is no verbatim
/// form and a name's case is part of it, so every step is the identity and a stored id is unchanged.
fn id_input(root: &str) -> String {
    fold_for_id(&strip_verbatim(Path::new(root)))
}

#[cfg(windows)]
fn fold_for_id(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

#[cfg(not(windows))]
fn fold_for_id(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub struct Request<'a> {
    pub method: &'a str,
    /// Origin-form target with raw path and query; do not decode before passing it here.
    pub target: &'a str,
    pub body: &'a [u8],
}

#[derive(Debug, PartialEq)]
pub enum Route {
    Projects,
    Tools,
    Telemetry {
        project_id: ProjectId,
        since: Option<String>,
    },
    Tree {
        project_id: ProjectId,
        query: TreeQuery,
    },
    Graph {
        project_id: ProjectId,
        after: Option<String>,
    },
    GraphViewport {
        project_id: ProjectId,
        query: ViewportQuery,
    },
    GraphStats {
        project_id: ProjectId,
    },
    GraphProjection {
        project_id: ProjectId,
    },
    GraphNeighbors {
        project_id: ProjectId,
        id: i64,
    },
    GraphHealth {
        project_id: ProjectId,
    },
    GraphHealthOrphans {
        project_id: ProjectId,
        query: OrphansQuery,
    },
    GraphNodeBlast {
        project_id: ProjectId,
        id: i64,
        query: BlastQuery,
    },
    Tool {
        project_id: ProjectId,
        tool: String,
        args: Map<String, Value>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeQuery {
    pub mode: TreeMode,
    /// Opaque continuation from `next`; only the tree handler may verify it against its snapshot.
    pub after: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeMode {
    Files,
    Symbols { file: String },
}

/// Bind continuations to the project, the exact published snapshot being read, and tree mode/path.
/// Reuse the core signed cursor, in a distinct namespace from tool pagination.
pub struct TreeCursor {
    cursor: Cursor,
    scope: CursorExpectation,
}

impl TreeCursor {
    pub fn new(
        key: impl Into<Vec<u8>>,
        project_id: &ProjectId,
        generation: &str,
        mode: &TreeMode,
    ) -> Result<Self, AppError> {
        let args_hash = match mode {
            TreeMode::Files => "files".to_owned(),
            TreeMode::Symbols { file } => format!("symbols:{}", sha256_hex(file.as_bytes())),
        };
        Ok(Self {
            cursor: Cursor::new(key, Some(project_id.as_str().to_owned()))?,
            scope: CursorExpectation {
                generation: generation.to_owned(),
                tool: TREE_CURSOR_TOOL.to_owned(),
                args_hash,
            },
        })
    }

    /// Start at zero without a cursor. Never silently restart a refused continuation.
    pub fn resume(&self, after: Option<&str>) -> Result<u64, ApiError> {
        let Some(after) = after else { return Ok(0) };
        match self.cursor.verify(after, &self.scope) {
            CursorResult::Accepted { position } => Ok(position),
            CursorResult::Refused(refusal) => match refusal.code {
                ErrorCode::CURSOR_EXPIRED | ErrorCode::CURSOR_MISMATCH => {
                    Err(ApiError::StaleCursor)
                }
                _ => Err(ApiError::InvalidArgument),
            },
        }
    }

    /// Sign the next offset in the same ordering, only when more entries remain.
    #[must_use]
    pub fn next(&self, position: u64) -> String {
        self.cursor.sign(&CursorPayload {
            generation: self.scope.generation.clone(),
            tool: self.scope.tool.clone(),
            args_hash: self.scope.args_hash.clone(),
            position,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApiError {
    InvalidArgument,
    NotFound,
    MethodNotAllowed {
        allow: &'static str,
    },
    NotIndexed,
    StaleCursor,
    BodyTooLarge,
    Busy,
    Internal,
    /// No usable session token on a call that needs one.
    Unauthorized,
    /// A login attempt whose password did not match.
    IncorrectPassword,
}

#[derive(Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub cache_control: &'static str,
    pub allow: Option<&'static str>,
    pub body: Value,
}

impl Response {
    fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            content_type: "application/json",
            cache_control: "no-store",
            allow: None,
            body,
        }
    }

    #[must_use]
    pub fn error(error: ApiError) -> Self {
        let (status, code, message) = match error {
            ApiError::InvalidArgument => (400, "invalid_argument", "Invalid WebUI API argument."),
            ApiError::NotFound => (404, "not_found", "WebUI API resource not found."),
            ApiError::MethodNotAllowed { .. } => (
                405,
                "method_not_allowed",
                "Method not allowed for this WebUI API route.",
            ),
            ApiError::NotIndexed => (409, "not_indexed", "No published index is available."),
            ApiError::StaleCursor => (
                409,
                "stale_cursor",
                "Cursor no longer matches this snapshot. Restart without after.",
            ),
            ApiError::BodyTooLarge => (413, "body_too_large", "Request body exceeds 64 KiB."),
            ApiError::Busy => (503, "busy", "WebUI service is busy. Retry later."),
            ApiError::Unauthorized => (401, "unauthorized", "Authentication required."),
            ApiError::IncorrectPassword => (401, "unauthorized", "Incorrect password."),
            ApiError::Internal => (
                500,
                "internal",
                "WebUI service could not complete the request.",
            ),
        };
        let mut response = Self::json(status, json!({"error": {"code": code, "message": message}}));
        if let ApiError::MethodNotAllowed { allow } = error {
            response.allow = Some(allow);
        }
        response
    }

    fn projects(projects: Vec<Project>) -> Self {
        Self::json(200, json!({"projects": projects}))
    }

    fn tools(tools: Vec<ToolDescriptor>) -> Self {
        Self::json(200, json!({"tools": tools}))
    }

    fn telemetry(project_id: &ProjectId, telemetry: Telemetry) -> Self {
        Self::json(
            200,
            json!({
                "project_id": project_id,
                "recording_enabled": telemetry.recording_enabled,
                "report": telemetry.report,
            }),
        )
    }

    fn tree(project_id: &ProjectId, mode: &TreeMode, page: TreePage) -> Self {
        let valid_size =
            |len| len == TREE_PAGE_SIZE || (len < TREE_PAGE_SIZE && page.next.is_none());
        let entries = match (mode, page.entries) {
            (TreeMode::Files, TreeEntries::Files(entries)) if valid_size(entries.len()) => {
                json!(entries)
            }
            (TreeMode::Symbols { .. }, TreeEntries::Symbols(entries))
                if valid_size(entries.len()) =>
            {
                json!(entries)
            }
            _ => return Self::error(ApiError::Internal),
        };
        Self::json(
            200,
            json!({
                "project_id": project_id, "generation": page.generation, "entries": entries, "next": page.next,
            }),
        )
    }

    fn tool(envelope: ToolAnswer) -> Self {
        Self::json(
            200,
            json!({"envelope": envelope.envelope, "toon": envelope.toon}),
        )
    }
}

#[derive(Debug, Serialize)]
pub struct Project {
    id: ProjectId,
    name: String,
    root: String,
}

impl Project {
    #[must_use]
    pub fn new(name: String, canonical_root: String) -> Self {
        Self {
            id: ProjectId::from_canonical_root(&canonical_root),
            name,
            root: canonical_root,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ToolDescriptor {
    pub name: String,
    pub description: String,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

#[derive(Debug)]
pub struct Telemetry {
    pub recording_enabled: bool,
    /// Service supplies aggregate report JSON, not raw records or argument values.
    pub report: Value,
}

/// One tool call's answer: the envelope the tool produced and the same payload as TOON, which the
/// dashboard's output toggle switches between without re-running the call.
#[derive(Debug)]
pub struct ToolAnswer {
    pub envelope: Envelope<Value>,
    pub toon: String,
}

#[derive(Debug)]
pub struct TreePage {
    pub generation: String,
    pub entries: TreeEntries,
    pub next: Option<String>,
}

#[derive(Debug)]
pub enum TreeEntries {
    Files(Vec<FileEntry>),
    Symbols(Vec<SymbolEntry>),
}

#[derive(Debug, Serialize)]
pub struct FileEntry {
    pub path: String,
    pub language: String,
}

#[derive(Debug, Serialize)]
pub struct SymbolEntry {
    pub id: i64,
    pub parent_id: Option<i64>,
    pub name: String,
    pub qn: String,
    pub kind: String,
    pub line: i64,
}

/// Service seam. Before producing a page, resolve the project and verify `after` with [`TreeCursor`]
/// against the same published generation and mode used for the read. Use [`TREE_PAGE_SIZE`].
pub trait Handler {
    fn projects(&mut self) -> Result<Vec<Project>, ApiError>;
    fn tools(&mut self) -> Result<Vec<ToolDescriptor>, ApiError>;
    fn telemetry(
        &mut self,
        project_id: &ProjectId,
        since: Option<&str>,
    ) -> Result<Telemetry, ApiError>;
    fn tree(&mut self, project_id: &ProjectId, query: &TreeQuery) -> Result<TreePage, ApiError>;
    fn graph(&mut self, project_id: &ProjectId, after: Option<&str>) -> Result<Value, ApiError>;
    fn graph_viewport(
        &mut self,
        project_id: &ProjectId,
        query: &ViewportQuery,
    ) -> Result<Value, ApiError>;
    fn graph_stats(&mut self, project_id: &ProjectId) -> Result<Value, ApiError>;
    /// The whole published projection, which a dashboard filters and lays out itself.
    fn graph_projection(&mut self, project_id: &ProjectId) -> Result<Value, ApiError>;
    /// `NotFound` when the node is not in the published graph.
    fn graph_neighbors(&mut self, project_id: &ProjectId, id: i64) -> Result<Value, ApiError>;
    /// Cycles, hubs, orphans and the census, read from the published health columns.
    fn graph_health(&mut self, project_id: &ProjectId) -> Result<Value, ApiError>;
    /// One page of the orphan candidates, filtered in memory.
    fn graph_health_orphans(
        &mut self,
        project_id: &ProjectId,
        query: &OrphansQuery,
    ) -> Result<Value, ApiError>;
    /// One node's blast radius; `NotFound` when the published graph has no such node.
    fn graph_node_blast(
        &mut self,
        project_id: &ProjectId,
        id: i64,
        query: &BlastQuery,
    ) -> Result<Value, ApiError>;
    fn tool(
        &mut self,
        project_id: &ProjectId,
        tool: &str,
        args: Map<String, Value>,
    ) -> Result<ToolAnswer, ApiError>;
}

pub fn route(request: Request<'_>, handler: &mut impl Handler) -> Response {
    let result = match parse_request(request) {
        Ok(Route::Projects) => handler.projects().map(Response::projects),
        Ok(Route::Tools) => handler.tools().map(Response::tools),
        Ok(Route::Telemetry { project_id, since }) => handler
            .telemetry(&project_id, since.as_deref())
            .map(|report| Response::telemetry(&project_id, report)),
        Ok(Route::Tree { project_id, query }) => handler
            .tree(&project_id, &query)
            .map(|page| Response::tree(&project_id, &query.mode, page)),
        Ok(Route::Graph { project_id, after }) => handler
            .graph(&project_id, after.as_deref())
            .map(|page| Response::json(200, page)),
        Ok(Route::GraphViewport { project_id, query }) => handler
            .graph_viewport(&project_id, &query)
            .map(|page| Response::json(200, page)),
        Ok(Route::GraphStats { project_id }) => handler
            .graph_stats(&project_id)
            .map(|page| Response::json(200, page)),
        Ok(Route::GraphProjection { project_id }) => handler
            .graph_projection(&project_id)
            .map(|page| Response::json(200, page)),
        Ok(Route::GraphNeighbors { project_id, id }) => handler
            .graph_neighbors(&project_id, id)
            .map(|page| Response::json(200, page)),
        Ok(Route::GraphHealth { project_id }) => handler
            .graph_health(&project_id)
            .map(|page| Response::json(200, page)),
        Ok(Route::GraphHealthOrphans { project_id, query }) => handler
            .graph_health_orphans(&project_id, &query)
            .map(|page| Response::json(200, page)),
        Ok(Route::GraphNodeBlast {
            project_id,
            id,
            query,
        }) => handler
            .graph_node_blast(&project_id, id, &query)
            .map(|page| Response::json(200, page)),
        Ok(Route::Tool {
            project_id,
            tool,
            args,
        }) => handler.tool(&project_id, &tool, args).map(Response::tool),
        Err(error) => Err(error),
    };
    result.unwrap_or_else(Response::error)
}

/// Match literal paths, then the allowed method, then validate endpoint-specific inputs.
pub fn parse_request(request: Request<'_>) -> Result<Route, ApiError> {
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((request.target, ""));
    if let Some(rest) = path.strip_prefix(GRAPH_ALIAS_PREFIX) {
        return parse_graph_alias(&request, rest, query);
    }
    let path = path.strip_prefix(PREFIX).ok_or(ApiError::NotFound)?;
    let invalid = ApiError::InvalidArgument;
    let segments: Vec<_> = path.split('/').take(6).collect();
    match segments.as_slice() {
        ["projects"] | ["tools"] => {
            require_request(&request, "GET")?;
            if !query.is_empty() {
                return Err(invalid);
            }
            Ok(if path == "projects" {
                Route::Projects
            } else {
                Route::Tools
            })
        }
        ["projects", id, "telemetry"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            let mut since = None;
            for (key, value) in query_fields(query)? {
                if key != "since" || since.is_some() || !is_since_literal(&value) {
                    return Err(invalid);
                }
                since = Some(value);
            }
            Ok(Route::Telemetry { project_id, since })
        }
        ["projects", id, "tree"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            let mut file = None;
            let mut after = None;
            for (key, value) in query_fields(query)? {
                match key.as_str() {
                    "file" if file.is_none() && is_tree_path(&value) => file = Some(value),
                    "after" if after.is_none() => after = Some(value),
                    _ => return Err(invalid),
                }
            }
            let mode = file.map_or(TreeMode::Files, |file| TreeMode::Symbols { file });
            Ok(Route::Tree {
                project_id,
                query: TreeQuery { mode, after },
            })
        }
        ["projects", id, "graph"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            let after = match query_fields(query)?.as_slice() {
                [] => None,
                [(key, value)] if key == "after" => Some(value.clone()),
                _ => return Err(invalid),
            };
            Ok(Route::Graph { project_id, after })
        }
        ["projects", id, "graph", "health"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            graph_fields(query, &[])?;
            Ok(Route::GraphHealth { project_id })
        }
        ["projects", id, "graph", "health", "orphans"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            let fields = graph_fields(query, ORPHANS_KEYS)?;
            Ok(Route::GraphHealthOrphans {
                project_id,
                query: orphans_query(&fields)?,
            })
        }
        ["projects", id, "graph", "node", node, "blast"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            let fields = graph_fields(query, BLAST_KEYS)?;
            Ok(Route::GraphNodeBlast {
                project_id,
                id: node_id(node)?,
                query: blast_query(&fields)?,
            })
        }
        ["projects", id, "graph", "viewport"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            let fields = graph_fields(query, VIEWPORT_KEYS)?;
            Ok(Route::GraphViewport {
                project_id,
                query: viewport_query(&fields)?,
            })
        }
        ["projects", id, "graph", "stats"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            graph_fields(query, &[])?;
            Ok(Route::GraphStats { project_id })
        }
        ["projects", id, "graph", "projection"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            graph_fields(query, &[])?;
            Ok(Route::GraphProjection { project_id })
        }
        ["projects", id, "graph", "node", node, "neighbors"] if !id.is_empty() => {
            require_request(&request, "GET")?;
            let project_id = ProjectId::parse(id)?;
            graph_fields(query, &[])?;
            Ok(Route::GraphNeighbors {
                project_id,
                id: node_id(node)?,
            })
        }
        ["projects", id, "tools", tool] if !id.is_empty() && !tool.is_empty() => {
            require_request(&request, "POST")?;
            let project_id = ProjectId::parse(id)?;
            if !query.is_empty()
                || !tool
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return Err(invalid);
            }
            let args = serde_json::from_slice(request.body).map_err(|_| invalid)?;
            Ok(Route::Tool {
                project_id,
                tool: (*tool).to_owned(),
                args,
            })
        }
        _ => Err(ApiError::NotFound),
    }
}

fn require_request(request: &Request<'_>, allow: &'static str) -> Result<(), ApiError> {
    if request.method != allow {
        return Err(ApiError::MethodNotAllowed { allow });
    }
    if request.body.len() > MAX_BODY_BYTES {
        return Err(ApiError::BodyTooLarge);
    }
    Ok(())
}

fn is_tree_path(value: &str) -> bool {
    !value.contains('\\')
        && value
            .split('/')
            .all(|part| !matches!(part, "" | "." | ".."))
}

/// Graph queries accept only the listed keys, each at most once. Counted before decoding.
fn graph_fields(query: &str, allowed: &[&str]) -> Result<Vec<(String, String)>, ApiError> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let invalid = ApiError::InvalidArgument;
    if query.split('&').count() > allowed.len() {
        return Err(invalid);
    }
    let mut fields: Vec<(String, String)> = Vec::new();
    for field in query.split('&') {
        let (key, value) = field.split_once('=').ok_or(invalid)?;
        let key = decode_query(key)?;
        if !allowed.contains(&key.as_str()) || fields.iter().any(|(seen, _)| seen.as_str() == key) {
            return Err(invalid);
        }
        let value = decode_query(value)?;
        fields.push((key, value));
    }
    Ok(fields)
}

fn viewport_query(fields: &[(String, String)]) -> Result<ViewportQuery, ApiError> {
    let invalid = ApiError::InvalidArgument;
    let field = |key: &str| {
        fields
            .iter()
            .find(|(k, _)| k.as_str() == key)
            .map(|(_, v)| v.as_str())
    };
    let coord = |key: &str| {
        field(key)
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite())
            .ok_or(invalid)
    };
    let bounds = Bounds {
        min_x: coord("min_x")?,
        max_x: coord("max_x")?,
        min_y: coord("min_y")?,
        max_y: coord("max_y")?,
    };
    if bounds.min_x > bounds.max_x || bounds.min_y > bounds.max_y {
        return Err(invalid);
    }
    let limit = match field("limit") {
        None => VIEWPORT_DEFAULT_LIMIT,
        Some(raw) => raw
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=MAX_NODES).contains(n))
            .ok_or(invalid)?,
    };
    let types = match field("types") {
        None => Vec::new(),
        Some(csv) => csv
            .split(',')
            .map(|kind| {
                if !kind.is_empty()
                    && kind
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                {
                    Ok(kind.to_owned())
                } else {
                    Err(invalid)
                }
            })
            .collect::<Result<Vec<String>, ApiError>>()?,
    };
    Ok(ViewportQuery {
        bounds,
        limit,
        types,
    })
}

/// One query value by key. [`graph_fields`] has already refused an unknown or repeated key.
fn field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields
        .iter()
        .find(|(k, _)| k.as_str() == key)
        .map(|(_, value)| value.as_str())
}

/// A non-negative decimal offset. ASCII digits only, so `+1` and a sign are refused rather than
/// accepted by `str::parse`'s own grammar.
fn decimal(raw: &str) -> Result<usize, ApiError> {
    let invalid = ApiError::InvalidArgument;
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid);
    }
    raw.parse().map_err(|_| invalid)
}

/// `graph/health/orphans`: `q` filters, `after` offsets into the filtered list, `limit` pages it.
fn orphans_query(fields: &[(String, String)]) -> Result<OrphansQuery, ApiError> {
    let invalid = ApiError::InvalidArgument;
    let limit = match field(fields, "limit") {
        None => ORPHAN_PAGE_DEFAULT,
        Some(raw) => raw
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=ORPHAN_PAGE_MAX).contains(n))
            .ok_or(invalid)?,
    };
    let q = match field(fields, "q") {
        None => None,
        Some(raw) if raw.chars().count() > MAX_QUERY_CHARS => return Err(invalid),
        Some(raw) => Some(raw.to_owned()),
    };
    let after = field(fields, "after").map(decimal).transpose()?;
    Ok(OrphansQuery { q, after, limit })
}

/// `graph/node/:id/blast`: `depth` is `all` or 1..=[`BLAST_DEPTH_MAX`], `limit` 1..=[`BLAST_DEPENDENTS_MAX`].
fn blast_query(fields: &[(String, String)]) -> Result<BlastQuery, ApiError> {
    let invalid = ApiError::InvalidArgument;
    let depth = match field(fields, "depth") {
        None | Some("all") => None,
        Some(raw) => Some(
            raw.parse::<u16>()
                .ok()
                .filter(|n| (1..=BLAST_DEPTH_MAX).contains(n))
                .ok_or(invalid)?,
        ),
    };
    let limit = match field(fields, "limit") {
        None => BLAST_DEPENDENTS_MAX,
        Some(raw) => raw
            .parse::<usize>()
            .ok()
            .filter(|n| (1..=BLAST_DEPENDENTS_MAX).contains(n))
            .ok_or(invalid)?,
    };
    Ok(BlastQuery { depth, limit })
}

fn node_id(raw: &str) -> Result<i64, ApiError> {
    let invalid = ApiError::InvalidArgument;
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid);
    }
    raw.parse().map_err(|_| invalid)
}

/// `/api/graph/...` alias: the project comes from the required `project_id` query key.
fn parse_graph_alias(request: &Request<'_>, path: &str, query: &str) -> Result<Route, ApiError> {
    let segments: Vec<_> = path.split('/').take(4).collect();
    match segments.as_slice() {
        ["viewport"] => {
            require_request(request, "GET")?;
            let fields = graph_fields(query, ALIAS_VIEWPORT_KEYS)?;
            Ok(Route::GraphViewport {
                project_id: project_field(&fields)?,
                query: viewport_query(&fields)?,
            })
        }
        ["stats"] => {
            require_request(request, "GET")?;
            let fields = graph_fields(query, &["project_id"])?;
            Ok(Route::GraphStats {
                project_id: project_field(&fields)?,
            })
        }
        ["projection"] => {
            require_request(request, "GET")?;
            let fields = graph_fields(query, &["project_id"])?;
            Ok(Route::GraphProjection {
                project_id: project_field(&fields)?,
            })
        }
        ["node", node, "neighbors"] => {
            require_request(request, "GET")?;
            let fields = graph_fields(query, &["project_id"])?;
            Ok(Route::GraphNeighbors {
                project_id: project_field(&fields)?,
                id: node_id(node)?,
            })
        }
        _ => Err(ApiError::NotFound),
    }
}

fn project_field(fields: &[(String, String)]) -> Result<ProjectId, ApiError> {
    let (_, id) = fields
        .iter()
        .find(|(key, _)| key.as_str() == "project_id")
        .ok_or(ApiError::InvalidArgument)?;
    ProjectId::parse(id)
}

fn query_fields(query: &str) -> Result<Vec<(String, String)>, ApiError> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    // Largest query has two fields. Bound intermediate allocations before decoding.
    query
        .split('&')
        .enumerate()
        .map(|(index, field)| {
            if index >= 2 {
                return Err(ApiError::InvalidArgument);
            }
            let (key, value) = field.split_once('=').ok_or(ApiError::InvalidArgument)?;
            Ok((decode_query(key)?, decode_query(value)?))
        })
        .collect()
}

fn decode_query(raw: &str) -> Result<String, ApiError> {
    let invalid = ApiError::InvalidArgument;
    let mut bytes = raw.bytes();
    let mut decoded = Vec::with_capacity(raw.len());
    while let Some(byte) = bytes.next() {
        decoded.push(match byte {
            b'%' => {
                let hi = bytes.next().and_then(hex_digit).ok_or(invalid)?;
                let lo = bytes.next().and_then(hex_digit).ok_or(invalid)?;
                hi * 16 + lo
            }
            b'+' => b' ',
            b'#' | b' ' | 0..=31 | 127 => return Err(invalid),
            _ => byte,
        });
    }
    let text = String::from_utf8(decoded).map_err(|_| invalid)?;
    if text.is_empty() || text.chars().any(char::is_control) {
        Err(invalid)
    } else {
        Ok(text)
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::{GraphFacts, boundary_fail};

    const ROOT: &str = "/fixtures/café";
    const ID: &str = "db2f15cd3d049deeec66678cc736c6715716083c033ccbfebec2b3fde026c528";
    const KEY: [u8; 32] = [42; 32];

    #[derive(Default)]
    struct Fake {
        calls: usize,
        error: Option<ApiError>,
    }

    impl Fake {
        fn answer<T>(&mut self, response: T) -> Result<T, ApiError> {
            self.calls += 1;
            self.error.map_or(Ok(response), Err)
        }

        fn request(&mut self, method: &str, target: &str, body: &[u8]) -> Response {
            route(
                Request {
                    method,
                    target,
                    body,
                },
                self,
            )
        }
    }

    fn tool_envelope() -> Envelope<Value> {
        boundary_fail(
            &GraphFacts::none(),
            "search",
            AppError::internal("fixture error"),
            "Fixture",
            "no snapshot",
        )
    }

    impl Handler for Fake {
        fn projects(&mut self) -> Result<Vec<Project>, ApiError> {
            self.answer(vec![Project::new("Fixture".to_owned(), ROOT.to_owned())])
        }

        fn tools(&mut self) -> Result<Vec<ToolDescriptor>, ApiError> {
            self.answer(vec![ToolDescriptor {
                name: "search".to_owned(),
                description: "Search fixture".to_owned(),
                input_schema: json!({"type": "object"}),
            }])
        }

        fn telemetry(
            &mut self,
            project_id: &ProjectId,
            since: Option<&str>,
        ) -> Result<Telemetry, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            self.answer(Telemetry {
                recording_enabled: false,
                report: json!({"window": {"since": since}}),
            })
        }

        fn tree(
            &mut self,
            project_id: &ProjectId,
            query: &TreeQuery,
        ) -> Result<TreePage, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            let cursor = TreeCursor::new(KEY, project_id, "gen-1", &query.mode).unwrap();
            let position = cursor.resume(query.after.as_deref())?;
            let (entries, next) = match &query.mode {
                TreeMode::Files => {
                    let rows = (position..(position + TREE_PAGE_SIZE as u64).min(101))
                        .map(|i| FileEntry {
                            path: format!("file-{i:03}.rs"),
                            language: "rust".to_owned(),
                        })
                        .collect();
                    let next = (position == 0).then(|| cursor.next(TREE_PAGE_SIZE as u64));
                    (TreeEntries::Files(rows), next)
                }
                TreeMode::Symbols { file } => {
                    assert_eq!(file, "src/café +&%=.rs");
                    (
                        TreeEntries::Symbols(vec![SymbolEntry {
                            id: 1,
                            parent_id: None,
                            name: "main".to_owned(),
                            qn: format!("{file}::main"),
                            kind: "function".to_owned(),
                            line: 2,
                        }]),
                        None,
                    )
                }
            };
            self.answer(TreePage {
                generation: "gen-1".to_owned(),
                entries,
                next,
            })
        }

        fn graph(
            &mut self,
            project_id: &ProjectId,
            after: Option<&str>,
        ) -> Result<Value, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            self.answer(json!({"project_id": project_id, "generation": "gen-1", "nodes": [], "edges": [], "next": after}))
        }

        fn graph_viewport(
            &mut self,
            project_id: &ProjectId,
            query: &ViewportQuery,
        ) -> Result<Value, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            self.answer(
                json!({"limit": query.limit, "types": query.types, "min_x": query.bounds.min_x}),
            )
        }

        fn graph_stats(&mut self, project_id: &ProjectId) -> Result<Value, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            self.answer(json!({"total_nodes": 0}))
        }

        fn graph_projection(&mut self, project_id: &ProjectId) -> Result<Value, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            self.answer(json!({
                "generation": "gen-1",
                "nodes": [{"id": "1", "kind": "function", "name": "main",
                    "qn": "src/a.rs::main", "path": "src/a.rs", "start_line": 1, "end_line": 3,
                    "x": 1.5, "y": -2.0, "degree": 2}],
                "edges": [{"source": "1", "target": "2", "kind": "calls", "weight": 3}],
                "nodes_truncated": false,
                "edges_truncated": false,
            }))
        }

        fn graph_neighbors(&mut self, project_id: &ProjectId, id: i64) -> Result<Value, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            if id == 404 {
                self.calls += 1;
                return Err(ApiError::NotFound);
            }
            self.answer(json!({"id": id.to_string()}))
        }

        fn graph_health(&mut self, project_id: &ProjectId) -> Result<Value, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            self.answer(json!({"generation": "gen-1"}))
        }

        fn graph_health_orphans(
            &mut self,
            project_id: &ProjectId,
            query: &OrphansQuery,
        ) -> Result<Value, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            self.answer(json!({
                "q": query.q, "after": query.after, "limit": query.limit,
            }))
        }

        fn graph_node_blast(
            &mut self,
            project_id: &ProjectId,
            id: i64,
            query: &BlastQuery,
        ) -> Result<Value, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            if id == 404 {
                self.calls += 1;
                return Err(ApiError::NotFound);
            }
            self.answer(json!({"id": id.to_string(), "depth": query.depth, "limit": query.limit}))
        }

        fn tool(
            &mut self,
            project_id: &ProjectId,
            tool: &str,
            args: Map<String, Value>,
        ) -> Result<ToolAnswer, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            if tool != "search" {
                self.calls += 1;
                return Err(ApiError::NotFound);
            }
            assert!(args.is_empty() || args.get("query") == Some(&json!("fixture")));
            self.answer(ToolAnswer {
                envelope: tool_envelope(),
                toon: "status: error".to_owned(),
            })
        }
    }

    fn target(suffix: &str) -> String {
        format!("{PREFIX}projects/{ID}/{suffix}")
    }

    fn check_error(response: Response, status: u16, code: &str) {
        assert_eq!(response.status, status);
        assert_eq!(response.cache_control, "no-store");
        assert_eq!(response.content_type, "application/json");
        let message = response.body["error"]["message"].as_str().unwrap();
        assert!(!message.is_empty());
        assert_eq!(
            response.body,
            json!({"error": {"code": code, "message": message}})
        );
    }

    #[test]
    fn lists_projects_tools_and_telemetry() {
        let mut fake = Fake::default();
        let roots = fake.request("GET", "/webui/api/projects", b"");
        assert_eq!(roots.status, 200);
        assert_eq!(
            roots.body,
            json!({"projects": [{"id": ID, "name": "Fixture", "root": ROOT}]})
        );
        assert_ne!(
            ProjectId::from_canonical_root(ROOT),
            ProjectId::from_canonical_root(&format!("{ROOT}/"))
        );
        let tools = fake.request("GET", "/webui/api/tools", b"");
        assert_eq!(tools.status, 200);
        assert_eq!(
            tools.body,
            json!({"tools": [{"name": "search", "description": "Search fixture", "inputSchema": {"type": "object"}}]})
        );
        for (suffix, since) in [
            ("telemetry", None),
            ("telemetry?since=%37d", Some("7d")),
            ("telemetry?since=2026-11-01", Some("2026-11-01")),
        ] {
            let telemetry = fake.request("GET", &target(suffix), b"");
            assert_eq!(telemetry.status, 200);
            assert_eq!(
                telemetry.body,
                json!({"project_id": ID, "recording_enabled": false, "report": {"window": {"since": since}}})
            );
        }
    }

    #[test]
    fn graph_route_accepts_only_get_and_one_after() {
        let mut fake = Fake::default();
        let path = format!("/webui/api/projects/{ID}/graph");
        let first = fake.request("GET", &path, b"");
        assert_eq!(first.status, 200);
        assert_eq!(
            first.body,
            json!({"project_id": ID, "generation": "gen-1", "nodes": [], "edges": [], "next": null})
        );
        let next = fake.request("GET", &format!("{path}?after=a%2Bb"), b"");
        assert_eq!(next.body["next"], "a+b");
        for query in ["file=src/main.rs", "after=a&after=b", "after="] {
            assert_eq!(
                fake.request("GET", &format!("{path}?{query}"), b"").status,
                400
            );
        }
        let denied = fake.request("POST", &path, b"{}");
        assert_eq!((denied.status, denied.allow), (405, Some("GET")));
        assert_eq!(fake.calls, 2);
    }

    #[test]
    fn graph_viewport_stats_neighbors_routes_and_validation() {
        let mut fake = Fake::default();
        let base = format!("/webui/api/projects/{ID}/graph");
        let ok = fake.request(
            "GET",
            &format!("{base}/viewport?min_x=0&max_x=1&min_y=0&max_y=1"),
            b"",
        );
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body["limit"], VIEWPORT_DEFAULT_LIMIT);
        let typed = fake.request(
            "GET",
            &format!(
                "{base}/viewport?min_x=-2.5&max_x=1&min_y=0&max_y=1&limit=5000&types=function,class"
            ),
            b"",
        );
        assert_eq!(typed.body["limit"], 5000);
        assert_eq!(typed.body["types"], json!(["function", "class"]));
        for query in [
            "min_x=0&max_x=1&min_y=0&max_y=1&limit=0",
            "min_x=0&max_x=1&min_y=0&max_y=1&limit=5001",
            "min_x=1&max_x=0&min_y=0&max_y=1",
            "min_x=0&max_x=NaN&min_y=0&max_y=1",
            "min_x=0&max_x=inf&min_y=0&max_y=1",
            "min_x=0&max_x=1&min_y=0",
            "min_x=0&max_x=1&min_y=0&max_y=1&types=a;b",
            "min_x=0&max_x=1&min_y=0&max_y=1&types=a,,b",
            "min_x=0&max_x=1&min_y=0&max_y=1&extra=1",
            "min_x=0&min_x=0&max_x=1&min_y=0&max_y=1",
        ] {
            check_error(
                fake.request("GET", &format!("{base}/viewport?{query}"), b""),
                400,
                "invalid_argument",
            );
        }
        assert_eq!(
            fake.request("GET", &format!("{base}/stats"), b"").status,
            200
        );
        check_error(
            fake.request("GET", &format!("{base}/stats?x=1"), b""),
            400,
            "invalid_argument",
        );
        let node = fake.request("GET", &format!("{base}/node/42/neighbors"), b"");
        assert_eq!(node.body, json!({"id": "42"}));
        check_error(
            fake.request("GET", &format!("{base}/node/abc/neighbors"), b""),
            400,
            "invalid_argument",
        );
        check_error(
            fake.request("GET", &format!("{base}/node/404/neighbors"), b""),
            404,
            "not_found",
        );
        let denied = fake.request("POST", &format!("{base}/stats"), b"{}");
        assert_eq!(denied.allow, Some("GET"));
    }

    #[test]
    fn graph_projection_route_serves_the_whole_graph_on_canonical_and_alias() {
        let mut fake = Fake::default();
        let canonical = format!("/webui/api/projects/{ID}/graph/projection");
        let ok = fake.request("GET", &canonical, b"");
        assert_eq!(ok.status, 200);
        assert_eq!(ok.body["generation"], "gen-1");
        assert_eq!(ok.body["nodes"][0]["id"], "1");
        assert_eq!(ok.body["nodes"][0]["degree"], 2);
        assert_eq!(ok.body["edges"][0]["kind"], "calls");
        assert_eq!(ok.body["nodes_truncated"], false);
        assert_eq!(ok.body["edges_truncated"], false);
        let aliased = fake.request(
            "GET",
            &format!("/api/graph/projection?project_id={ID}"),
            b"",
        );
        assert_eq!(aliased.status, 200);
        assert_eq!(aliased.body, ok.body);
        check_error(
            fake.request("GET", "/api/graph/projection", b""),
            400,
            "invalid_argument",
        );
        check_error(
            fake.request(
                "GET",
                &format!("/api/graph/projection?project_id={ID}&x=1"),
                b"",
            ),
            400,
            "invalid_argument",
        );
        check_error(
            fake.request("GET", &format!("{canonical}?limit=1"), b""),
            400,
            "invalid_argument",
        );
        let denied = fake.request("POST", &canonical, b"{}");
        assert_eq!(denied.allow, Some("GET"));
        check_error(denied, 405, "method_not_allowed");
        assert_eq!(fake.calls, 2);
    }

    #[test]
    fn graph_alias_requires_project_id_and_rejects_extra_keys() {
        let mut fake = Fake::default();
        let bounds = "min_x=0&max_x=1&min_y=0&max_y=1";
        let ok = fake.request(
            "GET",
            &format!("/api/graph/viewport?project_id={ID}&{bounds}"),
            b"",
        );
        assert_eq!(ok.status, 200);
        assert_eq!(
            fake.request("GET", &format!("/api/graph/stats?project_id={ID}"), b"")
                .status,
            200
        );
        assert_eq!(
            fake.request(
                "GET",
                &format!("/api/graph/node/7/neighbors?project_id={ID}"),
                b""
            )
            .body,
            json!({"id": "7"})
        );
        for path in [
            "/api/graph/stats".to_string(),
            format!("/api/graph/viewport?{bounds}"),
            format!("/api/graph/stats?project_id={ID}&x=1"),
            "/api/graph/stats?project_id=BAD".to_string(),
            "/api/graph/node/7/neighbors".to_string(),
            format!("/api/graph/unknown?project_id={ID}"),
        ] {
            let status = fake.request("GET", &path, b"").status;
            assert!(status == 400 || status == 404, "{path} -> {status}");
        }
        assert_eq!(
            fake.request("POST", &format!("/api/graph/stats?project_id={ID}"), b"{}")
                .allow,
            Some("GET")
        );
    }

    #[test]
    fn tree_pages_and_symbol_shape() {
        let mut fake = Fake::default();
        let first = fake.request("GET", &target("tree"), b"");
        assert_eq!(first.status, 200);
        assert_eq!(first.body["project_id"], ID);
        assert_eq!(first.body["generation"], "gen-1");
        assert_eq!(
            first.body["entries"].as_array().unwrap().len(),
            TREE_PAGE_SIZE
        );
        assert_eq!(
            first.body["entries"][0],
            json!({"path": "file-000.rs", "language": "rust"})
        );
        let after = first.body["next"].as_str().unwrap();
        let last = fake.request("GET", &target(&format!("tree?after={after}")), b"");
        assert_eq!(last.status, 200);
        assert_eq!(
            last.body,
            json!({"project_id": ID, "generation": "gen-1", "entries": [{"path": "file-100.rs", "language": "rust"}], "next": null})
        );
        let symbols = fake.request(
            "GET",
            &target("tree?file=src%2fcaf%C3%A9+%2B%26%25%3D.rs"),
            b"",
        );
        assert_eq!(symbols.status, 200);
        assert_eq!(
            symbols.body,
            json!({"project_id": ID, "generation": "gen-1", "entries": [{
            "id": 1, "parent_id": null, "name": "main", "qn": "src/café +&%=.rs::main", "kind": "function", "line": 2,
        }], "next": null})
        );
        let mixed = fake.request(
            "GET",
            &target(&format!("tree?after={after}&file=src%2Ffixture.rs")),
            b"",
        );
        check_error(mixed, 409, "stale_cursor");
    }

    #[test]
    fn cursor_binds_project_generation_mode_and_exact_file() {
        let project = ProjectId::from_canonical_root(ROOT);
        let other = ProjectId::from_canonical_root("/fixtures/other");
        let symbols = |file: &str| TreeMode::Symbols {
            file: file.to_owned(),
        };
        let cursor = TreeCursor::new(KEY, &project, "gen-1", &symbols("src/one.rs")).unwrap();
        let token = cursor.next(100);
        assert_eq!(cursor.resume(Some(&token)), Ok(100));
        assert_eq!(cursor.resume(None), Ok(0));
        assert_eq!(cursor.resume(Some("junk")), Err(ApiError::InvalidArgument));
        for (id, generation, mode) in [
            (&other, "gen-1", symbols("src/one.rs")),
            (&project, "gen-2", symbols("src/one.rs")),
            (&project, "gen-1", TreeMode::Files),
            (&project, "gen-1", symbols("src/two.rs")),
        ] {
            let cursor = TreeCursor::new(KEY, id, generation, &mode).unwrap();
            assert_eq!(cursor.resume(Some(&token)), Err(ApiError::StaleCursor));
        }
    }

    #[test]
    fn rejects_bad_queries_before_handler() {
        let mut fake = Fake::default();
        for suffix in [
            "telemetry?since=",
            "telemetry?since=0d",
            "telemetry?since=2026-02-30",
            "telemetry?since=7d&%73ince=7d",
            "telemetry?file=a",
            "telemetry?since=7d&",
            "tree?file=%",
            "tree?file=%2",
            "tree?file=%xz",
            "tree?file=%FF",
            "tree?file=%00",
            "tree?file=",
            "tree?file",
            "tree?=x",
            "tree?after=",
            "tree?file=a&file=b",
            "tree?after=a&after=b",
            "tree?file=a&after=b&limit=1",
            "tree?limit=1",
            "tree?file=../outside",
            "tree?file=%2Fabsolute",
            "tree?file=src%5Cfile.rs",
        ] {
            check_error(
                fake.request("GET", &target(suffix), b""),
                400,
                "invalid_argument",
            );
        }
        check_error(
            fake.request("GET", "/webui/api/projects?extra=field", b""),
            400,
            "invalid_argument",
        );
        check_error(
            fake.request(
                "GET",
                &format!("{PREFIX}projects/{}/tree", ID.to_uppercase()),
                b"",
            ),
            400,
            "invalid_argument",
        );
        assert_eq!(fake.calls, 0);
    }

    #[test]
    fn body_must_be_one_object_and_fit_cap() {
        let mut fake = Fake::default();
        let tool = target("tools/search");
        for body in [
            b"".as_slice(),
            b"[]",
            b"null",
            b"true",
            br#""text""#,
            b"{",
            b"{} {}",
            b"{\xff}",
        ] {
            check_error(fake.request("POST", &tool, body), 400, "invalid_argument");
        }
        check_error(
            fake.request("POST", &target("tools/search?query=fixture"), b"{}"),
            400,
            "invalid_argument",
        );
        let mut exact = b"{}".to_vec();
        exact.resize(MAX_BODY_BYTES, b' ');
        assert_eq!(fake.request("POST", &tool, &exact).status, 200);
        exact.push(b' ');
        check_error(fake.request("POST", &tool, &exact), 413, "body_too_large");
        check_error(
            fake.request("GET", "/webui/api/projects", &exact),
            413,
            "body_too_large",
        );
        assert_eq!(fake.calls, 1);
    }

    #[test]
    fn tool_envelope_unchanged_even_on_error() {
        let mut fake = Fake::default();
        let tool = fake.request("POST", &target("tools/search"), br#"{"query":"fixture"}"#);
        assert_eq!(tool.status, 200);
        assert_eq!(
            tool.body,
            json!({"envelope": tool_envelope(), "toon": "status: error"})
        );
        check_error(
            fake.request("POST", &target("tools/unknown"), b"{}"),
            404,
            "not_found",
        );
    }

    #[test]
    fn unknown_paths_and_wrong_methods_are_distinct() {
        let mut fake = Fake::default();
        for path in [
            "/projects",
            "/webui/api/project",
            "/webui/api/tools/",
            &target("tools/search/extra"),
            &target("tools/"),
        ] {
            check_error(fake.request("GET", path, b""), 404, "not_found");
        }
        for (method, path, allow) in [
            ("POST", "/webui/api/projects", "GET"),
            ("HEAD", "/webui/api/tools", "GET"),
            ("POST", &target("telemetry?since=%"), "GET"),
            ("DELETE", &target("tree"), "GET"),
            ("GET", &target("tools/search"), "POST"),
        ] {
            let response = fake.request(method, path, b"");
            assert_eq!(response.allow, Some(allow));
            check_error(response, 405, "method_not_allowed");
        }
        assert_eq!(fake.calls, 0);
    }

    #[test]
    fn tree_response_rejects_oversized_and_short_nonfinal_pages() {
        let id = ProjectId::from_canonical_root(ROOT);
        for (len, next) in [(101, None), (99, Some("continuation".to_owned()))] {
            let entries = (0..len)
                .map(|i| FileEntry {
                    path: format!("file-{i:03}.rs"),
                    language: "rust".to_owned(),
                })
                .collect();
            let page = TreePage {
                generation: "gen-1".to_owned(),
                entries: TreeEntries::Files(entries),
                next,
            };
            check_error(Response::tree(&id, &TreeMode::Files, page), 500, "internal");
        }
    }

    #[test]
    fn health_routes_parse_queries_and_reject_out_of_range_ones() {
        let mut fake = Fake::default();
        let base = format!("/webui/api/projects/{ID}/graph");
        let health = fake.request("GET", &format!("{base}/health"), b"");
        assert_eq!(health.status, 200);
        assert_eq!(health.body, json!({"generation": "gen-1"}));
        check_error(
            fake.request("GET", &format!("{base}/health?limit=1"), b""),
            400,
            "invalid_argument",
        );

        let orphans = fake.request("GET", &format!("{base}/health/orphans"), b"");
        assert_eq!(orphans.status, 200);
        assert_eq!(
            orphans.body,
            json!({"q": null, "after": null, "limit": ORPHAN_PAGE_DEFAULT})
        );
        let filtered = fake.request(
            "GET",
            &format!("{base}/health/orphans?q=caf%C3%A9%20main&after=20&limit=5"),
            b"",
        );
        assert_eq!(
            filtered.body,
            json!({"q": "café main", "after": 20, "limit": 5})
        );
        let longest = "a".repeat(MAX_QUERY_CHARS);
        assert_eq!(
            fake.request("GET", &format!("{base}/health/orphans?q={longest}"), b"")
                .status,
            200
        );
        for query in [
            "limit=0".to_owned(),
            "limit=201".to_owned(),
            "after=-1".to_owned(),
            "after=1.5".to_owned(),
            "after=+1".to_owned(),
            "q=".to_owned(),
            "q=a&q=b".to_owned(),
            "depth=1".to_owned(),
            format!("q={longest}a"),
        ] {
            check_error(
                fake.request("GET", &format!("{base}/health/orphans?{query}"), b""),
                400,
                "invalid_argument",
            );
        }

        let blast = fake.request("GET", &format!("{base}/node/7/blast"), b"");
        assert_eq!(blast.status, 200);
        assert_eq!(
            blast.body,
            json!({"id": "7", "depth": null, "limit": BLAST_DEPENDENTS_MAX})
        );
        let bounded = fake.request("GET", &format!("{base}/node/7/blast?depth=3&limit=25"), b"");
        assert_eq!(bounded.body, json!({"id": "7", "depth": 3, "limit": 25}));
        assert_eq!(
            fake.request("GET", &format!("{base}/node/7/blast?depth=all"), b"")
                .body,
            blast.body
        );
        for query in [
            "depth=0",
            "depth=65",
            "depth=deep",
            "limit=0",
            "limit=501",
            "after=1",
        ] {
            check_error(
                fake.request("GET", &format!("{base}/node/7/blast?{query}"), b""),
                400,
                "invalid_argument",
            );
        }
        check_error(
            fake.request("GET", &format!("{base}/node/abc/blast"), b""),
            400,
            "invalid_argument",
        );
        check_error(
            fake.request("GET", &format!("{base}/node/404/blast"), b""),
            404,
            "not_found",
        );
        let denied = fake.request("POST", &format!("{base}/health"), b"{}");
        assert_eq!(denied.allow, Some("GET"));
        // The health routes are canonical only: no `/api/graph` alias answers them.
        for path in [
            format!("/api/graph/health?project_id={ID}"),
            format!("/api/graph/health/orphans?project_id={ID}"),
            format!("/api/graph/node/7/blast?project_id={ID}"),
        ] {
            check_error(fake.request("GET", &path, b""), 404, "not_found");
        }
    }

    #[test]
    fn service_refusals_are_api_errors() {
        for (error, status, code) in [
            (ApiError::NotIndexed, 409, "not_indexed"),
            (ApiError::StaleCursor, 409, "stale_cursor"),
            (ApiError::Busy, 503, "busy"),
            (ApiError::InvalidArgument, 400, "invalid_argument"),
        ] {
            let mut fake = Fake {
                error: Some(error),
                ..Fake::default()
            };
            check_error(fake.request("GET", &target("tree"), b""), status, code);
        }
        let response = Response::error(ApiError::InvalidArgument);
        assert_eq!(
            response.body,
            json!({"error": {"code": "invalid_argument", "message": "Invalid WebUI API argument."}})
        );
    }
}
