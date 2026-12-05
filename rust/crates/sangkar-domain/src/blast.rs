//! The unbounded reverse walk over `calls`/`imports`: one symbol's dependents, with hops
//! (`TOOLS-SPEC.md` §6).
//!
//! `impact` answers the same question through the store, one hop at a time and under a depth
//! budget; a dashboard cannot ask it fifty questions per page, so this module takes the facts as
//! plain vectors — node ids with their `is_test` flag, plus the directed edges — and answers "who
//! depends on this, and how far away" from memory with no hop limit. Nothing here reads a database,
//! a clock or the environment. The columns `impact` would otherwise compute (`ca`, `ce`, `scc_id`,
//! `in_cycle`) are published by the indexer, so cycles, instability and orphans are deliberately
//! absent: a second implementation of them here is a second answer, and the two would drift.
//!
//! Four properties are the contract, not tuning:
//!
//! - **Only `calls` and `imports` are walked** ([`BLAST_KINDS`]). A `contains` edge says a file
//!   contains a symbol and a `tested_by` edge says a test covers a symbol; neither makes the
//!   containing file or the covering test stop working when the symbol changes, so neither makes a
//!   dependent.
//! - **The walk is iterative, over an explicit queue.** A recursive walk over a 5 000-symbol chain
//!   is a stack overflow waiting for an ordinary repository, and a chain is the shape a
//!   dependency graph has when it is not a diamond.
//! - **A hop is the shortest distance, and a duplicate edge cannot change it.** A node is reported
//!   once, at the hop that first reached it, so a diamond collapses and a cycle back to the seed is
//!   the caller's own starting point rather than new information.
//! - **The list is capped, the count is not.** [`Blast::total`] is what the walk found whatever
//!   `limit` did to [`Blast::members`], because a payload that says "3 dependents" while showing 3
//!   of 40 is a lie only [`Blast::truncated`] can prevent.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// The edge kinds a blast walks: an edit to `dst` can break `src` only if `src` calls or imports it.
///
/// The store's `edge.kind IN ('calls','imports')` and the dashboard's closure set name the same two
/// strings; this constant is the one place a Rust caller reads them from, so a query cannot gain a
/// third kind unnoticed.
pub const BLAST_KINDS: [&str; 2] = ["calls", "imports"];

/// One node, as the store publishes it: identity, and whether the indexer classified it as a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fact {
    pub id: i64,
    pub is_test: bool,
}

/// One edge, `src` depends on `dst`, as the store selects it.
///
/// The kind is a `String` and not an enum: the filter keeps [`BLAST_KINDS`] and drops the rest
/// silently, and a five-variant enum here would have to grow every time the indexer learns a new
/// edge kind that is not a dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EdgeFact {
    pub src: i64,
    pub dst: i64,
    pub kind: String,
}

/// The dependents of one seed, nearest first.
///
/// `members` is `(id, hop)` in `(hop, id)` order and holds the seed at hop 0: "the seed is zero
/// hops from itself" is what makes [`Snapshot::hop_of`] total over a blast, and it keeps a caller
/// from having to special-case the seed before printing a chain. `total` counts reached nodes
/// *excluding* the seed, so a payload that lists dependents and quotes `total` agrees without
/// arithmetic.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Blast {
    /// `(id, hop)`, ordered by hop and then by id; capped at the caller's `limit`.
    pub members: Vec<(i64, u16)>,
    /// Reached non-seed nodes. Exact even when `members` is capped; never a `members.len()` copy.
    pub total: usize,
    /// `members` is not the whole reachable set.
    pub truncated: bool,
    /// The largest hop in `members`, so a capped list describes what it actually shows.
    pub max_hop: u16,
}

/// The facts of one graph generation, frozen into the adjacency a reverse walk needs.
///
/// Only "who points at this node" is kept, because a blast never walks forward; that is also why a
/// duplicate edge costs one set insert and can never change a hop. Both collections are ordered so
/// the walk's output does not depend on the order the facts arrived in.
pub struct Snapshot {
    /// Every id in the snapshot. An edge naming anything else is dropped at construction.
    known: BTreeSet<i64>,
    /// The subset the indexer marked `is_test`.
    tests: BTreeSet<i64>,
    /// `dst` → the ascending `src`s that depend on it. Absent when nothing points at a node.
    reverse: BTreeMap<i64, Vec<i64>>,
}

