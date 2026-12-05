//! The blast-radius reads of `read/blast.rs`, on a hand-built database.
//!
//! The fixture is raw `INSERT`s, not an indexer run, because the numbers these reads answer from
//! are written by the writer's health pass: seeding them directly is what lets one fixture hold
//! every shape the reads have to tell apart — the two dependency kinds and the four they must
//! ignore, two hubs that agree on fan-in and ratio (so the id tie-break is visible), a hub on each
//! side of both thresholds, a hub exactly *at* the instability threshold, a hub exactly at the
//! fan-in floor, a node with no `node_metrics` row at all, and two components of different size.
//!
//! The caps get their own stores rather than more rows here: the only way to observe `complete:
//! false` is to seed one row past the real cap, so those two tests build their rows with a
//! recursive CTE and keep the hand-built fixture readable.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sangkar_store::db::{Conn, open_reader, open_writer};
use sangkar_store::migrate::migrate;
use sangkar_store::read::blast::{
    MAX_BLAST_EDGES, MAX_BLAST_NODES, blast_edges, blast_nodes, cycle_size, hub_count, hub_rows,
};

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
            "sangkar-read-blast-{label}-{}-{nanos}-{}",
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

/// Two files, fourteen nodes, nine edges and thirteen metrics rows.
///
/// Node 14 (`unmeasured`) is in `node` and absent from `node_metrics`: the blast node list must
/// still carry it, and none of the coupling answers may.
const FIXTURE_SQL: &str = r"
INSERT INTO file
  (id, path, language, sha256, size, line_count, parse_status, parse_error_ranges, indexed_generation)
VALUES
  (1, 'src/a.ts', 'typescript', printf('%064d', 1), 400, 60, 'ok', NULL, 'g1'),
  (2, 'src/b.ts', 'typescript', printf('%064d', 2), 300, 48, 'ok', NULL, 'g1');

INSERT INTO node
  (id, file_id, parent_id, kind, subkind, name, qn, start_line, end_line, signature, docstring,
   is_test, props)
VALUES
  (1, 1, NULL, 'function', NULL, 'alpha', 'src/a.ts::alpha', 3, 5, 'alpha(): void', NULL, 0, '{}'),
  (2, 1, NULL, 'function', NULL, 'beta', 'src/a.ts::beta', 7, 9, 'beta(): void', NULL, 0, '{}'),
  (3, 2, NULL, 'function', NULL, 'gamma', 'src/b.ts::gamma', 1, 3, 'gamma(): void', NULL, 0, '{}'),
  (4, 1, NULL, 'class', NULL, 'Holder', 'src/a.ts::Holder', 11, 20, 'class Holder', NULL, 0, '{}'),
  (5, 1, 4, 'method', NULL, 'measure', 'src/a.ts::Holder.measure', 13, 15, 'measure(): void',
   NULL, 0, '{}'),
  (6, 2, NULL, 'function', NULL, 'spec_piece', 'src/b.ts::spec_piece', 5, 7, 'spec_piece(): void',
   NULL, 1, '{}'),
  (7, 1, NULL, 'function', NULL, 'hub_big', 'src/a.ts::hub_big', 22, 24, 'hub_big(): void', NULL,
   0, '{}'),
  (8, 1, NULL, 'function', NULL, 'hub_tie', 'src/a.ts::hub_tie', 26, 28, 'hub_tie(): void', NULL,
   0, '{}'),
  (9, 2, NULL, 'function', NULL, 'hub_ratio', 'src/b.ts::hub_ratio', 9, 11, 'hub_ratio(): void',
   NULL, 0, '{}'),
  (10, 2, NULL, 'function', NULL, 'hub_edge', 'src/b.ts::hub_edge', 13, 15, 'hub_edge(): void',
   NULL, 0, '{}'),
  (11, 2, NULL, 'function', NULL, 'hub_low_fan', 'src/b.ts::hub_low_fan', 17, 19,
   'hub_low_fan(): void', NULL, 0, '{}'),
  (12, 2, NULL, 'function', NULL, 'hub_hot', 'src/b.ts::hub_hot', 21, 23, 'hub_hot(): void', NULL,
   0, '{}'),
  (13, 2, NULL, 'function', NULL, 'hub_floor', 'src/b.ts::hub_floor', 25, 27, 'hub_floor(): void',
   NULL, 0, '{}'),
  (14, 2, NULL, 'function', NULL, 'unmeasured', 'src/b.ts::unmeasured', 29, 31,
   'unmeasured(): void', NULL, 0, '{}');

