//! The blast walk at the dashboard's target scale: 15 000 facts and 130 000 `calls`/`imports`
//! edges in one graph, built by plain arithmetic.
//!
//! `tests/blast.rs` pins the contract on shapes small enough to read edge by edge. This file pins
//! the same contract on the graph a real repository presents, because three of the module's claims
//! are about scale rather than about a case: the walk is iterative (a 5 000-link chain would nest
//! 5 000 stack frames), `total` counts reached nodes rather than returned rows (a 500-source hub
//! under a 10-row cap), and duplicate edges are absorbed by the adjacency (the writer records one
//! edge per call site, and 25 000 of the 130 000 arrive twice).
//!
//! The graph is five blocks of ids with no overlap:
//!
//! | Block | Ids | Edges |
//! |---|---|---|
//! | chain | `CHAIN_BASE..+CHAIN_NODES` | `i+1 -> i`, alternating `calls`/`imports` |
//! | hubs | `HUB_BASE..+HUBS` | a ~500-node pool window points at each hub |
//! | cycles | `CYCLE_BASE..+CYCLE_NODES` | fifty three-cycles, `a -> b -> c -> a` |
//! | pool | `POOL_BASE..+POOL` | the hub dependents; nothing in the graph points at them |
//! | isolates | `ISOLATE_BASE..+ISOLATES` | none |
//!
//! The constants below are the whole fixture. `HUB_EDGES` is derived from the 130 000 budget so
//! the split adds up, and the two const assertions fail to compile if a later edit breaks that.
//! Nothing here reads a clock: the suite is required to finish in a normal run, so the observed
//! duration belongs in the task's progress entry, not in an assertion that would flake on a loaded
//! machine.

use std::collections::BTreeSet;

use sangkar_domain::blast::{BLAST_KINDS, Blast, EdgeFact, Fact, Snapshot};

/// Every node the graph has, and the ids are exactly `0..NODE_COUNT`.
const NODE_COUNT: i64 = 15_000;

/// Every edge the graph has, duplicates included.
const EDGE_COUNT: usize = 130_000;

/// The reverse chain: `i+1 -> i`, so the seed at hop 0 is followed by one link per hop.
const CHAIN_NODES: i64 = 5_000;
const CHAIN_LINKS: usize = (CHAIN_NODES - 1) as usize;

/// Hubs with heavy fan-in, fed from the pool.
const HUBS: i64 = 200;

/// Fifty cycles of three nodes, so every member is at most two hops from any other.
const CYCLES: i64 = 50;
const CYCLE_LEN: i64 = 3;
const CYCLE_NODES: i64 = CYCLES * CYCLE_LEN;
const CYCLE_EDGES: usize = (CYCLES * CYCLE_LEN) as usize;

/// Nodes no edge names.
const ISOLATES: i64 = 100;

/// The hub dependents: the remainder of the id space once the named blocks are placed.
const POOL: i64 = NODE_COUNT - CHAIN_NODES - HUBS - CYCLE_NODES - ISOLATES;

/// The edges repeated a second time, in the other kind, at the tail of [`Graph::edges`].
const DUPLICATE_EDGES: usize = 25_000;

/// The hub edges, derived so that every shape adds up to [`EDGE_COUNT`].
const HUB_EDGES: usize = EDGE_COUNT - CHAIN_LINKS - CYCLE_EDGES - DUPLICATE_EDGES;

/// The edges left once the duplicate tail is removed: one per `(src, dst)` pair.
const UNIQUE_EDGES: usize = EDGE_COUNT - DUPLICATE_EDGES;

/// Fan-in of the narrow hubs; the first [`HUB_WIDE_HUBS`] hubs take one dependent more.
const HUB_BASE_FAN_IN: usize = HUB_EDGES / HUBS as usize;
const HUB_WIDE_HUBS: usize = HUB_EDGES % HUBS as usize;

// The split is the point of the fixture, so a mismatch is a build error rather than a test that
// quietly builds a different graph.
const _: () = assert!(UNIQUE_EDGES == CHAIN_LINKS + CYCLE_EDGES + HUB_EDGES);
const _: () = assert!(UNIQUE_EDGES + DUPLICATE_EDGES == EDGE_COUNT);

