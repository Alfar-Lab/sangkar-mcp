//! The whole-graph health pass: afferent/efferent coupling and the strongly-connected components that
//! make a dependency cycle visible, derived once per publish.
//!
//! `raw/0004_graph_health.sql` fixes what the four columns mean, and two of its decisions shape this
//! module:
//!
//! - the subgraph is [`COUPLING_KINDS`] and nothing else. `contains` is containment and `tested_by` is
//!   derived from a `calls` edge, so counting either would make `instability` a statement about
//!   nesting instead of about dependency;
//! - the pass is whole-graph on **every** publish, never scoped by the run's touched set: a cycle forms
//!   or breaks at the far end of an edge the run never rewrote, so a scoped pass would publish a cycle
//!   map wrong exactly where the caller cannot see it.
//!
//! Tarjan runs here with an explicit frame stack instead of recursion. The coupling graph is
//! unbounded — a generated bundle can hold a chain tens of thousands of calls deep — and a recursive
//! descent does not survive that on the default 8 MiB thread stack.
//!
//! `instability` is deliberately not here: `ce / (ca + ce)` is computed at read time, and `ca + ce = 0`
//! has to stay distinguishable from `0.0`.

use std::collections::HashMap;

use sangkar_core::errors::AppError;
use sangkar_store::{Transaction, params};

use crate::persist::finalize::ID_BATCH;

/// The dependency kinds: the one definition of the subgraph the health columns describe.
///
/// The SQL `IN` list is built from this array and never from a caller's string, so widening the
/// subgraph is one edit here rather than a hunt through statements.
pub const COUPLING_KINDS: [&str; 4] = ["calls", "imports", "inherits", "implements"];

/// What one health pass measured, for the worker's log and the publish test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HealthReport {
    /// `node` rows at the time of the pass: every one of them carries an `scc_id` afterwards.
    pub nodes: i64,
    /// Edge rows over [`COUPLING_KINDS`] at the time of the pass.
    pub coupling_edges: i64,
    /// Strongly-connected components of more than one member, plus the singleton ones with a
    /// self-loop.
    pub cycles: i64,
    /// Nodes inside those components: the count `summary`'s circular-dependencies answer reports.
    pub cycle_nodes: i64,
    /// Nodes with no coupling edge in either direction: the file rows, and every symbol nothing calls
    /// and that calls nothing.
    pub orphans: i64,
}

/// The marker [`components`] uses for a node Tarjan has not reached yet. No real discovery index can
/// take it, so it needs no second array.
const UNVISITED: usize = usize::MAX;

/// The hint every statement failure carries: the health columns are derived inside the caller's
/// transaction, so a failure here must discard the stage rather than publish a graph with half a
/// cycle map.
const FAILED_HINT: &str =
    "the health pass runs inside the run's own write transaction; nothing was published";

/// Every node, ordered by id. A node with no coupling edge is still a component — of itself — so the
/// pass needs the whole node set before it has anything to walk.
const SELECT_NODES: &str = "SELECT id FROM node ORDER BY id";

/// One node's four columns, one fixed arity. The four values differ per node, so they cannot ride the
/// batched `IN (...)` list the degree pass uses: that statement would carry one parameter set for
/// every id in the list. The batch below is what bounds the writes instead.
const UPDATE_HEALTH: &str =
    "UPDATE node_metrics SET ca = ?1, ce = ?2, scc_id = ?3, in_cycle = ?4 WHERE node_id = ?5";

/// Derives `ca`, `ce`, `scc_id` and `in_cycle` for every node and writes them, inside the caller's
/// transaction.
///
/// The rows come from one read of the coupling subgraph, and every number below is computed from that
/// one edge list: `ca` and `ce` are the rows landing on and leaving a node, the components come from
/// the same adjacency. Nothing is scoped by the run's touched set, because a cycle's membership has
/// nothing to do with which file this run rewrote.
///
/// # Errors
///
/// `internal` for every failure: a statement SQLite refuses, with the whole stage discarded by the
/// caller's own rollback.
pub fn derive_health(tx: &Transaction<'_>) -> Result<HealthReport, AppError> {
    let ids = node_ids(tx)?;
    let position: HashMap<i64, usize> = ids.iter().copied().zip(0..).collect();
    let edges = coupling_edges(tx)?;

    let mut ca = vec![0_i64; ids.len()];
    let mut ce = vec![0_i64; ids.len()];
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
    for &(src, dst) in &edges {
        // An edge whose end has no node row is not part of the graph; the schema's cascade is what
        // keeps that unreachable, and skipping it keeps a broken row from indexing off the end.
        let (Some(&from), Some(&to)) = (position.get(&src), position.get(&dst)) else {
            continue;
        };
        ce[from] += 1;
        ca[to] += 1;
        out[from].push(to);
    }

    let (component, sizes) = components(&out);
    let mut cyclic = vec![false; sizes.len()];
    for (id, &size) in sizes.iter().enumerate() {
        if size > 1 {
            cyclic[id] = true;
        }
    }
    // A self-call is a cycle of one: its component holds a single node, so only the edge can say so.
    for (node, children) in out.iter().enumerate() {
        if children.contains(&node) {
            cyclic[component[node]] = true;
        }
    }

    let mut rows = Vec::with_capacity(ids.len());
    let mut orphans = 0_i64;
    for (index, &node_id) in ids.iter().enumerate() {
        if ca[index] == 0 && ce[index] == 0 {
            orphans += 1;
        }
        rows.push(HealthRow {
            node_id,
            ca: ca[index],
            ce: ce[index],
            scc_id: as_i64(component[index]),
            in_cycle: i64::from(cyclic[component[index]]),
        });
    }
    let cycles = as_i64(cyclic.iter().filter(|flag| **flag).count());
    let cycle_nodes = cyclic
        .iter()
        .enumerate()
        .filter(|(_, flag)| **flag)
        .map(|(id, _)| sizes[id])
        .sum();
    write_health(tx, &rows)?;

    Ok(HealthReport {
        nodes: as_i64(ids.len()),
        coupling_edges: as_i64(edges.len()),
        cycles,
        cycle_nodes,
        orphans,
    })
}

