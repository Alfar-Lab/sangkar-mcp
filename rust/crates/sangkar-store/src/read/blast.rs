//! The whole-graph reads the WebUI's blast-radius view needs: the calls/imports adjacency, the
//! facts of the nodes it can reach, the ranked hub list and a component's size.
//!
//! `.ppm/graph-health` already publishes the derived numbers ([`crate::read::health`],
//! [`crate::read::metrics`]); what it does not publish is a shape a client can draw from — an
//! adjacency list and the node facts beside it. Both are answered whole rather than per node: the
//! dashboard asks once and joins the two lists in memory, so a graph of sixty thousand symbols
//! costs two statements instead of sixty thousand.
//!
//! - **The caps are load-bearing.** [`MAX_BLAST_NODES`] and [`MAX_BLAST_EDGES`] bound each read, and
//!   a list that hit its cap reports `complete: false` rather than passing a silently truncated row
//!   set off as the whole graph. Each statement fetches one row past its cap, so the flag is a
//!   measurement: the client can say the blast radius it drew is incomplete.
//! - **The hub thresholds are shared, not restated.** [`HUB_MIN_FAN_IN`] and
//!   [`HUB_MAX_INSTABILITY`] are the values `.ppm/graph-health` TASK-103 uses for the `hub` flag
//!   (`sangkar-tools/src/search/handler.rs`). They are bound as parameters instead of written into
//!   the SQL text, so one number has one copy and a tuned threshold cannot leave the dashboard and
//!   `search --detail ranking` disagreeing about which symbols are hubs.
//! - **Only dependency edges.** `calls` and `imports` are the adjacency; `contains` is containment
//!   and `tested_by` is derived, so neither is a dependency a change propagates along
//!   (`migrations/raw/0004_graph_health.sql` states the same set for `ca`/`ce`).
//! - **Unmeasured stays unmeasured.** [`hub_rows`], [`hub_count`] and [`cycle_size`] read
//!   `node_metrics`, so a node the publish never measured is absent from them rather than in a zero
//!   column.
//!
//! The row structs carry no `serde` derives: this crate does not depend on `serde`, so the crate
//! that serialises a payload adds the attributes it needs for these rows.

use rusqlite::{Row, params};
use sangkar_core::errors::AppError;

use crate::db::Conn;
use crate::read::coverage::collect;
use crate::read::nodes::query_failed;

/// The most node facts one read returns: an order of magnitude above this repository's graph, and
/// still a bound. A list cut here carries `complete: false`.
pub const MAX_BLAST_NODES: usize = 60_000;

/// The most adjacency rows one read returns: `calls` plus `imports` over every node. A list cut
/// here carries `complete: false`, because an adjacency missing a row draws a blast radius that
/// stops early without saying so.
pub const MAX_BLAST_EDGES: usize = 400_000;

/// The afferent coupling a node needs before `hub` is even a question: `.ppm/graph-health`
/// TASK-103's `HUB_MIN_FAN_IN`. See [`crate::read::blast`]'s module note for why it is bound as a
/// parameter rather than written into the statement.
pub const HUB_MIN_FAN_IN: i64 = 25;

/// The instability (`ce / (ca + ce)`) a hub must not exceed: `.ppm/graph-health` TASK-103's
/// `HUB_MAX_INSTABILITY`. Above it the node calls out as much as it is called, so changing it
/// strands few dependants.
pub const HUB_MAX_INSTABILITY: f64 = 0.30;

/// One node the blast view can draw a box for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlastNodeRow {
    pub id: i64,
    pub qn: String,
    pub kind: String,
    /// `file.path` of the defining file.
    pub path: String,
    pub start_line: i64,
    pub end_line: i64,
    pub is_test: bool,
}

/// Every node the adjacency can point at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlastNodes {
    /// Ordered by node id, so two reads of one generation differ only by the rows published since.
    pub rows: Vec<BlastNodeRow>,
    /// `false` when [`MAX_BLAST_NODES`] cut the list: the rows are a prefix of the graph's nodes.
    pub complete: bool,
}

/// One dependency edge, as the node ids [`BlastNodeRow::id`] keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlastEdgeRow {
    pub src_id: i64,
    pub dst_id: i64,
    /// `calls` or `imports`; the two kinds the adjacency is over.
    pub kind: String,
}