/// The first id of each block, in the order the blocks occupy the id space.
const CHAIN_BASE: i64 = 0;
const HUB_BASE: i64 = CHAIN_BASE + CHAIN_NODES;
const CYCLE_BASE: i64 = HUB_BASE + HUBS;
const POOL_BASE: i64 = CYCLE_BASE + CYCLE_NODES;
const ISOLATE_BASE: i64 = POOL_BASE + POOL;

const _: () = assert!(ISOLATE_BASE + ISOLATES == NODE_COUNT);
// A hub's dependents are one contiguous pool window, so the window has to fit inside the pool to
// keep them distinct: 500 dependents over 9 550 pool nodes.
const _: () = assert!((HUB_BASE_FAN_IN + 1) as i64 <= POOL);

/// A plain node.
fn node(id: i64) -> Fact {
    Fact { id, is_test: false }
}

/// An edge of any kind, for the duplicate cases.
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

/// The facts and edges of the synthetic repository, before a [`Snapshot`] freezes them.
struct Graph {
    facts: Vec<Fact>,
    edges: Vec<EdgeFact>,
}

impl Graph {
    /// A snapshot over a copy of both vectors, so one graph can feed several snapshots.
    fn snapshot(&self) -> Snapshot {
        Snapshot::new(self.facts.clone(), self.edges.clone())
    }

    /// The same graph with the duplicate tail removed: exactly the [`UNIQUE_EDGES`] pairs.
    ///
    /// Duplicates are appended after the unique edges rather than scattered, because that is what
    /// makes this view a slice instead of a second builder that could disagree with the first.
    fn without_duplicates(&self) -> Graph {
        Graph {
            facts: self.facts.clone(),
            edges: self.edges[..UNIQUE_EDGES].to_vec(),
        }
    }
}

/// The id of the hub at `index`.
fn hub_id(index: i64) -> i64 {
    HUB_BASE + index
}

/// The distinct dependents of the hub at `index`: every hub edge is a different pair.
fn fan_in(index: i64) -> usize {
    if (index as usize) < HUB_WIDE_HUBS {
        HUB_BASE_FAN_IN + 1
    } else {
        HUB_BASE_FAN_IN
    }
}

/// Builds the graph from bare arithmetic: no clock, no randomness, no environment, no I/O.
///
/// The chain comes first so that a duplicate of the first pair is a chain link, and the hubs come
/// last so that the duplicates that follow reach into every block.
fn graph() -> Graph {
    let facts: Vec<Fact> = (0..NODE_COUNT).map(node).collect();
    let mut edges: Vec<EdgeFact> = Vec::with_capacity(EDGE_COUNT);

    // The chain, `i+1 -> i`: a reverse walk from `CHAIN_BASE` climbs every link. The kinds
    // alternate because both are walked and neither may change a hop.
    for link in 1..CHAIN_NODES {
        let src = CHAIN_BASE + link;
        let dst = CHAIN_BASE + link - 1;
        edges.push(if link % 2 == 0 {
            call(src, dst)
        } else {
            import(src, dst)
        });
    }

    // Fifty three-cycles, `a -> b -> c -> a`: every member reaches the other two, never itself
    // twice.
    for cycle in 0..CYCLES {
        let base = CYCLE_BASE + cycle * CYCLE_LEN;
        for step in 0..CYCLE_LEN {
            edges.push(call(base + step, base + (step + 1) % CYCLE_LEN));
        }
    }

    // Hubs: each takes a contiguous window of the pool as its dependents, wrapped modulo the pool
    // size. Hubs are the only nodes with fan-in above one, and pool nodes are only ever sources.
    for hub in 0..HUBS {
        let dst = hub_id(hub);
        let window = hub * (HUB_BASE_FAN_IN as i64 + 1);
        for offset in 0..fan_in(hub) {
            let src = POOL_BASE + (window + offset as i64) % POOL;
            edges.push(call(src, dst));
        }
    }

    assert_eq!(
        edges.len(),
        UNIQUE_EDGES,
        "the three shapes fill the unique-edge budget exactly"
    );

    // The writer records one edge per call site, so a pair it already wrote arrives again, in the
    // kind it did not use the first time: the adjacency keys on the pair, not on the kind.
    for duplicate in 0..DUPLICATE_EDGES {
        let (src, dst, kind) = {
            let original = &edges[duplicate];
            let kind = if original.kind == "calls" {
                "imports"
            } else {
                "calls"
            };
            (original.src, original.dst, kind)
        };
        edges.push(edge_of(src, dst, kind));
    }

    assert_eq!(edges.len(), EDGE_COUNT, "duplicates fill the edge budget");

    Graph { facts, edges }
}