-- (node, in_degree, out_degree, is_entry, tested_depth, reachable_count, ca, ce, scc_id, in_cycle).
-- The hub rows are chosen so the predicate and its order are both pinned by the fixture:
--   * 7 and 8 both carry ca = 40, ce = 10, so only the `n.id` tie-break separates them;
--   * 9 carries ca = 40, ce = 17 -> 17 / 57 = 0.2982, admitted and sorted after 7 and 8;
--   * 10 carries ca = 35, ce = 15 -> exactly 0.30, the inclusive end of the instability bound;
--   * 11 carries ca = 24, one below the floor, so its zero instability does not admit it;
--   * 12 carries ca = 30, ce = 20 -> 0.40, a coordinator, not a hub;
--   * 13 carries ca = 25, ce = 10 -> 10 / 35 = 0.2857, the inclusive floor of the fan-in bound;
--   * 14 has no row, so neither the hub list nor a component count can reach it.
INSERT INTO node_metrics
  (node_id, in_degree, out_degree, is_entry, tested_depth, reachable_count, ca, ce, scc_id, in_cycle)
VALUES
  (1, 1, 1, 0, 0, NULL, 1, 1, 1, 1),
  (2, 1, 1, 0, NULL, NULL, 1, 1, 1, 1),
  (3, 1, 0, 0, NULL, NULL, 1, 0, 2, 0),
  (4, 0, 1, 0, NULL, NULL, 0, 0, NULL, 0),
  (5, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (6, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (7, 40, 10, 0, NULL, NULL, 40, 10, NULL, 0),
  (8, 40, 10, 0, NULL, NULL, 40, 10, NULL, 0),
  (9, 40, 17, 0, NULL, NULL, 40, 17, NULL, 0),
  (10, 35, 15, 0, NULL, NULL, 35, 15, NULL, 0),
  (11, 24, 0, 0, NULL, NULL, 24, 0, NULL, 0),
  (12, 30, 20, 0, NULL, NULL, 30, 20, NULL, 0),
  (13, 25, 10, 0, NULL, NULL, 25, 10, NULL, 0);

-- Component 1 is the alpha <-> beta pair, component 2 gamma alone: one size the cycle row cannot
-- guess from a single member, one it could.
INSERT INTO edge (id, src_id, dst_id, kind, tier, file_id, line, local_name, evidence) VALUES
  (1, 1, 2, 'calls', 'resolved', 1, 3, 'beta', NULL),
  (2, 1, 2, 'imports', 'resolved', 1, 3, 'beta', NULL),
  (3, 2, 1, 'calls', 'resolved', 1, 7, 'alpha', NULL),
  (4, 4, 5, 'contains', 'exact', 1, 11, 'measure', NULL),
  (5, 6, 5, 'tested_by', 'exact', 2, 5, 'measure', NULL),
  (6, 4, 3, 'inherits', 'resolved', 1, 11, 'gamma', NULL),
  (7, 5, 3, 'implements', 'resolved', 1, 13, 'gamma', NULL),
  (8, 7, 4, 'calls', 'resolved', 1, 22, 'Holder', NULL),
  (9, 3, 1, 'calls', 'resolved', 2, 1, 'alpha', NULL);
";

/// A migrated database with the fixture in it, read through the handle a tool holds.
fn fixture(label: &str) -> (TempDir, Conn) {
    store(label, FIXTURE_SQL)
}

/// A migrated database with `seed` executed in it.
fn store(label: &str, seed: &str) -> (TempDir, Conn) {
    let dir = TempDir::new(label);
    let path = dir.join("graph.db");
    {
        let mut writer = open_writer(&path).expect("open the writer");
        migrate(writer.connection_mut()).expect("migrate a fresh database");
        writer
            .connection()
            .execute_batch(seed)
            .expect("seed the fixture");
        writer.close().expect("close the writer");
    }
    let reader = open_reader(&path).expect("open the reader");
    (dir, reader)
}

/// One file, and `nodes` nodes with ids `1..=nodes` on lines of their own.
fn node_seed(nodes: usize) -> String {
    format!(
        "INSERT INTO file
  (id, path, language, sha256, size, line_count, parse_status, parse_error_ranges,
   indexed_generation)
VALUES
  (1, 'src/big.ts', 'typescript', printf('%064d', 1), 10, 10, 'ok', NULL, 'g1');

WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {nodes})
INSERT INTO node
  (id, file_id, parent_id, kind, subkind, name, qn, start_line, end_line, signature, docstring,
   is_test, props)
SELECT i, 1, NULL, 'function', NULL, printf('n%d', i), printf('src/big.ts::n%d', i), i, i,
  NULL, NULL, 0, '{{}}' FROM seq;"
    )
}

#[test]
fn blast_nodes_lists_every_node_by_id_with_the_facts_a_box_needs() {
    let (_dir, reader) = fixture("nodes");

    let nodes = blast_nodes(&reader).expect("read the node facts");
    assert!(
        nodes.complete,
        "fourteen nodes are nowhere near the cap, so the list is the whole graph"
    );
    assert_eq!(
        nodes.rows.iter().map(|row| row.id).collect::<Vec<_>>(),
        (1..=14).collect::<Vec<_>>(),
        "ordered by node id, the unmeasured node 14 included"
    );

    let alpha = &nodes.rows[0];
    assert_eq!(
        (
            alpha.qn.as_str(),
            alpha.kind.as_str(),
            alpha.path.as_str(),
            alpha.start_line,
            alpha.end_line,
            alpha.is_test,
        ),
        ("src/a.ts::alpha", "function", "src/a.ts", 3, 5, false),
        "a row carries the identity, the span and the test flag"
    );
    assert!(
        nodes.rows[5].is_test,
        "`spec_piece` is the fixture's test symbol and is flagged rather than filtered out"
    );
    assert_eq!(
        nodes.rows[13].qn.as_str(),
        "src/b.ts::unmeasured",
        "a node without a metrics row is still a box the adjacency can point at"
    );
}

#[test]
fn blast_nodes_flags_a_list_the_cap_cut() {
    let (_dir, reader) = store("nodes-cap", &node_seed(MAX_BLAST_NODES + 1));

    let nodes = blast_nodes(&reader).expect("read one node past the cap");
    assert_eq!(
        nodes.rows.len(),
        MAX_BLAST_NODES,
        "the cap keeps the rows, not the lookahead"
    );
    assert!(
        !nodes.complete,
        "one row past the cap means the list is a prefix, not the graph"
    );
    assert_eq!(
        (
            nodes.rows.first().map(|row| row.id),
            nodes.rows.last().map(|row| row.id)
        ),
        (Some(1), Some(MAX_BLAST_NODES as i64)),
        "the truncation keeps id order, so the prefix is the low-id end"
    );
}

#[test]
fn blast_edges_keeps_only_calls_and_imports_in_source_target_kind_order() {
    let (_dir, reader) = fixture("edges");

    let edges = blast_edges(&reader).expect("read the adjacency");
    assert!(edges.complete, "nine edges are nowhere near the cap");
    assert_eq!(
        edges
            .rows
            .iter()
            .map(|row| (row.src_id, row.dst_id, row.kind.as_str()))
            .collect::<Vec<_>>(),
        vec![
            (1, 2, "calls"),
            (1, 2, "imports"),
            (2, 1, "calls"),
            (3, 1, "calls"),
            (7, 4, "calls"),
        ],
        "`contains`, `tested_by`, `inherits` and `implements` are not dependencies; `calls` sorts \
         before `imports` on the same pair, which is why kind is in the order key"
    );
}

#[test]
fn blast_edges_flags_a_list_the_cap_cut() {
    // One pair of nodes and one distinct `line` per edge: the unique index is over
    // `(src_id, dst_id, kind, file_id, line, local_name)`, so `line` is what makes these rows
    // distinct without a second node.
    let seed = format!(
        "{} 
WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM seq WHERE i < {})
INSERT INTO edge (id, src_id, dst_id, kind, tier, file_id, line, local_name, evidence)
SELECT i, 1, 2, 'calls', 'resolved', 1, i, 'x', NULL FROM seq;",
        node_seed(2),
        MAX_BLAST_EDGES + 1
    );
    let (_dir, reader) = store("edges-cap", &seed);

    let edges = blast_edges(&reader).expect("read one edge past the cap");
    assert_eq!(edges.rows.len(), MAX_BLAST_EDGES);
    assert!(
        !edges.complete,
        "an adjacency missing a row draws a blast radius that stops early, so it must say so"
    );
}