impl Snapshot {
    /// Freezes the facts into a reverse adjacency, keeping only [`BLAST_KINDS`] between two known
    /// nodes.
    ///
    /// An edge with an unknown endpoint is dropped rather than stored as a dangling id: the walk
    /// reports ids, and an id with no fact behind it would surface in a payload as a symbol with no
    /// name. A repeated fact is idempotent, and `is_test` is the union of the duplicates — a node
    /// the indexer called a test stays a test.
    #[must_use]
    pub fn new(facts: Vec<Fact>, edges: Vec<EdgeFact>) -> Self {
        let mut known = BTreeSet::new();
        let mut tests = BTreeSet::new();
        for fact in facts {
            known.insert(fact.id);
            if fact.is_test {
                tests.insert(fact.id);
            }
        }

        let mut reverse: BTreeMap<i64, BTreeSet<i64>> = BTreeMap::new();
        for edge in edges {
            if !BLAST_KINDS.contains(&edge.kind.as_str()) {
                continue;
            }
            if !known.contains(&edge.src) || !known.contains(&edge.dst) {
                continue;
            }
            reverse.entry(edge.dst).or_default().insert(edge.src);
        }

        Self {
            known,
            tests,
            reverse: reverse
                .into_iter()
                .map(|(dst, srcs)| (dst, srcs.into_iter().collect()))
                .collect(),
        }
    }

    /// Everyone who reaches `seed` through `calls`/`imports`, at the shortest hop, capped at
    /// `limit` entries.
    ///
    /// The walk itself is unbounded — breadth is the question being asked — and `limit` cuts only
    /// the returned list, counting the seed's own hop-0 entry. An unknown seed has no dependents to
    /// report, not a zero-width one: the answer is [`Blast::default`], and
    /// [`Snapshot::contains`] is what tells a caller the difference between "nothing depends on
    /// this" and "this is not in the snapshot".
    #[must_use]
    pub fn blast(&self, seed: i64, limit: usize) -> Blast {
        if !self.known.contains(&seed) {
            return Blast::default();
        }

        let mut reached: BTreeMap<i64, u16> = BTreeMap::from([(seed, 0)]);
        let mut queue: VecDeque<(i64, u16)> = VecDeque::from([(seed, 0)]);
        while let Some((node, hop)) = queue.pop_front() {
            let Some(sources) = self.reverse.get(&node) else {
                continue;
            };
            // `u16` is the wire width of a hop. Saturation keeps a 65 535-deep chain from wrapping
            // hops back to 0 (which would move a dependent next to the seed) or panicking.
            let next = hop.saturating_add(1);
            for source in sources {
                if reached.contains_key(source) {
                    continue;
                }
                reached.insert(*source, next);
                queue.push_back((*source, next));
            }
        }

        let mut members: Vec<(i64, u16)> = reached.into_iter().collect();
        members.sort_by_key(|&(id, hop)| (hop, id));

        // The seed is in `reached` by construction, so `total` is every other entry.
        let total = members.len().saturating_sub(1);
        let truncated = members.len() > limit;
        members.truncate(limit);
        let max_hop = members.iter().map(|&(_, hop)| hop).max().unwrap_or(0);
        Blast {
            members,
            total,
            truncated,
            max_hop,
        }
    }

    /// The tests among `blast`'s members, nearest first, capped at `limit` entries.
    ///
    /// Read off the blast rather than off the whole snapshot: "which tests does this change reach"
    /// is a question about the walk that was already run, and re-walking would let the two answers
    /// disagree. A test seed is reachable at hop 0 and is reported as such. The cap is silent — the
    /// caller owns the payload and [`Blast::total`] is the count it quotes.
    #[must_use]
    pub fn reachable_tests(&self, blast: &Blast, limit: usize) -> Vec<(i64, u16)> {
        blast
            .members
            .iter()
            .copied()
            .filter(|(id, _)| self.tests.contains(id))
            .take(limit)
            .collect()
    }

    /// The hop `id` sits at inside `blast`, or `None` when the blast does not contain it.
    ///
    /// `None` and not `0`: hop 0 belongs to the seed, and a caller that read a missing node as "zero
    /// hops away" would draw it as the changed symbol.
    #[must_use]
    pub fn hop_of(&self, blast: &Blast, id: i64) -> Option<u16> {
        blast
            .members
            .iter()
            .find(|&&(member, _)| member == id)
            .map(|&(_, hop)| hop)
    }

    /// Whether the snapshot has a fact for `id`.
    ///
    /// The same predicate that decides whether an edge is usable, exposed because a caller otherwise
    /// cannot tell an id the indexer does not know from one nothing depends on.
    #[must_use]
    pub fn contains(&self, id: i64) -> bool {
        self.known.contains(&id)
    }
}
