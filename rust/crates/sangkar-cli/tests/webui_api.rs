//! The WebUI API end to end without a listener: two registered Git repositories that share a
//! basename, their own `.sangkar` storage, a synthetic home and registry, and telemetry off.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use sangkar_cli::webui::WebUiApi;
use sangkar_cli::webui::api::ProjectId;
use sangkar_core::config::{AppConfig, load_config};
use sangkar_core::registry::{REGISTRY_VERSION, Registry, write_registry};
use sangkar_store::db::open_writer;
use sangkar_store::migrate::migrate;
use sangkar_store::migrations::schema_version;
use sangkar_store::pool::DATABASE_FILE;
use serde_json::{Value, json};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = std::env::temp_dir().join(format!(
            "sangkar-webui-api-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }

    fn repo(&self, parent: &str) -> PathBuf {
        let root = self.0.join(parent).join("repo");
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        root
    }

    fn startup(&self, registered: &[&Path]) -> AppConfig {
        let home = self.0.join("home");
        fs::create_dir_all(&home).unwrap();
        let launch = self.0.join("launch");
        let mut config = load_config(
            &[
                format!("--repo-root={}", launch.display()),
                format!("--data-dir={}", self.0.join("launch-data").display()),
            ],
            &|name| match name {
                "HOME" | "SANGKAR_HOME" => Some(home.display().to_string()),
                "SANGKAR_TELEMETRY" => Some("off".to_owned()),
                _ => None,
            },
            &self.0,
        )
        .unwrap();
        config.registry_path = home.join("sangkar.json");
        write_registry(
            &config.registry_path,
            &Registry {
                version: REGISTRY_VERSION,
                repos: registered.iter().map(|root| root.to_path_buf()).collect(),
            },
        )
        .unwrap();
        config
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed in {}", dir.display());
}

fn id_of(root: &Path) -> String {
    ProjectId::from_canonical_root(root.to_str().unwrap())
        .as_str()
        .to_owned()
}

/// Publishes one generation into `root/.sangkar/graph.db`, with one file and one symbol.
fn publish(root: &Path, generation: &str, file: &str) {
    let data = root.join(".sangkar");
    fs::create_dir_all(&data).unwrap();
    let mut conn = open_writer(data.join(DATABASE_FILE)).unwrap();
    migrate(conn.connection_mut()).unwrap();
    let sql = format!(
        "INSERT INTO generation (id, seq, published_at, base_commit, worktree_dirty, files_indexed, \
           nodes, edges, duration_ms, mode, status) \
         VALUES ('{generation}', 1, '2026-11-19T09:00:00.000Z', NULL, 0, 1, 1, 0, 12, 'full', 'ok');\n\
         INSERT OR REPLACE INTO meta (key, value) VALUES ('generation', '{generation}'), \
           ('project_name', 'repo'), ('project_root', '{root}'), ('schema_version', '{version}');\n\
         INSERT INTO file (id, path, language, sha256, size, line_count, parse_status, \
           parse_error_ranges, indexed_generation) \
         VALUES (1, '{file}', 'rust', '{digest}', 1, 1, 'ok', NULL, '{generation}');\n\
         INSERT INTO node (id, file_id, parent_id, kind, subkind, name, qn, start_line, end_line, \
           signature, docstring, is_test, props) \
         VALUES (1, 1, NULL, 'function', NULL, 'main', '{file}::main', 1, 1, NULL, NULL, 0, '{{}}');\n",
        root = root.display(),
        version = schema_version(),
        digest = "0".repeat(64),
    );
    conn.connection().execute_batch(&sql).unwrap();
    conn.close().unwrap();
}

fn execution_record(root: &Path) {
    let dir = root.join(".sangkar/telemetry");
    fs::create_dir_all(&dir).unwrap();
    let record = json!({
        "timestamp": "2026-11-15T08:00:00.000Z", "function": "mcp.search", "args": ["query"],
        "status": "ok", "exit_code": 0, "duration_ms": 2
    });
    fs::write(dir.join("2026-11-15.jsonl"), format!("{record}\n")).unwrap();
}

fn get(api: &WebUiApi, target: &str) -> (u16, Value) {
    let response = api.handle("GET", target, b"");
    (response.status, response.body)
}

fn project_not_found() -> Value {
    json!({"error": {"code": "project_not_found", "message": "WebUI project not found."}})
}

#[test]
fn same_basename_projects_have_distinct_identities_and_storage() {
    let fx = Fixture::new();
    let a = fx.repo("a");
    let b = fx.repo("b");
    publish(&a, "gen-a", "src/a.rs");
    publish(&b, "gen-b", "src/b.rs");
    execution_record(&a);
    let api = WebUiApi::new(fx.startup(&[&a, &b]));

    let (status, listed) = get(&api, "/webui/api/projects");
    assert_eq!(status, 200);
    let mut expected = [&a, &b]
        .map(|root| json!({"id": id_of(root), "name": "repo", "root": root.to_str().unwrap()}));
    expected.sort_by_key(|entry| entry["root"].as_str().unwrap().to_owned());
    assert_eq!(listed, json!({"projects": expected}));

    let (id_a, id_b) = (id_of(&a), id_of(&b));
    assert_ne!(id_a, id_b);

    let (status, tree_a) = get(&api, &format!("/webui/api/projects/{id_a}/tree"));
    assert_eq!(status, 200);
    assert_eq!(tree_a["project_id"], id_a.as_str());
    assert_eq!(tree_a["generation"], "gen-a");
    assert_eq!(
        tree_a["entries"],
        json!([{"path": "src/a.rs", "language": "rust"}])
    );
    assert!(tree_a["next"].is_null());

    let (_, symbols_b) = get(
        &api,
        &format!("/webui/api/projects/{id_b}/tree?file=src%2Fb.rs"),
    );
    assert_eq!(symbols_b["generation"], "gen-b");
    assert_eq!(symbols_b["entries"][0]["qn"], "src/b.rs::main");

    let (status, missing) = get(
        &api,
        &format!("/webui/api/projects/{id_b}/tree?file=src%2Fa.rs"),
    );
    assert_eq!(status, 404);
    assert_eq!(missing["error"]["code"], "not_found");

    let (status, telemetry_a) = get(
        &api,
        &format!("/webui/api/projects/{id_a}/telemetry?since=2026-11-01"),
    );
    assert_eq!(status, 200);
    assert_eq!(telemetry_a["project_id"], id_a.as_str());
    assert_eq!(telemetry_a["recording_enabled"], false);
    assert_eq!(telemetry_a["report"]["totals"]["records"], 1);

    let (status, telemetry_b) = get(
        &api,
        &format!("/webui/api/projects/{id_b}/telemetry?since=2026-11-01"),
    );
    assert_eq!(status, 200);
    assert_eq!(telemetry_b["report"]["totals"]["records"], 0);
}

#[test]
fn unknown_and_removed_project_ids_are_project_not_found() {
    let fx = Fixture::new();
    let a = fx.repo("a");
    let b = fx.repo("b");
    publish(&a, "gen-a", "src/a.rs");
    let id_a = id_of(&a);
    let api = WebUiApi::new(fx.startup(&[&a, &b]));
    let unknown = "f".repeat(64);

    for suffix in ["tree", "telemetry", "tools/status"] {
        let method = if suffix.starts_with("tools/") {
            "POST"
        } else {
            "GET"
        };
        let response = api.handle(
            method,
            &format!("/webui/api/projects/{unknown}/{suffix}"),
            b"{}",
        );
        assert_eq!(response.status, 404, "{suffix}");
        assert_eq!(response.body, project_not_found(), "{suffix}");
    }

    // Removing `a` from the registry, with no restart, makes its ID unknown on the next call.
    let _ = fx.startup(&[&b]);
    let (status, body) = get(&api, &format!("/webui/api/projects/{id_a}/tree"));
    assert_eq!(status, 404);
    assert_eq!(body, project_not_found());
    let (status, body) = get(&api, &format!("/webui/api/projects/{id_a}/telemetry"));
    assert_eq!(status, 404);
    assert_eq!(body, project_not_found());
    let response = api.handle(
        "POST",
        &format!("/webui/api/projects/{id_a}/tools/status"),
        b"{}",
    );
    assert_eq!(response.status, 404);
    assert_eq!(response.body, project_not_found());
    let (_, listed) = get(&api, "/webui/api/projects");
    assert_eq!(listed["projects"].as_array().unwrap().len(), 1);
    assert_eq!(listed["projects"][0]["id"], id_of(&b).as_str());
}

#[test]
fn route_validation_runs_before_project_resolution() {
    let fx = Fixture::new();
    let a = fx.repo("a");
    let api = WebUiApi::new(fx.startup(&[&a]));
    let unknown = "f".repeat(64);

    let response = api.handle("POST", &format!("/webui/api/projects/{unknown}/tree"), b"");
    assert_eq!(response.status, 405);
    assert_eq!(response.body["error"]["code"], "method_not_allowed");

    let response = api.handle(
        "GET",
        &format!("/webui/api/projects/{unknown}/telemetry?since=0d"),
        b"",
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.body["error"]["code"], "invalid_argument");

    let response = api.handle(
        "POST",
        &format!("/webui/api/projects/{}/tools/status", id_of(&a)),
        br#"{"repo":"/elsewhere"}"#,
    );
    assert_eq!(response.status, 400);
    assert_eq!(response.body["error"]["code"], "invalid_argument");
}

#[test]
fn tools_list_and_run_for_the_selected_project_only() {
    let fx = Fixture::new();
    let a = fx.repo("a");
    let b = fx.repo("b");
    publish(&a, "gen-a", "src/a.rs");
    let api = WebUiApi::new(fx.startup(&[&a, &b]));

    let (status, tools) = get(&api, "/webui/api/tools");
    assert_eq!(status, 200);
    let names: Vec<_> = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names.len(), 7);
    for tool in tools["tools"].as_array().unwrap() {
        assert!(tool["inputSchema"]["properties"].get("repo").is_none());
    }

    let (id_a, id_b) = (id_of(&a), id_of(&b));
    let run = api.handle(
        "POST",
        &format!("/webui/api/projects/{id_a}/tools/status"),
        b"{}",
    );
    assert_eq!(run.status, 200);
    let envelope = &run.body["envelope"];
    assert_eq!(envelope["read_status"]["generation"], "gen-a");
    assert_eq!(envelope["status"], "ok");
    let toon = run.body["toon"].as_str().expect("TOON payload");
    assert_eq!(
        serde_toon::from_str::<Value>(toon).expect("TOON decodes"),
        envelope["payload"]
    );

    let other = api.handle(
        "POST",
        &format!("/webui/api/projects/{id_b}/tools/status"),
        b"{}",
    );
    assert_eq!(other.status, 200);
    assert_ne!(other.body["envelope"]["read_status"]["generation"], "gen-a");

    let unknown = api.handle(
        "POST",
        &format!("/webui/api/projects/{id_a}/tools/nope"),
        b"{}",
    );
    assert_eq!(unknown.status, 404);
    assert_eq!(unknown.body["error"]["code"], "not_found");
}

/// Adds the drawn graph to a published generation: two laid-out symbols and two relations of
/// different kinds, so the projection route reads through the same store the canvas does.
fn publish_graph(root: &Path, generation: &str) {
    let data = root.join(".sangkar");
    let conn = open_writer(data.join(DATABASE_FILE)).unwrap();
    let sql = format!(
        "INSERT INTO meta (key, value) VALUES ('graph_layout_generation', '{generation}');\n\
         INSERT INTO node (id, file_id, parent_id, kind, subkind, name, qn, start_line, end_line, \
           signature, docstring, is_test, props) \
         VALUES (2, 1, NULL, 'function', NULL, 'helper', 'src/a.rs::helper', 3, 4, NULL, NULL, 0, '{{}}');\n\
         INSERT INTO node_layouts (id, x, y, degree) VALUES (2, 4.5, -1.0, 1), (1, -2.0, 3.25, 1);\n\
         INSERT INTO graph_edges (source, target, kind, weight) VALUES \
           (2, 1, 'calls', 1), (1, 2, 'imports', 4);"
    );
    conn.connection().execute_batch(&sql).unwrap();
    conn.close().unwrap();
}

#[test]
fn projection_route_returns_every_drawn_node_and_edge() {
    let fx = Fixture::new();
    let a = fx.repo("a");
    let b = fx.repo("b");
    let c = fx.repo("c");
    publish(&a, "gen-a", "src/a.rs");
    publish_graph(&a, "gen-a");
    publish(&c, "gen-c", "src/c.rs");
    let api = WebUiApi::new(fx.startup(&[&a, &b, &c]));
    let id_a = id_of(&a);

    let (status, body) = get(
        &api,
        &format!("/webui/api/projects/{id_a}/graph/projection"),
    );
    assert_eq!(status, 200);
    assert_eq!(body["generation"], "gen-a");
    assert_eq!(body["nodes_truncated"], false);
    assert_eq!(body["edges_truncated"], false);
    let nodes = body["nodes"].as_array().unwrap();
    assert_eq!(
        nodes
            .iter()
            .map(|node| node["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        ["1", "2"],
        "nodes come back in node_layouts.id order"
    );
    assert_eq!(
        nodes[0],
        json!({"id": "1", "kind": "function", "name": "main", "qn": "src/a.rs::main",
            "path": "src/a.rs", "start_line": 1, "end_line": 1, "x": -2.0, "y": 3.25, "degree": 1})
    );
    assert_eq!(nodes[1]["qn"], "src/a.rs::helper");
    assert_eq!(
        body["edges"],
        json!([{"source": "1", "target": "2", "kind": "imports", "weight": 4},
            {"source": "2", "target": "1", "kind": "calls", "weight": 1}])
    );

    let (status, aliased) = get(&api, &format!("/api/graph/projection?project_id={id_a}"));
    assert_eq!(status, 200);
    assert_eq!(aliased, body);

    // A registered repository with no published store answers 409, not an empty graph...
    let (status, unindexed) = get(
        &api,
        &format!("/webui/api/projects/{}/graph/projection", id_of(&b)),
    );
    assert_eq!(status, 409);
    assert_eq!(unindexed["error"]["code"], "not_indexed");

    // ...and so does a published store whose graph layout was never written.
    let (status, unlaid) = get(
        &api,
        &format!("/webui/api/projects/{}/graph/projection", id_of(&c)),
    );
    assert_eq!(status, 409);
    assert_eq!(unlaid["error"]["code"], "not_indexed");
}