/// One node's four derived columns, as the pass computed them.
struct HealthRow {
    node_id: i64,
    ca: i64,
    ce: i64,
    scc_id: i64,
    in_cycle: i64,
}

/// Writes the four columns in [`ID_BATCH`] batches, through one prepared statement.
fn write_health(tx: &Transaction<'_>, rows: &[HealthRow]) -> Result<(), AppError> {
    let mut update = tx
        .prepare(UPDATE_HEALTH)
        .map_err(|error| failed("preparing the health update", error))?;
    for batch in rows.chunks(ID_BATCH) {
        for row in batch {
            update
                .execute(params![
                    row.ca,
                    row.ce,
                    row.scc_id,
                    row.in_cycle,
                    row.node_id
                ])
                .map_err(|error| failed("writing a node's health columns", error))?;
        }
    }
    Ok(())
}

/// Tarjan's strongly-connected components, iterative.
///
/// Returns one component id per node index and the size of each component. `discovered`/`low` are the
/// two numbers the algorithm is stated with, `pending` is Tarjan's `S`, and `frames` is the call stack
/// the recursion would have used: a frame is `(node, next child position)` and the loop below is the
/// recursion's body — descend while the node has an unvisited child, close it when it has none. A node
/// closes into a component exactly when `low == discovered`, which is what pops `S` down to it.
fn components(out: &[Vec<usize>]) -> (Vec<usize>, Vec<i64>) {
    let mut discovered = vec![UNVISITED; out.len()];
    let mut low = vec![0_usize; out.len()];
    let mut on_pending = vec![false; out.len()];
    let mut component = vec![0_usize; out.len()];
    let mut sizes: Vec<i64> = Vec::new();
    let mut next_index = 0_usize;
    let mut pending: Vec<usize> = Vec::new();
    let mut frames: Vec<(usize, usize)> = Vec::new();

    for root in 0..out.len() {
        if discovered[root] != UNVISITED {
            continue;
        }
        discovered[root] = next_index;
        low[root] = next_index;
        next_index += 1;
        on_pending[root] = true;
        pending.push(root);
        frames.push((root, 0));

        while let Some(&(node, cursor)) = frames.last() {
            match out[node].get(cursor) {
                Some(&child) => {
                    if let Some(top) = frames.last_mut() {
                        top.1 += 1;
                    }
                    if discovered[child] == UNVISITED {
                        discovered[child] = next_index;
                        low[child] = next_index;
                        next_index += 1;
                        on_pending[child] = true;
                        pending.push(child);
                        frames.push((child, 0));
                    } else if on_pending[child] {
                        // Still on `S`, so this edge closes a path back into the open component: it
                        // can only lower the low link, and `low` is what decides the root below.
                        low[node] = low[node].min(discovered[child]);
                    }
                }
                None => {
                    frames.pop();
                    if let Some(&(parent, _)) = frames.last() {
                        low[parent] = low[parent].min(low[node]);
                    }
                    if low[node] == discovered[node] {
                        let id = sizes.len();
                        let mut size = 0_i64;
                        while let Some(member) = pending.pop() {
                            on_pending[member] = false;
                            component[member] = id;
                            size += 1;
                            if member == node {
                                break;
                            }
                        }
                        sizes.push(size);
                    }
                }
            }
        }
    }
    (component, sizes)
}

/// One integer column, every row, in id order: the node set the pass indexes against.
fn node_ids(tx: &Transaction<'_>) -> Result<Vec<i64>, AppError> {
    let mut select = tx
        .prepare(SELECT_NODES)
        .map_err(|error| failed("preparing the node read", error))?;
    let rows = select
        .query_map([], |row| row.get::<_, i64>(0))
        .map_err(|error| failed("reading node ids", error))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| failed("reading node ids", error))
}

/// The coupling subgraph, as `(src, dst)` pairs. One statement, whose `IN` list is [`COUPLING_KINDS`]
/// written out, so a row read here is already a coupling edge and the kind column has nothing left to
/// tell the pass.
fn coupling_edges(tx: &Transaction<'_>) -> Result<Vec<(i64, i64)>, AppError> {
    let sql = format!(
        "SELECT src_id, dst_id FROM edge WHERE kind IN ({})",
        kind_list()
    );
    let mut select = tx
        .prepare(&sql)
        .map_err(|error| failed("preparing the coupling edge read", error))?;
    let rows = select
        .query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)))
        .map_err(|error| failed("reading the coupling edges", error))?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|error| failed("reading the coupling edges", error))
}

/// `'calls', 'imports', …`: [`COUPLING_KINDS`] as a SQL value list.
fn kind_list() -> String {
    let mut list = String::with_capacity(COUPLING_KINDS.len() * 12);
    for (index, kind) in COUPLING_KINDS.iter().enumerate() {
        if index > 0 {
            list.push_str(", ");
        }
        list.push('\'');
        list.push_str(kind);
        list.push('\'');
    }
    list
}

/// `value` as the `i64` a column stores. A count that does not fit is a graph SQLite could not have
/// written, so the clamp is a placeholder rather than an error path nothing can reach.
fn as_i64(value: usize) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn failed(what: impl std::fmt::Display, error: impl std::fmt::Display) -> AppError {
    AppError::internal(format!("{what}: {error}")).with_hint(FAILED_HINT)
}