/// Every field of `blast`, so a mismatch names the field rather than the whole vector.
fn assert_same_blast(left: &Blast, right: &Blast, case: &str) {
    assert_eq!(left.members, right.members, "{case}: members differ");
    assert_eq!(left.total, right.total, "{case}: total differs");
    assert_eq!(
        left.truncated, right.truncated,
        "{case}: truncation differs"
    );
    assert_eq!(left.max_hop, right.max_hop, "{case}: max_hop differs");
}

#[test]
fn the_graph_has_the_documented_shape() {
    let graph = graph();

    assert_eq!(graph.facts.len(), NODE_COUNT as usize);
    let ids: BTreeSet<i64> = graph.facts.iter().map(|fact| fact.id).collect();
    assert_eq!(ids.len(), NODE_COUNT as usize, "every id appears once");
    assert_eq!(ids.iter().next(), Some(&CHAIN_BASE));
    assert_eq!(ids.iter().next_back(), Some(&(NODE_COUNT - 1)));

    assert_eq!(graph.edges.len(), EDGE_COUNT);
    assert_eq!(graph.without_duplicates().edges.len(), UNIQUE_EDGES);

    let pairs: BTreeSet<(i64, i64)> = graph
        .edges
        .iter()
        .map(|edge| (edge.src, edge.dst))
        .collect();
    assert_eq!(
        pairs.len(),
        UNIQUE_EDGES,
        "the 25 000 duplicate edges repeat a pair already in the graph"
    );

    let kinds: BTreeSet<&str> = graph.edges.iter().map(|edge| edge.kind.as_str()).collect();
    assert_eq!(
        kinds,
        BLAST_KINDS.into_iter().collect::<BTreeSet<_>>(),
        "the graph is built only from the kinds a blast walks"
    );
    let isolates_touched = graph
        .edges
        .iter()
        .filter(|edge| {
            (ISOLATE_BASE..NODE_COUNT).contains(&edge.src)
                || (ISOLATE_BASE..NODE_COUNT).contains(&edge.dst)
        })
        .count();
    assert_eq!(isolates_touched, 0, "the isolate block carries no edge");
}

#[test]
fn the_five_thousand_node_chain_walks_without_a_stack_overflow() {
    let snapshot = graph().snapshot();

    // A recursive walk nests one frame per link and dies here; this call returning at all is the
    // evidence that the walk is iterative.
    let blast = snapshot.blast(CHAIN_BASE, usize::MAX);

    assert_eq!(
        blast.members.len(),
        CHAIN_NODES as usize,
        "seed plus every link"
    );
    assert_eq!(
        blast.total, CHAIN_LINKS,
        "the seed is not its own dependent"
    );
    assert_eq!(blast.max_hop, CHAIN_LINKS as u16);
    assert!(!blast.truncated);

    for (index, &(id, hop)) in blast.members.iter().enumerate() {
        assert_eq!(
            (id, hop),
            (index as i64, index as u16),
            "link {index} sits {index} hops from the seed, in id order"
        );
    }
    assert_eq!(
        snapshot.hop_of(&blast, HUB_BASE),
        None,
        "a known hub is absent from the chain's blast"
    );
    assert_eq!(
        snapshot.hop_of(&blast, CHAIN_BASE + CHAIN_NODES - 1),
        Some(CHAIN_LINKS as u16)
    );
}

