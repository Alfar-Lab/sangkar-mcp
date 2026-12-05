//! The reverse blast walk over in-memory facts (`sangkar_domain::blast`).
//!
//! Every fixture is written as `src -> dst` — "`src` depends on `dst`" — so the dependents of a seed
//! are the nodes pointing at it, and a test that reads like the graph is the graph. The cases are
//! the shapes a dependency graph actually has: a diamond (one node two ways), a chain (the ordinary
//! case), a two-cycle and a self-loop (a symbol that reaches itself), duplicates (the writer emits
//! one edge per call site), and a graph bigger than any recursive walk could survive.
//!
//! Four values are pinned here rather than left to a caller's reading of the module doc:
//!
//! - the seed's own entry at hop 0, which is why `hop_of` can answer for it;
//! - `total`, which counts non-seed nodes and stays exact when `members` is capped;
//! - `max_hop`, which describes the *returned* slice, so a truncated list reports the depth it
//!   shows instead of a hop no row carries;
//! - the kind filter, because a `contains`/`tested_by` edge creating a dependent would overstate
//!   every blast radius in the dashboard by whole files.

use sangkar_domain::blast::{BLAST_KINDS, EdgeFact, Fact, Snapshot};

/// A plain node.
fn node(id: i64) -> Fact {
    Fact { id, is_test: false }
}

/// A node the indexer classified as a test.
fn test_node(id: i64) -> Fact {
    Fact { id, is_test: true }
}

/// An edge of any kind, for the filter cases.
fn edge_of(src: i64, dst: i64, kind: &str) -> EdgeFact {
    EdgeFact {
        src,
        dst,
        kind: kind.to_owned(),
    }
}

/// `src` calls `dst`.
fn call(src: i64, dst: i64) -> EdgeFact {
    edge_of(src, dst, "calls")
}

/// `src` imports `dst`.
fn import(src: i64, dst: i64) -> EdgeFact {
    edge_of(src, dst, "imports")
}

/// Nodes `1..=count`, in ascending id order.
fn nodes(count: i64) -> Vec<Fact> {
    (1..=count).map(node).collect()
}

#[test]
fn a_lone_node_is_only_its_own_hop_zero() {
    let snapshot = Snapshot::new(vec![node(7)], Vec::new());

    let blast = snapshot.blast(7, 10);

    assert_eq!(blast.members, vec![(7, 0)], "the seed sits at hop 0");
    assert_eq!(blast.total, 0, "the seed is not one of its dependents");
    assert!(!blast.truncated);
    assert_eq!(blast.max_hop, 0);
    assert_eq!(snapshot.hop_of(&blast, 7), Some(0));
    assert!(snapshot.contains(7));
}

#[test]
fn a_diamond_reports_each_node_once_at_its_closest_hop() {
    // 1 -> 2, 1 -> 3, 2 -> 4, 3 -> 4: the seed is reached by 2 and 3, and 1 through either.
    let snapshot = Snapshot::new(
        nodes(4),
        vec![call(1, 2), call(1, 3), call(2, 4), call(3, 4)],
    );

    let blast = snapshot.blast(4, 10);

    assert_eq!(blast.members, vec![(4, 0), (2, 1), (3, 1), (1, 2)]);
    assert_eq!(blast.total, 3);
    assert!(!blast.truncated);
    assert_eq!(blast.max_hop, 2);
    assert_eq!(
        snapshot.hop_of(&blast, 1),
        Some(2),
        "the far arm of the diamond does not move 1 closer"
    );
}

#[test]
fn a_chain_reports_increasing_hops_and_walks_one_way_only() {
    // 2 -> 1, 3 -> 2, … 6 -> 5.
    let edges: Vec<EdgeFact> = (2..=6).map(|id| call(id, id - 1)).collect();
    let snapshot = Snapshot::new(nodes(6), edges);

    let dependents = snapshot.blast(1, 100);
    assert_eq!(
        dependents.members,
        vec![(1, 0), (2, 1), (3, 2), (4, 3), (5, 4), (6, 5)]
    );
    assert_eq!(dependents.total, 5);
    assert_eq!(dependents.max_hop, 5);

    let leaves = snapshot.blast(6, 100);
    assert_eq!(
        leaves.members,
        vec![(6, 0)],
        "nothing depends on the far end of the chain: the walk is reverse, not symmetric"
    );
    assert_eq!(leaves.total, 0);
}

