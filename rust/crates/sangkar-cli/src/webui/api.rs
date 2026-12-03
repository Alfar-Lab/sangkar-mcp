//! Pure routing and JSON responses. The HTTP adapter must check same-origin before reading a
//! body, and stop reading once the body limit is exceeded. No registry, graph, or log I/O here.

use sangkar_core::cursor::{Cursor, CursorExpectation, CursorPayload, CursorResult};
use sangkar_core::envelope::Envelope;
use sangkar_core::errors::{AppError, ErrorCode};
use sangkar_domain::diff::sha256_hex;
use sangkar_telemetry::report::is_since_literal;
use serde::Serialize;
use serde_json::{Map, Value, json};

pub const MAX_BODY_BYTES: usize = 64 * 1024;
pub const TREE_PAGE_SIZE: usize = 100;
const PREFIX: &str = "/webui/api/";
const TREE_CURSOR_TOOL: &str = "webui.tree";

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ProjectId(String);

impl ProjectId {
    /// Hash the registry's exact UTF-8 spelling, without canonicalizing again or using lossy text.
    #[must_use]
    pub fn from_canonical_root(root: &str) -> Self {
        Self(sha256_hex(root.as_bytes()))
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
    MethodNotAllowed { allow: &'static str },
    NotIndexed,
    StaleCursor,
    BodyTooLarge,
    Busy,
    Internal,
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

    fn tool(envelope: Envelope<Value>) -> Self {
        Self::json(200, json!(envelope))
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
    fn tool(
        &mut self,
        project_id: &ProjectId,
        tool: &str,
        args: Map<String, Value>,
    ) -> Result<Envelope<Value>, ApiError>;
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
    let path = path.strip_prefix(PREFIX).ok_or(ApiError::NotFound)?;
    let invalid = ApiError::InvalidArgument;
    let segments: Vec<_> = path.split('/').take(5).collect();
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

        fn tool(
            &mut self,
            project_id: &ProjectId,
            tool: &str,
            args: Map<String, Value>,
        ) -> Result<Envelope<Value>, ApiError> {
            assert_eq!(project_id.as_str(), ID);
            if tool != "search" {
                self.calls += 1;
                return Err(ApiError::NotFound);
            }
            assert!(args.is_empty() || args.get("query") == Some(&json!("fixture")));
            self.answer(tool_envelope())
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
        assert_eq!(tool.body, json!(tool_envelope()));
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
