# Approach

## Current state (verified, with paths)

**The metrics table and who writes it.** `node_metrics(node_id, in_degree, out_degree, is_entry,
tested_depth, reachable_count)` — `rust/crates/sangkar-store/migrations/0000_init.sql:87-95`. The only
writer is `finalize_generation` (`rust/crates/sangkar-index/src/persist/finalize.rs:309`), which inserts
missing rows, derives `tested_by`/`tested_depth`, then recounts degrees either for a two-hop
neighbourhood or for the whole table (`scope_all` at `:363`, `NEIGHBOURHOOD_LIMIT = 5_000` at `:70`).
`is_entry` and `reachable_count` are **never written** (`finalize.rs:25-27`; measured: `is_entry != 0`
is 0 rows on this repository), so no entry-point exemption can use them.

**Degrees count every edge kind.** `DEGREE_UPDATE` (`finalize.rs:56-62`) counts all six kinds. Measured
on this repository's own graph (5,056 nodes, 18,634 edges): `contains` contributes 4,834 edges, so
1,645 nodes have a nonzero stored degree but zero coupling degree, and 1,673 nodes (33%) have no
coupling edge at all. Computing an instability index from the stored degrees would label those 1,645 as
`I = 0` "stable core". A coupling-scoped count is therefore required, not a reuse.

**The graph is already in memory at publish.** `rebuild_graph_layout`
(`rust/crates/sangkar-index/src/persist/finalize.rs:~700`) deletes and rebuilds `graph_edges` from the
whole `edge` table and reads it back into a `Vec` with an id→index `HashMap`, per publish. A Tarjan pass
reuses that same material: 12,407 coupling edges on this repository, and the pass is O(V+E).

**Cycles exist and matter.** Tarjan over `('calls','imports','inherits','implements')` on this
repository: 5 components with more than one node (13 nodes) plus 62 self-loops (direct recursion). The
largest: `tools.rs → service.rs → mcp.rs → tree.rs`. On the `polyglot` parity fixture: 1 component
(`duplicate.ts ↔ chain.ts`), 0 self-loops.

**Orphans are dominated by classes.** With afferent coupling over `('calls','imports','inherits',
'implements')`, candidates with zero in-degree: 1,398 among `function|method|class` — of which 529 are
`class` and 816 `function`, 53 `method`. 529 of 654 classes (81%) have no coupling inbound because no
`instantiates` edge kind exists; a class is reached only by `contains`. Adding `references` to afferent
coupling rescues only 61 of 1,398 (4%). Restricting to `function|method` yields **869**, and excluding
`main`/`index`/`init`/`setup`/`run`/`new` by name yields 835.

**`props` is empty in practice.** `declare.rs:130` writes `decorators` only, and every node in this
repository's graph has `props = {}`. There is no visibility, export or route flag to exempt, and the
`endpoint` node kind is declared but produced by no rule
(`rust/crates/sangkar-index/src/extract/mod.rs:33-36`).

**Risk is one formula, and three call sites.** `rust/crates/sangkar-domain/src/risk.rs`: six weighted
terms summing to 1 (`DEPENDENTS 0.30/50`, `IMPACTED_FILES 0.15/20`, `CHANGED_SYMBOLS 0.20/10`,
`UNTESTED 0.20/5`, `ENTRY_POINTS 0.10/2`, `REMOVED 0.05/3`), bands `MEDIUM_FROM = 0.34` /
`HIGH_FROM = 0.67`, three bands only (`low|medium|high` — there is no `critical`). `ImpactedFacts`
carries `nodes`, `files`, `max_indegree`, `top_qn`; `max_indegree`/`top_qn` feed a driver sentence and
**not** the score. Callers: `impact/handler.rs:905`, `summary/handler.rs:570,764,1070`.

**The `detail` precedent is established twice.** `status` (`DETAIL_DIAGNOSTICS`,
`status/manifest.rs:60`, gated `Option` fields with `skip_serializing_if`, `Health` included only when
diagnostics or a busy indexer) and `search` (`DETAIL_RANKING`, `search/manifest.rs:47`, with
`args_hash_with_detail` at `search/handler.rs:236` so existing cursors keep verifying). `summary` has
no `detail`; `impact` and `trace` have none either.

**`search --detail ranking` has no golden.** Every search capture's args are `--query …` with no
`detail`, so the ranking shape is pinned by `rust/crates/sangkar-tools/tests/search.rs:667-733` alone.
Adding to it costs no oracle churn.

**`trace` pages by exact bytes.** `trace/handler.rs` sizes items from their own values plus the
constants `EXTERNAL_FLAG_BYTES`/`IS_TEST_FLAG_BYTES` (`:149-150`) and cuts with `cap_rows` (`:726`). A
new per-row key must be added to `item_bytes` (`:512`) or a page boundary moves.

**The oracle cannot be recaptured.** `rust/tests/parity/README.md:263`: "There is no recapture any
more: the recorder was TypeScript and the tree it imported is gone." `goldens.rs` compares structurally
("unexpected in actual" for any key the capture lacks, `:800-822`) and then byte for byte
(`byte_compare`, `:1217`), whose round-trip gate (`:1229-1233`) returns false — silently skipping the
byte assertion — if the expected document no longer re-serialises to the captured `stdout`.

## Design

1. **Index-time precomputation, one new pass.** Tarjan plus the coupling-degree recount live in a new
   `rust/crates/sangkar-index/src/persist/health.rs`, called from `finalize_generation` after the
   degree pass and before the generation row, inside the same transaction. Rationale: cycles are a
   whole-graph fact that a neighbourhood-scoped incremental pass cannot answer; the edges are already
   in memory in the same transaction; the read path stays two indexed lookups.