/// The calls/imports adjacency of the whole graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlastEdges {
    /// Ordered by `src_id`, `dst_id`, `kind`, so the list is stable across reads.
    pub rows: Vec<BlastEdgeRow>,
    /// `false` when [`MAX_BLAST_EDGES`] cut the list: the rows are a prefix of the adjacency.
    pub complete: bool,
}

/// One symbol much of the graph depends on: high fan-in, low instability.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubRow {
    pub id: i64,
    pub qn: String,
    pub kind: String,
    /// `file.path` of the defining file.
    pub path: String,
    pub start_line: i64,
    pub in_degree: i64,
    pub out_degree: i64,
    pub ca: i64,
    pub ce: i64,
}

/// `ce / (ca + ce)` as SQLite computes it, in one copy because both the hub predicate and the hub
/// order read it.
///
/// The `CAST` is load-bearing: `/` between two `INTEGER` columns is integer division, which is `0`
/// for every real hub and would make the instability test admit the whole fan-in list.
macro_rules! instability_sql {
    () => {
        "CAST(m.ce AS REAL) / (m.ca + m.ce)"
    };
}

/// "This is a hub", the predicate [`hub_rows`] lists and [`hub_count`] counts, in one copy so a
/// total and the list it counts cannot answer differently.
///
/// `?1` is [`HUB_MIN_FAN_IN`] and `?2` is [`HUB_MAX_INSTABILITY`]. The fan-in bound is also what
/// makes the ratio's denominator non-zero: every row this predicate looks at has `ca >= 25`.
macro_rules! hub_where {
    () => {
        concat!("m.ca >= ?1 AND ", instability_sql!(), " <= ?2")
    };
}

const BLAST_NODES_KEY: &str = "reader.blast.nodes";
const BLAST_NODES_SQL: &str = concat!(
    "SELECT n.id AS id, n.qn AS qn, n.kind AS kind, f.path AS path,",
    " n.start_line AS start_line, n.end_line AS end_line, n.is_test AS is_test",
    " FROM node n JOIN file f ON f.id = n.file_id",
    " ORDER BY n.id LIMIT ?1"
);

const BLAST_EDGES_KEY: &str = "reader.blast.edges";
const BLAST_EDGES_SQL: &str = concat!(
    "SELECT src_id AS src_id, dst_id AS dst_id, kind AS kind FROM edge",
    " WHERE kind IN ('calls', 'imports')",
    " ORDER BY src_id, dst_id, kind LIMIT ?1"
);

const HUB_ROWS_KEY: &str = "reader.blast.hubRows";
const HUB_ROWS_SQL: &str = concat!(
    "SELECT n.id AS id, n.qn AS qn, n.kind AS kind, f.path AS path, n.start_line AS start_line,",
    " m.in_degree AS in_degree, m.out_degree AS out_degree, m.ca AS ca, m.ce AS ce",
    " FROM node_metrics m JOIN node n ON n.id = m.node_id JOIN file f ON f.id = n.file_id",
    " WHERE ",
    hub_where!(),
    " ORDER BY m.ca DESC, ",
    instability_sql!(),
    " ASC, n.id ASC LIMIT ?3"
);

/// The total the capped [`hub_rows`] list reports beside it. The three joins that statement needs
/// are 1:1 here — `node_metrics.node_id` is a primary key and `node.file_id` is `NOT NULL` with a
/// foreign key — so the count over `node_metrics` alone counts exactly the rows the list returns.
const HUB_COUNT_KEY: &str = "reader.blast.hubCount";
const HUB_COUNT_SQL: &str = concat!(
    "SELECT COUNT(*) AS total FROM node_metrics m WHERE ",
    hub_where!()
);

const CYCLE_SIZE_KEY: &str = "reader.blast.cycleSize";
const CYCLE_SIZE_SQL: &str = "SELECT COUNT(*) AS size FROM node_metrics WHERE scc_id = ?1";

/// Keeps at most `cap` rows and reports whether the `cap + 1` lookahead found one more.
fn capped<T>(mut rows: Vec<T>, cap: usize) -> (Vec<T>, bool) {
    let complete = rows.len() <= cap;
    rows.truncate(cap);
    (rows, complete)
}

fn blast_node_row(row: &Row<'_>) -> rusqlite::Result<BlastNodeRow> {
    Ok(BlastNodeRow {
        id: row.get("id")?,
        qn: row.get("qn")?,
        kind: row.get("kind")?,
        path: row.get("path")?,
        start_line: row.get("start_line")?,
        end_line: row.get("end_line")?,
        is_test: row.get::<_, i64>("is_test")? != 0,
    })
}

