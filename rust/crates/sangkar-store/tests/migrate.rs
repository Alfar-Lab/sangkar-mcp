//! The runner's contract on a real database (`TECH-SPEC.md` §5.4.4, check 2), ported from the
//! runner half of `tests/schema-parity.test.ts`.
//!
//! One empty database file is migrated by [`migrate`] and then interrogated through `rusqlite`
//! only — the `sqlite3` CLI is not a dependency of this repository. The TypeScript suite compares
//! the live schema against Drizzle's `getTableConfig()`; with no typed model on this side, the
//! equivalent check is [`sangkar_store::schema::TABLES`] against `sqlite_master`, plus the FTS5
//! object the raw stream creates.
//!
//! The suite also pins the runner's own contract: one ledger with one row per file, a no-op
//! re-run, the `schema_too_new` refusal, the nested-transaction refusal, the `rebuild_required`
//! flag, a migration that half-applied being re-runnable, and the forward move from a v4 database
//! to the v5 health columns.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::Connection;
use sangkar_core::errors::ErrorCode;
use sangkar_store::migrate::migrate;
use sangkar_store::migrations::{
    LEDGER_TABLE, META_REBUILD_REQUIRED, META_SCHEMA_VERSION, MIGRATIONS, read_rebuild_required,
    read_schema_version, schema_version,
};
use sangkar_store::schema::{NODE_FTS, NODE_FTS_STATE, TABLES};

/// A temporary directory that removes itself, so the suite leaves no database behind.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let unique = format!(
            "sangkar-store-{label}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir_all(&path).expect("create the temp directory");
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The ledger names of `MIGRATIONS`, in application order: what a fresh database must record.
fn expected_applied() -> Vec<String> {
    MIGRATIONS
        .iter()
        .map(|(name, _)| (*name).to_string())
        .collect()
}

fn query_column(conn: &Connection, sql: &str) -> Vec<String> {
    let mut statement = conn.prepare(sql).expect("prepare the query");
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))
        .expect("run the query");
    rows.map(|row| row.expect("read a row")).collect()
}

fn ledger_names(conn: &Connection) -> Vec<String> {
    query_column(
        conn,
        &format!("SELECT name FROM {LEDGER_TABLE} ORDER BY rowid"),
    )
}

fn meta_text(conn: &Connection, key: &str) -> Option<String> {
    query_column(conn, &format!("SELECT value FROM meta WHERE key = '{key}'"))
        .into_iter()
        .next()
}

fn live_tables(conn: &Connection) -> Vec<String> {
    query_column(
        conn,
        "SELECT name FROM sqlite_master WHERE type IN ('table','view') AND name NOT LIKE 'sqlite_%'",
    )
}

fn open_migrated_in_memory() -> Connection {
    let mut conn = Connection::open_in_memory().expect("open an in-memory database");
    migrate(&mut conn).expect("migrate an empty database");
    conn
}

/// The version `raw/0004_graph_health` moves a database off, and the pin a build that predates it
/// compiles. Named rather than derived from `MIGRATIONS.len()`: both tests below have to state the
/// pair they are about.
const V4_VERSION: i64 = 4;

/// A database exactly as an older build left it: its files applied, each recorded in the ledger,
/// and `meta.schema_version` written — the state a forward migration has to move.
fn open_at_version(version: i64) -> Connection {
    let conn = Connection::open_in_memory().expect("open an in-memory database");
    conn.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS {LEDGER_TABLE} (name TEXT PRIMARY KEY NOT NULL, applied_at TEXT NOT NULL)"
    ))
    .expect("create the ledger");
    for (name, sql) in MIGRATIONS.iter().take(version as usize) {
        conn.execute_batch(sql).expect("apply the older stream");
        conn.execute(
            &format!("INSERT INTO {LEDGER_TABLE} (name, applied_at) VALUES (?1, '2026-01-01T00:00:00.000Z')"),
            [*name],
        )
        .expect("record the older file");
    }
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)\n     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        rusqlite::params![META_SCHEMA_VERSION, version.to_string()],
    )
    .expect("record the older schema version");
    conn
}