#[test]
fn hub_rows_admits_both_thresholds_and_orders_by_fan_in_then_instability_then_id() {
    let (_dir, reader) = fixture("hubs");

    let hubs = hub_rows(&reader, 10).expect("list the hubs");
    assert_eq!(
        hubs.iter().map(|hub| hub.id).collect::<Vec<_>>(),
        vec![7, 8, 9, 10, 13],
        "ca descending, then the ratio ascending, then the id: 7 and 8 tie on both numbers, 9 \
         sorts after them at 17/57, 10 sits exactly at 0.30 and 13 exactly at the fan-in floor"
    );

    let top = &hubs[0];
    assert_eq!(
        (
            top.qn.as_str(),
            top.kind.as_str(),
            top.path.as_str(),
            top.start_line,
            top.in_degree,
            top.out_degree,
            top.ca,
            top.ce,
        ),
        (
            "src/a.ts::hub_big",
            "function",
            "src/a.ts",
            22,
            40,
            10,
            40,
            10
        ),
        "a hub row carries the identity, the span start and the two degrees beside the two \
         coupling numbers"
    );

    let admitted: Vec<i64> = hubs.iter().map(|hub| hub.id).collect();
    assert!(
        !admitted.contains(&11),
        "ca = 24 is one below the floor, so an instability of 0.0 does not make it a hub"
    );
    assert!(
        !admitted.contains(&12),
        "ca = 30 with ce = 20 is a coordinator at 0.40, not a dependency"
    );
    assert!(
        !admitted.contains(&14),
        "a node with no `node_metrics` row is not a hub, not even a zero one"
    );
}