fn blast_edge_row(row: &Row<'_>) -> rusqlite::Result<BlastEdgeRow> {
    Ok(BlastEdgeRow {
        src_id: row.get("src_id")?,
        dst_id: row.get("dst_id")?,
        kind: row.get("kind")?,
    })
}

fn hub_row(row: &Row<'_>) -> rusqlite::Result<HubRow> {
    Ok(HubRow {
        id: row.get("id")?,
        qn: row.get("qn")?,
        kind: row.get("kind")?,
        path: row.get("path")?,
        start_line: row.get("start_line")?,
        in_degree: row.get("in_degree")?,
        out_degree: row.get("out_degree")?,
        ca: row.get("ca")?,
        ce: row.get("ce")?,
    })
}

/// The facts of every node, up to [`MAX_BLAST_NODES`] of them, ordered by node id.
///
/// No `node_metrics` join: a node the health pass never measured is still a box the adjacency can
/// point at, and only the coupling answers depend on a measurement.
pub fn blast_nodes(conn: &Conn) -> Result<BlastNodes, AppError> {
    let rows = collect(
        conn.prepared(BLAST_NODES_KEY, |connection| {
            connection.prepare_cached(BLAST_NODES_SQL)
        })?,
        params![(MAX_BLAST_NODES + 1) as i64],
        BLAST_NODES_KEY,
        blast_node_row,
    )?;
    let (rows, complete) = capped(rows, MAX_BLAST_NODES);
    Ok(BlastNodes { rows, complete })
}

/// Every `calls` and `imports` edge, up to [`MAX_BLAST_EDGES`] of them, ordered by source, target
/// and kind.
pub fn blast_edges(conn: &Conn) -> Result<BlastEdges, AppError> {
    let rows = collect(
        conn.prepared(BLAST_EDGES_KEY, |connection| {
            connection.prepare_cached(BLAST_EDGES_SQL)
        })?,
        params![(MAX_BLAST_EDGES + 1) as i64],
        BLAST_EDGES_KEY,
        blast_edge_row,
    )?;
    let (rows, complete) = capped(rows, MAX_BLAST_EDGES);
    Ok(BlastEdges { rows, complete })
}

/// The hubs, `limit` of them: fan-in descending, then instability ascending, then node id.
///
/// The order is the contract — a list read top-down is "edit these first" — and the id tie-break
/// keeps it stable for two hubs that agree on both numbers. A node with no `node_metrics` row is
/// not a hub: "not measured" is not "no fan-in".
///
/// A negative `limit` is clamped to zero rather than bound: SQLite reads `LIMIT -1` as no limit at
/// all, and no caller may turn one of these reads unbounded by accident.
pub fn hub_rows(conn: &Conn, limit: i64) -> Result<Vec<HubRow>, AppError> {
    collect(
        conn.prepared(HUB_ROWS_KEY, |connection| {
            connection.prepare_cached(HUB_ROWS_SQL)
        })?,
        params![HUB_MIN_FAN_IN, HUB_MAX_INSTABILITY, limit.max(0)],
        HUB_ROWS_KEY,
        hub_row,
    )
}

/// How many nodes [`hub_rows`] would list without a limit, so a capped list still reports the true
/// total it was drawn from.
pub fn hub_count(conn: &Conn) -> Result<i64, AppError> {
    let mut statement = conn.prepared(HUB_COUNT_KEY, |connection| {
        connection.prepare_cached(HUB_COUNT_SQL)
    })?;
    statement
        .query_row(params![HUB_MIN_FAN_IN, HUB_MAX_INSTABILITY], |row| {
            row.get("total")
        })
        .map_err(|error| query_failed(HUB_COUNT_KEY, &error))
}

/// The member count of component `scc_id`, so a cycle row can carry its size without listing it.
///
/// Zero is a real answer here — no measured node belongs to that component — and a node without a
/// `node_metrics` row belongs to none.
pub fn cycle_size(conn: &Conn, scc_id: i64) -> Result<i64, AppError> {
    let mut statement = conn.prepared(CYCLE_SIZE_KEY, |connection| {
        connection.prepare_cached(CYCLE_SIZE_SQL)
    })?;
    statement
        .query_row([scc_id], |row| row.get("size"))
        .map_err(|error| query_failed(CYCLE_SIZE_KEY, &error))
}
