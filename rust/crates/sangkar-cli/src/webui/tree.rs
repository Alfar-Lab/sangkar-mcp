//! Keyset pages from the WebUI's published graph: indexed files, file symbols, and graph rows.
//! Signed continuations bind the key to its project, mode and generation.

#![allow(dead_code, reason = "the WebUI service is wired separately")]

use sangkar_core::config::AppConfig;
use sangkar_core::cursor::{Cursor, CursorExpectation, CursorPayload, CursorResult};
use sangkar_domain::diff::sha256_hex;
use sangkar_store::read::reader::GraphReader;
use serde_json::{Value, json};

use super::api::{ApiError, FileEntry, SymbolEntry, TREE_PAGE_SIZE};
use crate::mcp::{Opened, opened};

/// Shared snapshot cursor namespace, distinct from MCP tool pagination. Each mode has its own scope.
const TREE_TOOL: &str = "webui.tree";
/// `PATH_MAX` on Linux. A key that is a path is carried as its JSON form, which at most doubles the
/// path's bytes for the escapes a path needs.
const MAX_KEY_BYTES: usize = 4096;
/// Room for the fixed JSON fields: two 64-char digests, the generation and the keys' quotes.
const MAX_JSON_BYTES: usize = 2 * MAX_KEY_BYTES + 1024;
/// The hex of the JSON form. Bounds the segment before it is decoded, so an oversize token costs
/// nothing to refuse.
const MAX_OUTER_HEX: usize = 2 * MAX_JSON_BYTES;
const MAX_GENERATION_BYTES: usize = 256;

/// One page of the tree for `project_id`: the files when `file` is `None`, else that file's symbols.
/// `after` is the `next` of the previous page; it is authenticated before it names any row.
pub fn page(
    config: &AppConfig,
    project_id: &str,
    file: Option<&str>,
    after: Option<&str>,
) -> Result<Value, ApiError> {
    let scope = scope_of(file);
    let (store, generation) = match opened(config) {
        Opened::Ready { facts, store, .. } if !facts.generation.is_empty() => {
            (store, facts.generation)
        }
        Opened::Ready { .. } | Opened::Absent(_) => return Err(ApiError::NotIndexed),
        Opened::Refused { .. } => return Err(ApiError::Internal),
    };
    let after = match after {
        None => None,
        Some(token) => {
            let claims = verify(config, token)?;
            // Checked after the signature: a forged key already failed as `invalid_argument`, so a
            // mismatch here is a genuine token for another call or a rolled-over generation.
            if claims.project_id != project_id
                || claims.scope != scope
                || claims.generation != generation
            {
                return Err(ApiError::StaleCursor);
            }
            Some(claims.key)
        }
    };
    let reader = store.reader();
    let (entries, next) = match file {
        None => {
            let mut rows = reader
                .paths_page(after.as_deref(), TREE_PAGE_SIZE + 1)
                .map_err(|_| ApiError::Internal)?;
            // One row past the page says whether another page exists; it is never returned.
            let more = rows.len() > TREE_PAGE_SIZE;
            rows.truncate(TREE_PAGE_SIZE);
            let next = match rows.last() {
                Some(row) if more => {
                    Some(mint(config, project_id, &scope, &generation, &row.path)?)
                }
                _ => None,
            };
            let entries: Vec<FileEntry> = rows
                .into_iter()
                .map(|row| FileEntry {
                    path: row.path,
                    language: row.language,
                })
                .collect();
            (json!(entries), next)
        }
        Some(file) => {
            let indexed = reader
                .file_by_path(file)
                .map_err(|_| ApiError::Internal)?
                .ok_or(ApiError::NotFound)?;
            let after = after
                .map(|key| key.parse::<i64>().map_err(|_| ApiError::InvalidArgument))
                .transpose()?;
            let mut rows = reader
                .file_symbols_page(indexed.id, after, TREE_PAGE_SIZE + 1)
                .map_err(|_| ApiError::Internal)?;
            let more = rows.len() > TREE_PAGE_SIZE;
            rows.truncate(TREE_PAGE_SIZE);
            let next = match rows.last() {
                Some(node) if more => Some(mint(
                    config,
                    project_id,
                    &scope,
                    &generation,
                    &node.id.to_string(),
                )?),
                _ => None,
            };
            let entries: Vec<SymbolEntry> = rows
                .into_iter()
                .map(|node| SymbolEntry {
                    id: node.id,
                    parent_id: node.parent_id,
                    name: node.name,
                    qn: node.qn,
                    kind: node.kind,
                    line: node.start_line,
                })
                .collect();
            (json!(entries), next)
        }
    };
    Ok(json!({
        "project_id": project_id,
        "generation": generation,
        "entries": entries,
        "next": next,
    }))
}