/// `node_metrics`' live columns, in declaration order, as `pragma_table_info` reports them:
/// `(name, type, NOT NULL, default)`.
fn metric_columns(conn: &Connection) -> Vec<(String, String, bool, Option<String>)> {
    let mut statement = conn
        .prepare(
            "SELECT name, type, \"notnull\", dflt_value FROM pragma_table_info('node_metrics')",
        )
        .expect("prepare the pragma");
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)? == 1,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .expect("read the columns");
    rows.map(|row| row.expect("read a row")).collect()
}

fn metric_column<'a>(
    columns: &'a [(String, String, bool, Option<String>)],
    name: &str,
) -> &'a (String, String, bool, Option<String>) {
    columns
        .iter()
        .find(|(column, ..)| column == name)
        .unwrap_or_else(|| panic!("{name} is missing from node_metrics; live: {columns:?}"))
}

#[test]
fn migrates_an_empty_database_file() {
    let dir = TempDir::new("empty");
    let path = dir.join("graph.db");
    assert!(!path.exists(), "the file starts out absent, not empty");

    let mut conn = Connection::open(&path).expect("open the new database file");

    // A database that has never been migrated: no `meta` table, so both keys read as unset.
    assert_eq!(read_schema_version(&conn), 0);
    assert!(!read_rebuild_required(&conn));

    let result = migrate(&mut conn).expect("migrate the empty file");

    assert_eq!(result.from_version, 0);
    assert_eq!(result.applied, expected_applied());
    assert_eq!(result.schema_version, schema_version());
    assert_eq!(
        result.schema_version, 5,
        "one version per embedded migration"
    );
    assert!(!result.rebuild_required);
    assert_eq!(read_schema_version(&conn), 5);
    assert_eq!(meta_text(&conn, META_SCHEMA_VERSION).as_deref(), Some("5"));
    assert!(path.exists(), "the migration ran against a real file");
}

#[test]
fn records_one_ledger_row_per_file_with_an_iso_timestamp() {
    let mut conn = Connection::open_in_memory().expect("open an in-memory database");
    migrate(&mut conn).expect("migrate");

    assert_eq!(ledger_names(&conn), expected_applied());

    let applied_at = query_column(
        &conn,
        &format!("SELECT applied_at FROM {LEDGER_TABLE} ORDER BY rowid"),
    );
    assert_eq!(applied_at.len(), MIGRATIONS.len());
    for stamp in &applied_at {
        // `new Date().toISOString()`: 2026-11-24T10:37:00.123Z.
        assert_eq!(stamp.len(), 24, "not an ISO-8601 instant: {stamp}");
        assert_eq!(&stamp[4..5], "-", "not an ISO-8601 date: {stamp}");
        assert_eq!(&stamp[10..11], "T", "not an ISO-8601 instant: {stamp}");
        assert_eq!(&stamp[19..20], ".", "missing milliseconds: {stamp}");
        assert!(stamp.ends_with('Z'), "not UTC: {stamp}");
    }
}

#[test]
fn a_second_migrate_is_a_no_op() {
    let mut conn = open_migrated_in_memory();
    let version_before = meta_text(&conn, META_SCHEMA_VERSION);
    let ledger_before = ledger_names(&conn);

    let second = migrate(&mut conn).expect("a second migrate succeeds");

    assert!(second.applied.is_empty(), "applied: {:?}", second.applied);
    assert_eq!(second.from_version, second.schema_version);
    assert_eq!(second.from_version, 5);
    assert_eq!(ledger_names(&conn), ledger_before);
    assert_eq!(
        meta_text(&conn, META_SCHEMA_VERSION),
        version_before,
        "a re-run on a current database must not touch meta"
    );
}