#[test]
fn a_hub_blast_respects_the_limit_and_keeps_the_true_total() {
    let snapshot = graph().snapshot();
    let hub = hub_id(0);
    let dependents = fan_in(0);

    let capped = snapshot.blast(hub, 10);

    assert_eq!(capped.members.len(), 10, "the cap cuts the list");
    assert_eq!(
        capped.total, dependents,
        "the count is every dependent reached"
    );
    assert!(
        capped.total > 10,
        "the hub has more dependents than the cap"
    );
    assert!(
        capped.truncated,
        "the returned list is shorter than the blast"
    );
    assert_eq!(
        capped.max_hop, 1,
        "the returned rows are the seed and hop 1"
    );
    assert_eq!(capped.members[0], (hub, 0), "the seed opens the list");
    assert_eq!(
        snapshot.hop_of(&capped, capped.members[1].0),
        Some(1),
        "the dependents are one hop from the hub"
    );

    let uncapped = snapshot.blast(hub, usize::MAX);
    assert_eq!(uncapped.members.len(), dependents + 1);
    assert_eq!(uncapped.total, dependents);
    assert!(!uncapped.truncated);
    assert_eq!(uncapped.max_hop, 1);

    // The narrow hubs sit one dependent below the wide ones; the derived fan-in covers both.
    let narrow = hub_id(HUBS - 1);
    let narrow_blast = snapshot.blast(narrow, usize::MAX);
    assert_eq!(narrow_blast.members.len(), fan_in(HUBS - 1) + 1);
    assert_eq!(narrow_blast.total, HUB_BASE_FAN_IN);
}

#[test]
fn duplicate_edges_do_not_change_hops() {
    let graph = graph();
    let with_duplicates = graph.snapshot();
    let without_duplicates = graph.without_duplicates().snapshot();

    for (seed, limit) in [
        (HUB_BASE, usize::MAX),
        (HUB_BASE, 7),
        (CHAIN_BASE, usize::MAX),
        (CYCLE_BASE, 10),
    ] {
        assert_same_blast(
            &with_duplicates.blast(seed, limit),
            &without_duplicates.blast(seed, limit),
            &format!("seed {seed} at limit {limit}"),
        );
    }

    assert_eq!(
        with_duplicates.blast(HUB_BASE, usize::MAX).total,
        fan_in(0),
        "the second copy of a pair does not add a dependent"
    );
}

#[test]
fn an_unknown_seed_is_an_empty_blast() {
    let snapshot = graph().snapshot();

    for unknown in [NODE_COUNT, -1] {
        let blast = snapshot.blast(unknown, 10);

        assert_eq!(blast, Blast::default(), "seed {unknown} has no fact");
        assert_eq!(blast.members, Vec::new());
        assert_eq!(blast.total, 0);
        assert!(!blast.truncated);
        assert_eq!(blast.max_hop, 0);
        assert_eq!(snapshot.hop_of(&blast, unknown), None);
        assert!(!snapshot.contains(unknown));
    }

    // An isolate is the other empty-looking answer: known, with no dependents, so the seed itself
    // is the one row.
    let isolated = snapshot.blast(ISOLATE_BASE, 10);
    assert_eq!(isolated.members, vec![(ISOLATE_BASE, 0)]);
    assert_eq!(isolated.total, 0);
    assert!(!isolated.truncated);
    assert!(snapshot.contains(ISOLATE_BASE));
}

#[test]
fn a_small_cycle_returns_each_member_once_at_its_shortest_hop() {
    let snapshot = graph().snapshot();

    for cycle in 0..CYCLES {
        let seed = CYCLE_BASE + cycle * CYCLE_LEN;
        let blast = snapshot.blast(seed, 10);

        assert_eq!(blast.members.len(), CYCLE_LEN as usize);
        assert_eq!(blast.total, CYCLE_LEN as usize - 1);
        assert_eq!(blast.max_hop, CYCLE_LEN as u16 - 1);
        assert_eq!(snapshot.hop_of(&blast, seed), Some(0));
        assert_eq!(
            snapshot.hop_of(&blast, seed + 1),
            Some(2),
            "the cycle a -> b -> c -> a reaches b the long way round"
        );
        assert_eq!(snapshot.hop_of(&blast, seed + 2), Some(1));
    }
}

#[test]
fn two_runs_over_the_same_input_produce_identical_vectors() {
    // Two independent builds, so the comparison covers the whole fixture and not just the walk.
    let first = graph().snapshot();
    let second = graph().snapshot();

    for (seed, limit) in [
        (CHAIN_BASE, usize::MAX),
        (HUB_BASE, 50),
        (CYCLE_BASE, 10),
        (ISOLATE_BASE, 10),
        (NODE_COUNT, 10),
    ] {
        let left = first.blast(seed, limit);
        let right = second.blast(seed, limit);
        assert_same_blast(&left, &right, &format!("seed {seed} at limit {limit}"));
        assert_eq!(left, right, "the whole blast agrees");
    }
}