const GRAPH_NODES: usize = 500;
const GRAPH_EDGES: usize = 2_000;

/// Pages list nodes first, then resolved edges. The lookahead row is the next inclusive key.
pub fn graph_page(
    config: &AppConfig,
    project_id: &str,
    after: Option<&str>,
) -> Result<Value, ApiError> {
    let (store, generation) = match opened(config) {
        Opened::Ready { facts, store, .. } if !facts.generation.is_empty() => {
            (store, facts.generation)
        }
        Opened::Ready { .. } | Opened::Absent(_) => return Err(ApiError::NotIndexed),
        Opened::Refused { .. } => return Err(ApiError::Internal),
    };
    let node_scope = sha256_hex(b"webui.graph.nodes");
    let edge_scope = sha256_hex(b"webui.graph.edges");
    let (reading_nodes, start) = match after {
        None => (true, i64::MIN),
        Some(token) => {
            let claims = verify(config, token)?;
            if claims.project_id != project_id || claims.generation != generation {
                return Err(ApiError::StaleCursor);
            }
            let reading_nodes = if claims.scope == node_scope {
                true
            } else if claims.scope == edge_scope {
                false
            } else {
                return Err(ApiError::StaleCursor);
            };
            let key = claims
                .key
                .parse::<i64>()
                .map_err(|_| ApiError::InvalidArgument)?;
            (reading_nodes, key)
        }
    };
    let reader = store.reader();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let node_next = if reading_nodes {
        let mut rows = reader
            .graph_nodes_page(start, GRAPH_NODES + 1)
            .map_err(|_| ApiError::Internal)?;
        let next = (rows.len() > GRAPH_NODES).then(|| rows.pop().unwrap().id);
        nodes = rows.into_iter().map(|row| json!({
            "id": row.id, "kind": row.kind, "qn": row.qn, "name": row.name, "file": row.file,
        })).collect();
        next
    } else {
        None
    };
    let next = if let Some(key) = node_next {
        Some(mint(
            config,
            project_id,
            &node_scope,
            &generation,
            &key.to_string(),
        )?)
    } else {
        let start = if reading_nodes { i64::MIN } else { start };
        let mut rows = reader
            .graph_edges_page(start, GRAPH_EDGES + 1)
            .map_err(|_| ApiError::Internal)?;
        let edge_next = (rows.len() > GRAPH_EDGES).then(|| rows.pop().unwrap().0);
        edges = rows
            .into_iter()
            .map(|(_, src, dst)| json!({"src": src, "dst": dst}))
            .collect();
        edge_next
            .map(|key| {
                mint(
                    config,
                    project_id,
                    &edge_scope,
                    &generation,
                    &key.to_string(),
                )
            })
            .transpose()?
    };
    Ok(
        json!({"project_id": project_id, "generation": generation, "nodes": nodes, "edges": edges, "next": next}),
    )
}

/// What a continuation authenticates: the project it was minted for, the scope digest of its mode and
/// file (when applicable), the generation it reads and the key where it resumes.
struct Claims {
    project_id: String,
    scope: String,
    generation: String,
    key: String,
}