#[test]
fn the_modeled_tables_and_virtual_indexes_exist() {
    let conn = open_migrated_in_memory();
    let tables = live_tables(&conn);

    for table in TABLES {
        assert!(
            tables.iter().any(|live| live == table),
            "{table} is missing; live: {tables:?}"
        );
    }
    assert_eq!(TABLES.len(), 11);
    assert!(
        tables.iter().any(|live| live == NODE_FTS),
        "node_fts is missing"
    );
    assert!(
        tables.iter().any(|live| live == NODE_FTS_STATE),
        "node_fts_state is missing"
    );

    // `node_fts` is FTS5 external content over the mirror, not a second copy of the corpus: an
    // external-content table has no `node_fts_content` shadow table.
    let ddl = query_column(
        &conn,
        "SELECT sql FROM sqlite_master WHERE name = 'node_fts'",
    );
    let ddl = ddl.first().expect("node_fts has DDL in sqlite_master");
    assert!(ddl.contains("USING fts5("), "{ddl}");
    assert!(ddl.contains("content = 'node_fts_state'"), "{ddl}");
    assert!(ddl.contains("remove_diacritics 2"), "{ddl}");
    assert!(
        !tables.iter().any(|live| live == "node_fts_content"),
        "node_fts stopped being external content"
    );

    let graph_tables = [
        "node_layouts",
        "graph_edges",
        "node_spatial_idx",
        "node_spatial_idx_rowid",
        "node_spatial_idx_node",
        "node_spatial_idx_parent",
    ];
    for table in graph_tables {
        assert!(tables.iter().any(|live| live == table), "missing {table}");
    }

    // A stray table would mean the embedded SQL and this list disagree.
    let unexpected: Vec<&String> = tables
        .iter()
        .filter(|live| {
            !TABLES.contains(&live.as_str())
                && !graph_tables.contains(&live.as_str())
                && live.as_str() != LEDGER_TABLE
                && !live.starts_with("node_fts")
        })
        .collect();
    assert!(unexpected.is_empty(), "unexpected tables: {unexpected:?}");
}

#[test]
fn a_partially_applied_migration_is_re_runnable() {
    let mut conn = Connection::open_in_memory().expect("open an in-memory database");
    // The modeled SQL landed without a ledger row: a hand-applied file, an older tool, or a
    // restored backup. `migrate` must skip the statements that already exist, not fail on them.
    conn.execute_batch(sangkar_store::migrations::INIT_SQL)
        .expect("pre-apply the modeled stream without recording it");
    assert_eq!(read_schema_version(&conn), 0);

    let result = migrate(&mut conn).expect("a half-applied stream is re-runnable");

    assert_eq!(result.applied, expected_applied());
    assert_eq!(read_schema_version(&conn), 5);
    assert!(
        live_tables(&conn).iter().any(|live| live == NODE_FTS),
        "the raw stream still ran after every modeled statement was skipped"
    );
}

