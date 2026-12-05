//! The graph-health reads of `read/health.rs` and the coupling fields of `read/metrics.rs`, on a
//! hand-built database.
//!
//! The fixture is raw `INSERT`s, not an indexer run: the four columns these reads return are written
//! by the writer's health pass, so seeding them directly is what lets one fixture hold every shape a
//! reader has to tell apart — a two-member cycle, a self-loop, a three-member cycle that must sort
//! ahead of both, a `contains`-only node with no coupling at all, a node outside every component, six
//! excluded entry names, a test symbol, a called symbol, and three real orphan candidates.
//!
//! `popular` carries `ca = 19, ce = 1` with a single outgoing edge: the fixture pins `instability`'s
//! arithmetic (`1 / 20 == 0.05`), not the counters an indexer would have derived from this graph. The
//! other degrees do match the seeded edges, which is why the cycle members are joined by `calls`.
//!
//! Every list is asserted in query order, because the order is the contract: `cycles` decides which
//! component a reviewer reads first, and `orphan_candidates` is followed by a human.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sangkar_store::db::{open_reader, open_writer};
use sangkar_store::migrate::migrate;
use sangkar_store::read::health::HealthCensus;
use sangkar_store::read::metrics::NodeMetrics;
use sangkar_store::read::reader::{GraphReader, SqliteReader};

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
            "sangkar-read-health-{label}-{}-{nanos}-{}",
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

/// Two files, nineteen nodes, ten edges and eighteen metrics rows: everything above, once.
const FIXTURE_SQL: &str = r"
INSERT INTO file
  (id, path, language, sha256, size, line_count, parse_status, parse_error_ranges, indexed_generation)
VALUES
  (1, 'src/a.ts', 'typescript', printf('%064d', 1), 320, 42, 'ok', NULL, 'g1'),
  (2, 'src/b.ts', 'typescript', printf('%064d', 2), 260, 36, 'ok', NULL, 'g1');

INSERT INTO node
  (id, file_id, parent_id, kind, subkind, name, qn, start_line, end_line, signature, docstring,
   is_test, props)
VALUES
  (1, 1, NULL, 'function', NULL, 'alpha', 'src/a.ts::alpha', 3, 5, 'alpha(): void', NULL, 0, '{}'),
  (2, 2, NULL, 'function', NULL, 'beta', 'src/b.ts::beta', 1, 3, 'beta(): void', NULL, 0, '{}'),
  (3, 1, NULL, 'function', NULL, 'gamma', 'src/a.ts::gamma', 7, 9, 'gamma(): void', NULL, 0, '{}'),
  (4, 1, NULL, 'class', NULL, 'Holder', 'src/a.ts::Holder', 11, 20, 'class Holder', NULL, 0, '{}'),
  (5, 1, 4, 'method', NULL, 'measure', 'src/a.ts::Holder.measure', 13, 15, 'measure(): void',
   NULL, 0, '{}'),
  (6, 1, NULL, 'function', NULL, 'run', 'src/a.ts::run', 22, 24, 'run(): void', NULL, 0, '{}'),
  (7, 1, NULL, 'function', NULL, 'lone', 'src/a.ts::lone', 26, 28, 'lone(): void', NULL, 0, '{}'),
  (8, 2, NULL, 'function', NULL, 'spare', 'src/b.ts::spare', 5, 7, 'spare(): void', NULL, 0, '{}'),
  (9, 2, NULL, 'function', NULL, 'called', 'src/b.ts::called', 9, 11, 'called(): void', NULL, 0,
   '{}'),
  (10, 2, NULL, 'function', NULL, 'spec_piece', 'src/b.ts::spec_piece', 13, 15, 'spec_piece(): void',
   NULL, 1, '{}'),
  (11, 1, NULL, 'variable', NULL, 'thing', 'src/a.ts::thing', 30, 30, 'const thing = 1', NULL, 0,
   '{}'),
  (12, 2, NULL, 'function', NULL, 'new', 'src/b.ts::new', 17, 19, 'new(): Widget', NULL, 0, '{}'),
  (13, 2, NULL, 'function', NULL, 'popular', 'src/b.ts::popular', 21, 23, 'popular(): void', NULL, 0,
   '{}'),
  (14, 1, NULL, 'function', NULL, 'pair_a', 'src/a.ts::pair_a', 32, 34, 'pair_a(): void', NULL, 0,
   '{}'),
  (15, 1, NULL, 'function', NULL, 'pair_b', 'src/a.ts::pair_b', 36, 38, 'pair_b(): void', NULL, 0,
   '{}'),
  (16, 2, NULL, 'function', NULL, 'trio_a', 'src/b.ts::trio_a', 25, 27, 'trio_a(): void', NULL, 0,
   '{}'),
  (17, 2, NULL, 'function', NULL, 'trio_b', 'src/b.ts::trio_b', 29, 31, 'trio_b(): void', NULL, 0,
   '{}'),
  (18, 2, NULL, 'function', NULL, 'trio_c', 'src/b.ts::trio_c', 33, 35, 'trio_c(): void', NULL, 0,
   '{}'),
  (19, 1, NULL, 'function', NULL, 'unmeasured', 'src/a.ts::unmeasured', 40, 42, 'unmeasured(): void',
   NULL, 0, '{}');