#[test]
fn a_two_cycle_returns_the_other_node_once() {
    let snapshot = Snapshot::new(vec![node(1), node(2)], vec![call(1, 2), call(2, 1)]);

    let blast = snapshot.blast(1, 10);

    assert_eq!(blast.members, vec![(1, 0), (2, 1)]);
    assert_eq!(
        blast.total, 1,
        "the seed is reached again through the cycle"
    );
    assert_eq!(blast.max_hop, 1);
    assert_eq!(
        snapshot.hop_of(&blast, 1),
        Some(0),
        "the cycle back to the seed does not add a second entry"
    );
}

#[test]
fn a_self_loop_adds_no_member() {
    let snapshot = Snapshot::new(vec![node(3)], vec![call(3, 3)]);

    let blast = snapshot.blast(3, 10);

    assert_eq!(blast.members, vec![(3, 0)]);
    assert_eq!(blast.total, 0);
    assert!(!blast.truncated);
}

#[test]
fn duplicate_edges_do_not_change_hops_or_order() {
    // The writer records one edge per call site, so the same pair arrives several times.
    let edges = vec![call(2, 1), call(3, 2), call(2, 1), import(2, 1), call(3, 2)];
    let snapshot = Snapshot::new(nodes(3), edges.clone());

    let blast = snapshot.blast(1, 10);
    assert_eq!(blast.members, vec![(1, 0), (2, 1), (3, 2)]);
    assert_eq!(blast.total, 2);
    assert_eq!(blast.max_hop, 2);

    let reordered = Snapshot::new(nodes(3), edges.into_iter().rev().collect());
    assert_eq!(
        reordered.blast(1, 10).members,
        blast.members,
        "the arrival order of the edges cannot reach the output"
    );
}

#[test]
fn only_calls_and_imports_make_a_dependent() {
    // 2 contains 1, 3 is tested by 1, 4 references 1: none of them breaks when 1 changes.
    let edges = vec![
        edge_of(2, 1, "contains"),
        edge_of(3, 1, "tested_by"),
        edge_of(4, 1, "references"),
        call(5, 1),
        import(6, 1),
    ];
    let snapshot = Snapshot::new(nodes(6), edges);

    let blast = snapshot.blast(1, 10);

    assert_eq!(BLAST_KINDS, ["calls", "imports"]);
    assert_eq!(
        blast.members,
        vec![(1, 0), (5, 1), (6, 1)],
        "only the calls and imports edges are walked"
    );
    assert_eq!(blast.total, 2);
    assert_eq!(snapshot.hop_of(&blast, 2), None);
    assert_eq!(snapshot.hop_of(&blast, 3), None);
    assert_eq!(snapshot.hop_of(&blast, 4), None);
    assert!(
        snapshot.contains(2),
        "a known node that is not a dependent is absent from the blast, not from the snapshot"
    );
}

#[test]
fn edges_naming_unknown_nodes_are_ignored() {
    let snapshot = Snapshot::new(
        vec![node(1), node(2)],
        vec![call(1, 99), call(99, 2), call(2, 1)],
    );

    let blast = snapshot.blast(1, 10);
    assert_eq!(blast.members, vec![(1, 0), (2, 1)]);
    assert_eq!(blast.total, 1);

    let unknown = snapshot.blast(2, 10);
    assert_eq!(
        unknown.members,
        vec![(2, 0)],
        "an edge from an id with no fact is not a dependent"
    );
    assert_eq!(unknown.total, 0);
    assert!(!snapshot.contains(99));
}

#[test]
fn an_unknown_seed_is_an_empty_blast() {
    let snapshot = Snapshot::new(vec![node(1), node(2)], vec![call(1, 2)]);

    let blast = snapshot.blast(99, 10);

    assert_eq!(blast.members, Vec::new());
    assert_eq!(blast.total, 0);
    assert!(!blast.truncated);
    assert_eq!(blast.max_hop, 0);
    assert_eq!(snapshot.hop_of(&blast, 99), None);
    assert!(!snapshot.contains(99));
}