#[test]
fn a_v4_database_migrates_forward_to_v5_with_the_health_columns() {
    let mut conn = open_at_version(V4_VERSION);

    // The older build's stream stops before the health migration. Without this the forward step
    // would prove nothing: a database that already has the columns migrates trivially.
    assert!(
        !metric_columns(&conn).iter().any(|(name, ..)| name == "ca"),
        "the v4 stream must not carry the health columns"
    );
    assert_eq!(read_schema_version(&conn), V4_VERSION);

    let result = migrate(&mut conn).expect("a v4 database migrates forward");

    assert_eq!(result.from_version, V4_VERSION);
    assert_eq!(
        result.applied,
        vec!["raw/0004_graph_health".to_string()],
        "exactly the one new file"
    );
    assert_eq!(result.schema_version, 5);
    assert_eq!(read_schema_version(&conn), 5);
    assert_eq!(meta_text(&conn, META_SCHEMA_VERSION).as_deref(), Some("5"));

    // The four columns, read from the pragma the task's "done when" names rather than from the SQL.
    let columns = metric_columns(&conn);
    for name in ["ca", "ce", "in_cycle"] {
        let column = metric_column(&columns, name);
        assert_eq!(column.1, "INTEGER", "{name} is not an INTEGER");
        assert!(column.2, "{name} must be NOT NULL");
        assert_eq!(column.3.as_deref(), Some("0"), "{name} lost its default");
    }
    let scc_id = metric_column(&columns, "scc_id");
    assert_eq!(scc_id.1, "INTEGER");
    assert!(
        !scc_id.2,
        "scc_id stays nullable: a node outside the coupling subgraph has no component"
    );
    assert_eq!(scc_id.3, None, "scc_id has no default to invent one");

    // Both indexes, beside the two the modeled stream created.
    let indexes = query_column(
        &conn,
        "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'node_metrics' ORDER BY name",
    );
    for index in [
        "idx_metrics_ca",
        "idx_metrics_cycle",
        "idx_metrics_entry",
        "idx_metrics_tested",
    ] {
        assert!(
            indexes.iter().any(|live| live == index),
            "{index} is missing; live: {indexes:?}"
        );
    }

    // A row that existed before the migration reads the defaults, never NULL: 0 is "not measured
    // yet" for the degrees and a real 0 for `in_cycle`, and the next publish recomputes both.
    conn.execute_batch(
        "INSERT INTO file (id, path, language, sha256, size, line_count, parse_status, indexed_generation)
         VALUES (1, 'src/lib.rs', 'rust', 'sha-1', 10, 2, 'ok', 'gen-1');
         INSERT INTO node (id, file_id, kind, name, qn, start_line, end_line)
         VALUES (1, 1, 'function', 'alpha', 'src/lib.rs::alpha', 1, 2);",
    )
    .expect("insert a node for the metrics row");
    conn.execute("INSERT INTO node_metrics (node_id) VALUES (1)", [])
        .expect("insert a metrics row");
    let measured: (i64, i64, Option<i64>, i64) = conn
        .query_row(
            "SELECT ca, ce, scc_id, in_cycle FROM node_metrics WHERE node_id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .expect("read the migrated row");
    assert_eq!(
        measured,
        (0, 0, None, 0),
        "a pre-migration row reads the defaults"
    );
}

#[test]
fn a_v5_database_is_refused_by_a_build_pinned_at_v4() {
    // A build that predates `raw/0004_graph_health` compiles `schema_version() == V4_VERSION`. A
    // test cannot lower a compiled constant, so the pair is pinned as data here and the refusal is
    // exercised on the one branch that reads both numbers at runtime: what a v4 build does to a v5
    // database is what this build does to a database one version above its own. The message and
    // hint belong to `refuses_a_newer_database_with_schema_too_new`; this test owns the v4/v5 pair.
    let mut conn = open_migrated_in_memory();
    let recorded = read_schema_version(&conn);
    assert_eq!(recorded, 5, "this build writes schema_version 5");
    assert!(
        recorded > V4_VERSION,
        "a v4 build must see a database newer than itself"
    );
    assert!(
        ledger_names(&conn)
            .iter()
            .any(|name| name == "raw/0004_graph_health"),
        "the ledger row a v4 build has no file for"
    );

    let newer = schema_version() + 1;
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key = ?2",
        [newer.to_string(), META_SCHEMA_VERSION.to_string()],
    )
    .expect("record a version above this build");

    let error = migrate(&mut conn).expect_err("a newer database is refused");

    assert_eq!(error.code, ErrorCode::SCHEMA_TOO_NEW);
    assert_eq!(error.code, "schema_too_new");
    assert_eq!(
        read_schema_version(&conn),
        newer,
        "the refusal must not downgrade the database"
    );
}

#[test]
fn refuses_a_newer_database_with_schema_too_new() {
    let mut conn = open_migrated_in_memory();
    let newer = schema_version() + 1;
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key = ?2",
        [newer.to_string(), META_SCHEMA_VERSION.to_string()],
    )
    .expect("bump the recorded version");

    let error = migrate(&mut conn).expect_err("a newer database is refused");

    assert_eq!(error.code, ErrorCode::SCHEMA_TOO_NEW);
    assert_eq!(error.code, "schema_too_new");
    assert_eq!(
        error.message,
        format!(
            "database schema_version {newer} is newer than this build ({})",
            schema_version()
        )
    );
    // The hint is the TypeScript one, verbatim: the caller must be told to upgrade, not to delete.
    assert_eq!(
        error.hint.as_deref(),
        Some(concat!(
            "upgrade sangkar, or point --data-dir at a fresh directory; ",
            "this build will not downgrade the graph"
        ))
    );
    // Nothing ran: the refusal happens before the first file.
    assert_eq!(read_schema_version(&conn), newer);
    assert_eq!(ledger_names(&conn), expected_applied());
}