/// Authenticates `token` against its own claims, not the caller's. The caller compares the claims
/// after this returns, so a key edited after signing fails the signature here and nothing else.
fn verify(config: &AppConfig, token: &str) -> Result<Claims, ApiError> {
    // The key segment is hex and has no dot, so the first dot separates it from the core token, which
    // has exactly one of its own.
    let (outer, core) = token.split_once('.').ok_or(ApiError::InvalidArgument)?;
    if outer.len() > MAX_OUTER_HEX {
        return Err(ApiError::InvalidArgument);
    }
    let claims = unhex(outer)
        .and_then(|bytes| claims_of(&bytes))
        .ok_or(ApiError::InvalidArgument)?;
    let expectation = CursorExpectation {
        generation: claims.generation.clone(),
        tool: TREE_TOOL.to_owned(),
        args_hash: args_hash(&claims.scope, outer),
    };
    match cursor_for(config, &claims.project_id)?.verify(core, &expectation) {
        CursorResult::Accepted { position: 0 } => Ok(claims),
        // The claims are the signed ones, so a core refusal means the token was altered.
        _ => Err(ApiError::InvalidArgument),
    }
}

/// The inner shape: exactly the four claims as strings, digests as 64 lowercase hex, and bounded
/// generation and key lengths.
fn claims_of(bytes: &[u8]) -> Option<Claims> {
    let Value::Object(fields) = serde_json::from_slice::<Value>(bytes).ok()? else {
        return None;
    };
    if fields.len() != 4 {
        return None;
    }
    let text = |name: &str| fields.get(name).and_then(Value::as_str).map(str::to_owned);
    let claims = Claims {
        project_id: text("project_id")?,
        scope: text("scope")?,
        generation: text("generation")?,
        key: text("key")?,
    };
    let digest = |value: &str| {
        value.len() == 64
            && value
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    let shaped = digest(&claims.project_id)
        && digest(&claims.scope)
        && (1..=MAX_GENERATION_BYTES).contains(&claims.generation.len())
        && claims.key.len() <= MAX_KEY_BYTES;
    shaped.then_some(claims)
}

/// Mints the continuation after `key`: the key segment, then the core signature over it.
fn mint(
    config: &AppConfig,
    project_id: &str,
    scope: &str,
    generation: &str,
    key: &str,
) -> Result<String, ApiError> {
    // A key the verifier would refuse must not be handed out: the client would only get a 400 on the
    // next page. Both limits are the server's own, so this is an internal failure.
    if key.len() > MAX_KEY_BYTES {
        return Err(ApiError::Internal);
    }
    let claims = json!({
        "project_id": project_id,
        "scope": scope,
        "generation": generation,
        "key": key,
    });
    let outer = hex_of(claims.to_string().as_bytes());
    if outer.len() > MAX_OUTER_HEX {
        return Err(ApiError::Internal);
    }
    sign(config, project_id, scope, generation, &outer)
}

/// Signs a key segment. The core token pins the generation, the tool and `args_hash`, which covers
/// the key segment itself; `position` is always `0` because the key is the position.
fn sign(
    config: &AppConfig,
    project_id: &str,
    scope: &str,
    generation: &str,
    outer: &str,
) -> Result<String, ApiError> {
    let payload = CursorPayload {
        generation: generation.to_owned(),
        tool: TREE_TOOL.to_owned(),
        args_hash: args_hash(scope, outer),
        position: 0,
    };
    let core = cursor_for(config, project_id)?.sign(&payload);
    Ok(format!("{outer}.{core}"))
}

/// The core cursor bound to `project_id` as its repo, so a token from one project never verifies in
/// another.
fn cursor_for(config: &AppConfig, project_id: &str) -> Result<Cursor, ApiError> {
    Cursor::new(config.cursor_key.clone(), Some(project_id.to_owned()))
        .map_err(|_| ApiError::Internal)
}

/// Digest of the exact mode and file. The JSON tuple keeps `["files", null]` and any file path apart.
fn scope_of(file: Option<&str>) -> String {
    let tuple = match file {
        None => json!(["files", null]),
        Some(file) => json!(["symbols", file]),
    };
    sha256_hex(tuple.to_string().as_bytes())
}

/// The core `args_hash`: the tool, the scope digest and the key segment as one JSON tuple, so no two
/// different triples serialize alike.
fn args_hash(scope: &str, outer: &str) -> String {
    sha256_hex(json!([TREE_TOOL, scope, outer]).to_string().as_bytes())
}

fn hex_of(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Decodes lowercase hex only. Uppercase or any other byte is a different spelling of the same bytes,
/// and the signature covers the spelling, so it is refused.
fn unhex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2)
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use sangkar_core::config::load_config;
    use sangkar_store::db::open_writer;
    use sangkar_store::migrate::migrate;
    use sangkar_store::migrations::schema_version;
    use sangkar_store::pool::DATABASE_FILE;
    use serde_json::json;

    use super::*;
    use crate::webui::api::ProjectId;

    struct Fixture {
        dir: PathBuf,
        config: AppConfig,
        project: String,
    }

    impl Fixture {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "sangkar-webui-tree-{label}-{}-{nanos}",
                std::process::id()
            ));
            let root = dir.join("repo");
            let home = dir.join("home");
            fs::create_dir_all(&root).unwrap();
            fs::create_dir_all(&home).unwrap();
            let root = root.canonicalize().unwrap();
            let config = load_config(
                &[
                    format!("--repo-root={}", root.display()),
                    format!("--data-dir={}", dir.join("data").display()),
                ],
                &|name| match name {
                    "HOME" | "SANGKAR_HOME" => Some(home.display().to_string()),
                    _ => None,
                },
                &dir,
            )
            .unwrap();
            let project = ProjectId::from_canonical_root(&root.display().to_string())
                .as_str()
                .to_owned();
            Self {
                dir,
                config,
                project,
            }
        }

        fn page(&self, file: Option<&str>, after: Option<&str>) -> Result<Value, ApiError> {
            page(&self.config, &self.project, file, after)
        }

        fn first_token(&self, file: Option<&str>) -> String {
            self.page(file, None).unwrap()["next"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn paths(count: usize) -> Vec<String> {
        (0..count).map(|n| format!("src/f{n:03}.rs")).collect()
    }

    /// Publishes `generation` the way a worker leaves `graph.db`: the schema, one generation row, the
    /// `meta` keys the reader reads, `paths` as files with ids from 1, and `nodes` as
    /// `(id, file_id, parent_id, name)`.
    fn write_graph(
        config: &AppConfig,
        generation: &str,
        paths: &[String],
        nodes: &[(i64, i64, Option<i64>, String)],
    ) {
        fs::create_dir_all(&config.data_dir).unwrap();
        let mut conn = open_writer(config.data_dir.join(DATABASE_FILE)).unwrap();
        migrate(conn.connection_mut()).unwrap();
        let mut sql = format!(
            "INSERT INTO generation (id, seq, published_at, base_commit, worktree_dirty, files_indexed, \
               nodes, edges, duration_ms, mode, status) \
             VALUES ('{generation}', 1, '2026-11-19T09:00:00.000Z', NULL, 0, {files}, {count}, 0, 12, \
               'full', 'ok');\n\
             INSERT OR REPLACE INTO meta (key, value) VALUES ('generation', '{generation}'), \
               ('project_name', 'tree-fixture'), ('project_root', '{root}'), \
               ('schema_version', '{version}');\n",
            files = paths.len(),
            count = nodes.len(),
            root = config.repo_root.display(),
            version = schema_version(),
        );
        for (index, path) in paths.iter().enumerate() {
            let id = index + 1;
            sql += &format!(
                "INSERT INTO file (id, path, language, sha256, size, line_count, parse_status, \
                   parse_error_ranges, indexed_generation) \
                 VALUES ({id}, '{path}', 'rust', '{id:064x}', 1, 1, 'ok', NULL, '{generation}');\n"
            );
        }
        for (id, file, parent, name) in nodes {
            let parent = parent.map_or_else(|| "NULL".to_owned(), |parent| parent.to_string());
            sql += &format!(
                "INSERT INTO node (id, file_id, parent_id, kind, subkind, name, qn, start_line, \
                   end_line, signature, docstring, is_test, props) \
                 VALUES ({id}, {file}, {parent}, 'function', NULL, '{name}', '{name}', {id}, {id}, \
                   NULL, NULL, 0, '{{}}');\n"
            );
        }
        conn.connection().execute_batch(&sql).unwrap();
        conn.close().unwrap();
    }

    /// Moves the live graph to `generation` the way a later publish would, without touching rows.
    fn roll_over(config: &AppConfig, generation: &str) {
        let conn = open_writer(config.data_dir.join(DATABASE_FILE)).unwrap();
        conn.connection()
            .execute_batch(&format!(
                "UPDATE meta SET value = '{generation}' WHERE key = 'generation';"
            ))
            .unwrap();
        conn.close().unwrap();
    }

    #[test]
    fn graph_pages_complete_one_generation_and_reject_wrong_scope() {
        let fx = Fixture::new("overview");
        let nodes: Vec<_> = (1..=(GRAPH_NODES + 1) as i64)
            .map(|id| (id * 3, 1, None, format!("symbol_{id}")))
            .collect();
        write_graph(&fx.config, "g1", &paths(101), &nodes);
        let conn = open_writer(fx.config.data_dir.join(DATABASE_FILE)).unwrap();
        conn.connection().execute_batch(&format!(
            "UPDATE node SET kind = 'file' WHERE id = 3;
             WITH RECURSIVE counter(n) AS (VALUES(1) UNION ALL SELECT n + 1 FROM counter WHERE n < {})
             INSERT INTO edge (id, src_id, dst_id, kind, tier, file_id, line)
             SELECT n * 2, 3, 6, 'calls', 'exact', 1, n FROM counter;", GRAPH_EDGES + 1,
        )).unwrap();
        conn.close().unwrap();
        let page = |after: Option<&str>| graph_page(&fx.config, &fx.project, after);
        let first = page(None).unwrap();
        assert_eq!(first["generation"], "g1");
        assert_eq!(first["nodes"].as_array().unwrap().len(), GRAPH_NODES);
        assert_eq!(
            first["nodes"][0],
            json!({"id":3,"kind":"file","qn":"symbol_1","name":"symbol_1","file":"src/f000.rs"})
        );
        assert_eq!(first["edges"], json!([]));
        let node_token = first["next"].as_str().unwrap();
        let second = page(Some(node_token)).unwrap();
        assert_eq!(second["nodes"].as_array().unwrap().len(), 1);
        assert_eq!(second["nodes"][0]["id"], (GRAPH_NODES + 1) * 3);
        assert_eq!(second["edges"].as_array().unwrap().len(), GRAPH_EDGES);
        let edge_token = second["next"].as_str().unwrap();
        let last = page(Some(edge_token)).unwrap();
        assert_eq!(last["nodes"], json!([]));
        assert_eq!(last["edges"], json!([{"src": 3, "dst": 6}]));
        assert!(last["next"].is_null());

        assert_eq!(page(Some("tampered")), Err(ApiError::InvalidArgument));
        assert_eq!(
            page(Some(&fx.first_token(None))),
            Err(ApiError::StaleCursor)
        );
        assert_eq!(fx.page(None, Some(node_token)), Err(ApiError::StaleCursor));
        assert_eq!(
            graph_page(&fx.config, &"1".repeat(64), Some(edge_token)),
            Err(ApiError::StaleCursor)
        );
        roll_over(&fx.config, "g2");
        assert_eq!(page(Some(node_token)), Err(ApiError::StaleCursor));
        assert_eq!(page(Some(edge_token)), Err(ApiError::StaleCursor));
    }

    #[test]
    fn files_page_cuts_at_100_and_resumes_at_101() {
        let fx = Fixture::new("files");
        write_graph(&fx.config, "g1", &paths(101), &[]);
        let first = fx.page(None, None).unwrap();
        assert_eq!(first["entries"].as_array().unwrap().len(), TREE_PAGE_SIZE);
        assert_eq!(first["entries"][99]["path"], "src/f099.rs");
        assert_eq!(first["generation"], "g1");
        assert_eq!(first["project_id"], fx.project.as_str());
        let next = first["next"].as_str().unwrap();
        let second = fx.page(None, Some(next)).unwrap();
        assert_eq!(
            second["entries"],
            json!([{"path": "src/f100.rs", "language": "rust"}])
        );
        assert!(second["next"].is_null());
    }

    #[test]
    fn exactly_one_page_has_no_next() {
        let fx = Fixture::new("exact");
        write_graph(&fx.config, "g1", &paths(100), &[]);
        let page = fx.page(None, None).unwrap();
        assert_eq!(page["entries"].as_array().unwrap().len(), TREE_PAGE_SIZE);
        assert!(page["next"].is_null());
    }

    #[test]
    fn long_path_key_resumes_at_page_boundary() {
        let fx = Fixture::new("long");
        // 4004 bytes, under MAX_KEY_BYTES, placed as the 100th row so it is the key the first page
        // hands out.
        let long = format!("b{}.rs", "x".repeat(4000));
        let mut files: Vec<String> = (0..99).map(|n| format!("a{n:03}.rs")).collect();
        files.push(long.clone());
        files.push("c.rs".to_owned());
        write_graph(&fx.config, "g1", &files, &[]);
        let first = fx.page(None, None).unwrap();
        assert_eq!(first["entries"][99]["path"], long.as_str());
        let next = first["next"].as_str().unwrap();
        let second = fx.page(None, Some(next)).unwrap();
        assert_eq!(
            second["entries"],
            json!([{"path": "c.rs", "language": "rust"}])
        );
    }

    #[test]
    fn symbols_page_keeps_parent_id_across_the_boundary() {
        let fx = Fixture::new("symbols");
        let nodes: Vec<(i64, i64, Option<i64>, String)> = (1..=101)
            .map(|id| {
                (
                    id,
                    1,
                    if id == 1 { None } else { Some(1) },
                    format!("n{id}"),
                )
            })
            .collect();
        write_graph(&fx.config, "g1", &paths(1), &nodes);
        let first = fx.page(Some("src/f000.rs"), None).unwrap();
        let entries = first["entries"].as_array().unwrap();
        assert_eq!(entries.len(), TREE_PAGE_SIZE);
        assert_eq!(
            entries[0],
            json!({"id": 1, "parent_id": null, "name": "n1", "qn": "n1", "kind": "function", "line": 1})
        );
        assert_eq!(
            entries[99],
            json!({"id": 100, "parent_id": 1, "name": "n100", "qn": "n100", "kind": "function", "line": 100})
        );
        let next = first["next"].as_str().unwrap();
        let second = fx.page(Some("src/f000.rs"), Some(next)).unwrap();
        assert_eq!(
            second["entries"],
            json!([{"id": 101, "parent_id": 1, "name": "n101", "qn": "n101", "kind": "function", "line": 101}])
        );
        assert!(second["next"].is_null());
    }

    #[test]
    fn no_graph_is_not_indexed() {
        let fx = Fixture::new("absent");
        assert_eq!(fx.page(None, None), Err(ApiError::NotIndexed));
    }

    #[test]
    fn missing_indexed_file_is_not_found() {
        let fx = Fixture::new("missing");
        write_graph(&fx.config, "g1", &paths(1), &[]);
        assert_eq!(
            fx.page(Some("src/missing.rs"), None),
            Err(ApiError::NotFound)
        );
    }

    #[test]
    fn tampered_or_malformed_tokens_are_invalid_argument() {
        let fx = Fixture::new("tamper");
        write_graph(&fx.config, "g1", &paths(101), &[]);
        let token = fx.first_token(None);
        let (outer, core) = token.split_once('.').unwrap();
        let invalid = |token: &str| fx.page(None, Some(token));
        let scope = scope_of(None);

        // A key rewritten under the original core token: the signature covers the key segment.
        let forged_key = hex_of(
            json!({"project_id": fx.project, "scope": scope, "generation": "g1", "key": "src/f000.rs"})
                .to_string()
                .as_bytes(),
        );
        assert_eq!(
            invalid(&format!("{forged_key}.{core}")),
            Err(ApiError::InvalidArgument)
        );

        let flipped_outer = format!(
            "{}{}",
            if outer.starts_with('7') { '8' } else { '7' },
            &outer[1..]
        );
        let last = core.len() - 1;
        let flipped_core = format!(
            "{}{}",
            &core[..last],
            if core.ends_with('A') { 'B' } else { 'A' }
        );
        let cases = [
            format!("{flipped_outer}.{core}"),
            format!("{outer}.{flipped_core}"),
            outer.to_owned(),
            format!("zz.{core}"),
            format!("{outer}.{core}.{core}"),
            format!("{}.{core}", "0".repeat(MAX_OUTER_HEX + 2)),
            format!("{outer}."),
        ];
        for token in &cases {
            assert_eq!(invalid(token), Err(ApiError::InvalidArgument), "{token}");
        }

        // Signed, so the core accepts the segment; the inner shape must still refuse it.
        let signed = |raw: &str| {
            sign(
                &fx.config,
                &fx.project,
                &scope,
                "g1",
                &hex_of(raw.as_bytes()),
            )
            .unwrap()
        };
        let extra_field = json!({"project_id": fx.project, "scope": scope, "generation": "g1", "key": "src/f099.rs", "extra": 1});
        let key_not_text =
            json!({"project_id": fx.project, "scope": scope, "generation": "g1", "key": 5});
        let oversize_key = json!({"project_id": fx.project, "scope": scope, "generation": "g1", "key": "a".repeat(MAX_KEY_BYTES + 1)});
        for raw in [extra_field, key_not_text, oversize_key] {
            assert_eq!(
                invalid(&signed(&raw.to_string())),
                Err(ApiError::InvalidArgument)
            );
        }
        assert_eq!(
            mint(
                &fx.config,
                &fx.project,
                &scope,
                "g1",
                &"a".repeat(MAX_KEY_BYTES + 1)
            ),
            Err(ApiError::Internal)
        );
    }

    #[test]
    fn continuation_rejects_other_project_mode_file_and_generation() {
        let fx = Fixture::new("scope");
        let nodes: Vec<(i64, i64, Option<i64>, String)> = (1..=101)
            .map(|id| (id, 1, None, format!("n{id}")))
            .collect();
        write_graph(&fx.config, "g1", &paths(101), &nodes);
        let files_token = fx.first_token(None);
        let symbols_token = fx.first_token(Some("src/f000.rs"));

        let elsewhere = ProjectId::from_canonical_root("/elsewhere")
            .as_str()
            .to_owned();
        assert_eq!(
            page(&fx.config, &elsewhere, None, Some(&files_token)),
            Err(ApiError::StaleCursor)
        );
        assert_eq!(
            fx.page(Some("src/f000.rs"), Some(&files_token)),
            Err(ApiError::StaleCursor)
        );
        assert_eq!(
            fx.page(Some("src/f001.rs"), Some(&symbols_token)),
            Err(ApiError::StaleCursor)
        );
        assert!(fx.page(Some("src/f000.rs"), Some(&symbols_token)).is_ok());

        roll_over(&fx.config, "g2");
        assert_eq!(
            fx.page(None, Some(&files_token)),
            Err(ApiError::StaleCursor)
        );
    }
}