2. **Four new columns, no stored float.** `ALTER TABLE node_metrics ADD ca INTEGER NOT NULL DEFAULT 0`,
   `ce INTEGER NOT NULL DEFAULT 0`, `scc_id INTEGER`, `in_cycle INTEGER NOT NULL DEFAULT 0`, plus
   `idx_metrics_ca` and `idx_metrics_cycle`. `instability = (ce == 0 && ca == 0) ? None :
   ce as f64 / (ca + ce) as f64` is a method on `NodeMetrics`. Rationale: one integer pair is the fact;
   the ratio is a presentation of it and must not be frozen into the file.
3. **Cycle membership = `scc_size > 1` or a self-loop.** `scc_id` groups members for listing; `in_cycle`
   folds in the 62 self-loops that a size-1 component would otherwise hide. An edge `(src, dst)` is
   cycle-closing iff both endpoints share an `scc_id` and that component is cyclic, or `src == dst`.
4. **Orphan = `ca == 0`, `kind ∈ {function, method}`, `is_test = 0`, name not in the entry set.** No
   stored column and no migration for it: it is a predicate over stored columns plus `node`, so storing
   it would be a second copy that can drift. Classes are reported only under `detail: "health"`, with
   the reason stated in the payload's own doc comment.
5. **`summary` gets a two-key `health` block on all three scopes, appended last**, and a
   `detail: "health"` mode that lists cycle members and orphan candidates. Rationale: the counts are
   whole-graph facts the hot path can afford (~8 tokens), while the lists are not; and a root-level key
   appended last keeps every existing key at its captured offset.
6. **`impact` keeps six weighted terms and applies multipliers.** `ImpactedFacts` grows
   `widest_instability: Option<f64>`, `cycle_nodes: usize`, `in_cycle: bool`. Score =
   `round2(clamp(base × (1 + CYCLE_MULT × in_cycle) × (1 + HUB_MULT × (1 − widest_instability) ×
   fan_in_share)))`. Rationale: changing the weights would move every documented score and break the
   formula's published example; a multiplier on a base that still sums to 1 keeps the existing numbers
   reproducible and makes the new terms monotone. **Direction:** risk rises as instability *falls* — a
   change to a stable hub (low `I`, high fan-in) is what breaks dependants; the example in the request
   (`fan-in: 42, instability: 0.05`) is exactly that shape.
7. **`search` and `trace` annotations are emitted only when true.** `flags` is an array of the closed
   set `["hub","cycle","orphan"]` (not literal `[hub]` strings: two bytes each, no dedupe, and a
   consumer would have to strip the brackets). `trace` gains `cycle: true` on the item; absent
   otherwise. Rationale: an absent key keeps every capture that has no cycle byte-identical.
8. **The oracle gains a declared amendment table.** `rust/tests/golden/amendments.json` plus
   `sangkar_core::golden_overlay`, applied after `byte_compare`'s round-trip gate; `support/tools_list.rs`
   gains the `summary` arm. Rationale: the only route that changes a default payload without editing a
   captured byte, and it mirrors a precedent already in the tree.

## Formatting and token budget, per tool

| Tool | Where the signal goes | Cost | Budget effect |
|---|---|---|---|
| `summary` (all scopes) | payload root, last: `"health":{"cycles":5,"orphans":869}` | ~8 tokens | none; 1200 stands |
| `summary --detail health` | `payload.health` widens to `circular_dependencies[]` (members with qn/file/line) + `orphan_symbols[]` + `ref_classes` count | ~600-900 tokens for 5 cycles + top 25 orphans | default raised to 2500 **only** when `detail=health`; `totals` gains `cycles_total`/`orphans_total`; `emit` trims the lists, and `budget_floor_of` refuses an impossible ceiling as `status` does |
| `impact` | existing `risk.drivers` sentences gain the numbers; `score`/`band` unchanged in shape | ~30 tokens on medium/high only (drivers are omitted at `low` today) | none; 2500 stands |
| `search --detail ranking` | `SearchResult.instability` (after `degree`) and `SearchResult.flags` (last) | ~14 tokens per row | none; 2000 stands |
| `trace` | `TraceItem.cycle: true`, present only on cycle-closing edges | ~14 bytes per marked row | `item_bytes` gains `CYCLE_FLAG_BYTES`; 3200 stands |

## Phases

### phase_0: Contract — schema, index-time health, read surface, risk formula

The four shapes everything else consumes: the columns, the writer that fills them, the `NodeMetrics`
fields and reader methods, and the risk signature. It is a sync barrier because phase 1's four tools
compile against these and a change to `NodeMetrics` or `ImpactedFacts` moves all four at once. Also
ships the oracle-amendment mechanism (no entries yet), so the mechanism is proved before it is needed.

### phase_1: Fan-out — the four tool payloads

Four independent tool modules plus one closing gate. Each owns its own handler, manifest and tests; the
closing task owns the amendment table and the `tools_list` overlay, and is the only place the full
golden replay runs, because until the last handler lands the captures legitimately disagree.

### phase_2: Record and gate — docs, measured numbers, full verification

`TOOLS-SPEC.md`, `DATABASE.md`, `agent/SKILL.md`, `project-layout.md`, `test-map.md` and
`gaps-n-future-works.md` move in the same commit as the behaviour, per `rules.md`. The closing task runs
the whole workspace, the goldens, `mcp_surface`, `args_render` and the WebUI build to prove nothing
outside the scope moved.