#[test]
fn hub_count_is_the_total_the_capped_list_was_drawn_from() {
    let (_dir, reader) = fixture("hub-count");

    assert_eq!(
        hub_count(&reader).expect("count the hubs"),
        5,
        "the five the predicate admits, not the nine rows `node_metrics` holds"
    );
    let capped = hub_rows(&reader, 2).expect("a bounded list");
    assert_eq!(
        capped.iter().map(|hub| hub.id).collect::<Vec<_>>(),
        vec![7, 8],
        "the limit is the statement's, and it keeps the ranked end of the order"
    );
    assert_eq!(
        hub_rows(&reader, 0).expect("an empty list").len(),
        0,
        "a zero limit is a zero-row answer, not an unbounded read"
    );
    assert_eq!(
        hub_rows(&reader, -1)
            .expect("a negative limit is clamped")
            .len(),
        0,
        "SQLite reads `LIMIT -1` as no limit, so the read clamps it rather than binding it"
    );
}

#[test]
fn cycle_size_counts_the_measured_members_of_one_component() {
    let (_dir, reader) = fixture("cycle-size");

    assert_eq!(
        cycle_size(&reader, 1).expect("count the pair"),
        2,
        "component 1 is the alpha <-> beta pair"
    );
    assert_eq!(
        cycle_size(&reader, 2).expect("count the singleton"),
        1,
        "a component of one member is a size, not an absence"
    );
    assert_eq!(
        cycle_size(&reader, 99).expect("count a component nothing belongs to"),
        0,
        "no measured node is in that component: zero is the count, not an error"
    );
}