#[test]
fn reports_meta_rebuild_required() {
    let mut conn = open_migrated_in_memory();
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, '1')\n     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        [META_REBUILD_REQUIRED],
    )
    .expect("raise the flag");

    let flagged = migrate(&mut conn).expect("migrate with the flag raised");
    assert!(flagged.rebuild_required);
    assert!(flagged.applied.is_empty());

    conn.execute(
        "UPDATE meta SET value = '0' WHERE key = ?1",
        [META_REBUILD_REQUIRED],
    )
    .expect("clear the flag");
    assert!(
        !migrate(&mut conn)
            .expect("migrate with the flag cleared")
            .rebuild_required
    );
}

#[test]
fn refuses_to_run_inside_a_transaction() {
    let mut conn = open_migrated_in_memory();
    conn.execute_batch("BEGIN IMMEDIATE")
        .expect("open a transaction");

    let error = migrate(&mut conn).expect_err("a nested transaction is refused");

    assert_eq!(error.code, ErrorCode::INTERNAL);
    assert_eq!(
        error.message,
        "migrate() must be called outside a transaction"
    );
    assert_eq!(
        error.hint.as_deref(),
        Some("the runner opens one transaction per migration file")
    );
    conn.execute_batch("ROLLBACK")
        .expect("close the transaction");
}

/// The root of this repository, four levels above the crate's manifest.
fn repo_root() -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("the repository root above rust/crates/sangkar-store")
        .to_path_buf();
    assert!(
        root.join("AGENTS.md").is_file(),
        "expected the repository root, got {}",
        root.display()
    );
    root
}

fn with_sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// One explicit notice for a case this machine cannot test, printed rather than swallowed: a
/// silently passing test would claim parity it never checked.
fn skip(reason: &str) {
    println!("SKIP migrates_a_copy_of_a_typescript_built_database: {reason}");
}

#[test]
fn migrates_a_copy_of_a_typescript_built_database() {
    let live = repo_root().join(".sangkar").join("graph.db");
    if !live.is_file() {
        skip(&format!(
            "{} does not exist; no TypeScript index was built on this machine, so \
             cross-implementation compatibility is unverified here",
            live.display()
        ));
        return;
    }

    // The live database is never opened or written: the runner gets a copy, sidecars included.
    let dir = TempDir::new("typescript-graph");
    let copy = dir.join("graph.db");
    fs::copy(&live, &copy).expect("copy the TypeScript-built graph.db");
    for sidecar in ["-wal", "-shm"] {
        let from = with_sidecar(&live, sidecar);
        if from.is_file() {
            fs::copy(&from, with_sidecar(&copy, sidecar)).expect("copy a journal sidecar");
        }
    }

    // The live file is shared with whoever is indexing this repository, so a copy can be torn
    // mid-write. That is a snapshot problem, not a runner defect, and it is reported as such.
    let conn = match Connection::open(&copy) {
        Ok(conn) => conn,
        Err(error) => {
            skip(&format!("the copied database would not open ({error})"));
            return;
        }
    };
    let integrity: String = match conn.query_row("PRAGMA quick_check(1)", [], |row| row.get(0)) {
        Ok(check) => check,
        Err(error) => {
            skip(&format!("the copied database failed quick_check ({error})"));
            return;
        }
    };
    if integrity != "ok" {
        skip(&format!(
            "the copy is a torn snapshot ({integrity}); the live graph.db was being written while \
             it was copied"
        ));
        return;
    }
    let mut conn = conn;
    let from_version = read_schema_version(&conn);
    let result = migrate(&mut conn).expect("migrate the copied database");
    assert_eq!(result.applied, expected_applied()[from_version as usize..]);
    assert_eq!(result.from_version, from_version);
    assert_eq!(result.schema_version, 5);
    assert_eq!(read_schema_version(&conn), 5);

    // The graph itself is untouched by the runner, and the FTS table it will query is there.
    let nodes: i64 = conn
        .query_row("SELECT count(*) FROM node", [], |row| row.get(0))
        .expect("count the nodes");
    assert!(nodes > 0, "the copied graph should hold nodes");
    let tables = live_tables(&conn);
    assert!(
        tables.iter().any(|live| live == NODE_FTS),
        "node_fts is missing"
    );
    for table in TABLES {
        assert!(
            tables.iter().any(|live| live == table),
            "{table} is missing"
        );
    }
}