#[test]
fn the_cap_truncates_the_list_but_not_the_total() {
    // 1 -> 100, 2 -> 1, 3 -> 2: three dependents at three different hops.
    let mut facts = nodes(3);
    facts.push(node(100));
    let snapshot = Snapshot::new(facts, vec![call(1, 100), call(2, 1), call(3, 2)]);

    let uncapped = snapshot.blast(100, 4);
    assert_eq!(uncapped.members, vec![(100, 0), (1, 1), (2, 2), (3, 3)]);
    assert_eq!(uncapped.total, 3);
    assert!(!uncapped.truncated, "four entries hold the whole blast");

    let capped = snapshot.blast(100, 2);
    assert_eq!(capped.members, vec![(100, 0), (1, 1)]);
    assert_eq!(capped.total, 3, "the true total survives the cap");
    assert!(capped.truncated);
    assert_eq!(
        capped.max_hop, 1,
        "max_hop describes the returned slice, not hops no returned row carries"
    );

    let empty = snapshot.blast(100, 0);
    assert_eq!(empty.members, Vec::new());
    assert_eq!(empty.total, 3);
    assert!(empty.truncated);
    assert_eq!(empty.max_hop, 0);
    assert_eq!(
        snapshot.hop_of(&empty, 1),
        None,
        "a node dropped by the cap is absent, never hop 0"
    );
}

#[test]
fn reachable_tests_are_the_tests_inside_the_blast() {
    // 5 -> 4 -> 3 -> 2 -> 1, with 3 and 5 marked as tests.
    let edges: Vec<EdgeFact> = (2..=5).map(|id| call(id, id - 1)).collect();
    let snapshot = Snapshot::new(
        vec![node(1), node(2), test_node(3), node(4), test_node(5)],
        edges,
    );

    let blast = snapshot.blast(1, 100);
    assert_eq!(snapshot.reachable_tests(&blast, 10), vec![(3, 2), (5, 4)]);
    assert_eq!(
        snapshot.reachable_tests(&blast, 1),
        vec![(3, 2)],
        "the nearest test is the one a capped payload keeps"
    );
}

#[test]
fn a_test_seed_is_reachable_at_hop_zero() {
    let snapshot = Snapshot::new(vec![test_node(9)], Vec::new());

    let blast = snapshot.blast(9, 10);

    assert_eq!(snapshot.reachable_tests(&blast, 10), vec![(9, 0)]);
}

#[test]
fn two_runs_produce_identical_vectors() {
    // A shape with every wrinkle at once: a diamond, a cycle, a duplicate and a filtered edge.
    let facts = vec![node(1), node(2), node(3), node(4), node(5), test_node(6)];
    let edges = vec![
        call(1, 2),
        call(3, 2),
        import(3, 1),
        call(2, 1),
        edge_of(4, 3, "contains"),
        call(5, 3),
        call(5, 3),
    ];
    let snapshot = Snapshot::new(facts.clone(), edges.clone());

    let first = snapshot.blast(3, 100);
    let second = snapshot.blast(3, 100);

    assert_eq!(first, second);
    assert_eq!(
        snapshot.reachable_tests(&first, 100),
        snapshot.reachable_tests(&second, 100)
    );
    assert_eq!(
        Snapshot::new(facts, edges.into_iter().rev().collect())
            .blast(3, 100)
            .members,
        first.members,
        "a second snapshot over the same facts in another order agrees"
    );
}

#[test]
fn five_thousand_nodes_walk_without_a_stack_overflow() {
    // 2 -> 1, 3 -> 2, … 5 000 -> 4 999: the chain a recursive walk dies on.
    let edges: Vec<EdgeFact> = (2..=5_000).map(|id| call(id, id - 1)).collect();
    let snapshot = Snapshot::new(nodes(5_000), edges);

    let blast = snapshot.blast(1, usize::MAX);

    assert_eq!(blast.members.len(), 5_000, "seed plus every link");
    assert_eq!(blast.total, 4_999);
    assert_eq!(blast.max_hop, 4_999);
    assert!(!blast.truncated);
    assert_eq!(blast.members[0], (1, 0));
    assert_eq!(blast.members[1], (2, 1));
    assert_eq!(blast.members[4_999], (5_000, 4_999));
    assert_eq!(snapshot.hop_of(&blast, 5_000), Some(4_999));
}