-- (node, in_degree, out_degree, is_entry, tested_depth, reachable_count, ca, ce, scc_id, in_cycle).
-- Node 19 has no row at all: an unmeasured node is absent from every health list, not in the zero
-- column.
INSERT INTO node_metrics
  (node_id, in_degree, out_degree, is_entry, tested_depth, reachable_count, ca, ce, scc_id, in_cycle)
VALUES
  (1, 1, 1, 0, 0, NULL, 1, 1, 1, 1),
  (2, 1, 1, 0, 1, NULL, 1, 1, 1, 1),
  (3, 1, 1, 0, NULL, NULL, 1, 1, 2, 1),
  (4, 0, 1, 0, NULL, NULL, 0, 0, NULL, 0),
  (5, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (6, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (7, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (8, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (9, 1, 0, 0, NULL, NULL, 1, 0, NULL, 0),
  (10, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (11, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (12, 0, 0, 0, NULL, NULL, 0, 0, NULL, 0),
  (13, 0, 1, 0, NULL, NULL, 19, 1, NULL, 0),
  (14, 1, 1, 0, NULL, NULL, 1, 1, 3, 1),
  (15, 1, 1, 0, NULL, NULL, 1, 1, 3, 1),
  (16, 1, 1, 0, NULL, NULL, 1, 1, 4, 1),
  (17, 1, 1, 0, NULL, NULL, 1, 1, 4, 1),
  (18, 1, 1, 0, NULL, NULL, 1, 1, 4, 1);

-- Component 1 is the 1 <-> 2 cycle, component 2 is gamma's self-loop, component 3 the 14 <-> 15
-- pair and component 4 the 16 -> 17 -> 18 -> 16 trio.
INSERT INTO edge (id, src_id, dst_id, kind, tier, file_id, line, local_name, evidence) VALUES
  (1, 1, 2, 'calls', 'resolved', 1, 3, 'beta', NULL),
  (2, 2, 1, 'calls', 'resolved', 2, 1, 'alpha', NULL),
  (3, 3, 3, 'calls', 'resolved', 1, 7, 'gamma', 'self-loop'),
  (4, 4, 5, 'contains', 'exact', 1, 11, 'measure', NULL),
  (5, 13, 9, 'calls', 'resolved', 2, 21, 'called', NULL),
  (6, 14, 15, 'calls', 'resolved', 1, 32, 'pair_b', NULL),
  (7, 15, 14, 'calls', 'resolved', 1, 36, 'pair_a', NULL),
  (8, 16, 17, 'calls', 'resolved', 2, 25, 'trio_b', NULL),
  (9, 17, 18, 'calls', 'resolved', 2, 29, 'trio_c', NULL),
  (10, 18, 16, 'calls', 'resolved', 2, 33, 'trio_a', NULL);
";

/// A migrated database with the fixture in it, read back through the reader a tool holds. The
/// directory is returned so it outlives the handle.
fn fixture(label: &str) -> (TempDir, SqliteReader) {
    let dir = TempDir::new(label);
    let path = dir.join("graph.db");
    {
        let mut writer = open_writer(&path).expect("open the writer");
        migrate(writer.connection_mut()).expect("migrate a fresh database");
        writer
            .connection()
            .execute_batch(FIXTURE_SQL)
            .expect("seed the fixture");
        writer.close().expect("close the writer");
    }
    let reader = open_reader(&path).expect("open the reader");
    (dir, SqliteReader::new(reader))
}

#[test]
fn metrics_for_carries_the_coupling_columns_and_the_component_flag() {
    let (_dir, reader) = fixture("metrics");

    let alpha = reader
        .metrics_for(1)
        .expect("read a cycle member")
        .expect("alpha was measured");
    assert_eq!((alpha.ca, alpha.ce), (1, 1));
    assert_eq!(alpha.scc_id, Some(1));
    assert!(alpha.in_cycle, "a two-member component is a cycle");

    let gamma = reader
        .metrics_for(3)
        .expect("read the self-loop")
        .expect("gamma was measured");
    assert_eq!(gamma.scc_id, Some(2));
    assert!(
        gamma.in_cycle,
        "a self-loop is its own component and still a cycle"
    );

    let holder = reader
        .metrics_for(4)
        .expect("read the contains-only class")
        .expect("Holder was measured");
    assert_eq!(
        (holder.ca, holder.ce, holder.scc_id, holder.in_cycle),
        (0, 0, None, false),
        "containment is not a dependency, so the class has no coupling and no component"
    );
}

#[test]
fn instability_is_none_when_nothing_was_measured_and_the_ratio_otherwise() {
    let (_dir, reader) = fixture("instability");

    let holder = reader
        .metrics_for(4)
        .expect("read the contains-only class")
        .expect("Holder was measured");
    assert_eq!(
        holder.instability(),
        None,
        "ca + ce == 0 is not measured, never 0.0"
    );

    let popular = reader
        .metrics_for(13)
        .expect("read the hub")
        .expect("popular was measured");
    assert_eq!(
        (popular.ca, popular.ce),
        (19, 1),
        "the fixture pins the two degrees"
    );
    assert_eq!(popular.instability(), Some(0.05), "1 / (19 + 1) is 0.05");

    let called = reader
        .metrics_for(9)
        .expect("read a pure callee")
        .expect("called was measured");
    assert_eq!(
        called.instability(),
        Some(0.0),
        "a measured node with no outgoing dependency is stable, not unmeasured"
    );

    // The same absence rule without a database, so the arithmetic is pinned where it lives.
    let unmeasured = NodeMetrics {
        node_id: 19,
        in_degree: 0,
        out_degree: 0,
        is_entry: false,
        tested_depth: None,
        reachable_count: None,
        ca: 0,
        ce: 0,
        scc_id: None,
        in_cycle: false,
    };
    assert_eq!(unmeasured.instability(), None);
}

#[test]
fn health_census_counts_cycles_self_loops_and_orphans() {
    let (_dir, reader) = fixture("census");

    assert_eq!(
        reader.health_census().expect("count the graph's health"),
        HealthCensus {
            // Components 1, 2, 3 and 4: the self-loop's singleton component counts as a cycle.
            cycles: 4,
            cycle_nodes: 8,
            orphans: 3,
            coupling_nodes: 10,
        }
    );
}

#[test]
fn cycles_lists_every_cycle_by_size_then_smallest_member_including_self_loops() {
    let (_dir, reader) = fixture("cycles");

    let components = reader.cycles(10).expect("list every component");
    assert_eq!(
        components
            .iter()
            .map(|component| (component.scc_id, component.size))
            .collect::<Vec<_>>(),
        vec![(4, 3), (1, 2), (3, 2), (2, 1)],
        "size descending, ties by the smallest member id, the self-loop last"
    );

    assert_eq!(
        components[0]
            .members
            .iter()
            .map(|member| member.id)
            .collect::<Vec<_>>(),
        vec![16, 17, 18],
        "members are ordered by qn"
    );
    assert_eq!(
        components[1]
            .members
            .iter()
            .map(|member| member.qn.as_str())
            .collect::<Vec<_>>(),
        vec!["src/a.ts::alpha", "src/b.ts::beta"]
    );
    assert_eq!(
        components[2]
            .members
            .iter()
            .map(|member| member.id)
            .collect::<Vec<_>>(),
        vec![14, 15]
    );
    let self_loop = components
        .iter()
        .find(|component| component.scc_id == 2)
        .expect("a self-loop is a cycle the list can show, not only a census count");
    assert_eq!(
        self_loop
            .members
            .iter()
            .map(|member| member.qn.as_str())
            .collect::<Vec<_>>(),
        vec!["src/a.ts::gamma"],
        "the component is the one node that calls itself"
    );

    let member = &components[0].members[0];
    assert_eq!(
        (member.file.as_str(), member.line, member.kind.as_str()),
        ("src/b.ts", 25, "function"),
        "a member carries the identity a tool renders"
    );

    let one = reader.cycles(1).expect("list the largest component only");
    assert_eq!(one.len(), 1, "the limit bounds components rather than rows");
    assert_eq!(one[0].size, 3);
    assert_eq!(one[0].members.len(), 3);
}

#[test]
fn orphan_candidates_excludes_entry_names_tests_and_called_symbols() {
    let (_dir, reader) = fixture("orphans");

    let orphans = reader.orphan_candidates(10).expect("list the candidates");
    assert_eq!(
        orphans
            .iter()
            .map(|orphan| orphan.qn.as_str())
            .collect::<Vec<_>>(),
        vec![
            "src/a.ts::Holder.measure",
            "src/a.ts::lone",
            "src/b.ts::spare",
        ],
        "`run`/`new` are entry names, `spec_piece` is a test, `called` has a caller, `thing` is not a \
         function, and `unmeasured` has no metrics row"
    );
    assert_eq!(
        (
            orphans[0].kind.as_str(),
            orphans[0].file.as_str(),
            orphans[0].line,
        ),
        ("method", "src/a.ts", 13)
    );
    assert_eq!(
        reader.orphan_candidates(2).expect("a bounded list").len(),
        2,
        "the limit is the statement's"
    );
}

#[test]
fn scc_ids_answers_the_measured_ids_and_leaves_an_unmeasured_one_out() {
    let (_dir, reader) = fixture("scc-ids");

    assert_eq!(
        reader.scc_ids(&[2, 1, 19, 4]).expect("read four ids"),
        vec![(1, Some(1)), (2, Some(1)), (4, None)],
        "ordered by node id: `None` is outside the coupling subgraph, and the unmeasured node 19 is \
         absent rather than null"
    );
}

#[test]
fn an_empty_id_list_is_answered_without_touching_the_statement_cache() {
    let (_dir, reader) = fixture("scc-ids-empty");

    assert!(reader.scc_ids(&[]).expect("no ids").is_empty());
    let stats = reader.cache_stats();
    assert_eq!(
        (stats.hits, stats.misses, stats.size),
        (0, 0, 0),
        "`IN ()` is not SQL, so the empty answer costs no statement: {stats:?}"
    );
}
