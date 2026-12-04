# Risks

| Risk | Mitigation |
|---|---|
| **The golden oracle is silently weakened.** Amending the expected document before `byte_compare`'s round-trip gate makes the byte assertion return `false` and skip, so every affected capture would pass structurally with no byte check. | TASK-005 ships the helper with a test that proves an amended document still reaches the byte comparison, and TASK-105's contract names the gate explicitly: round-trip the **capture**, then amend. |
| **Cycle detection runs on the wrong subgraph.** Reusing `in_degree`/`out_degree` would mix `contains` into coupling and produce 1,645 false "stable hubs". | The coupling kind set is a named constant in one place (`persist/health.rs`), the SQL selects it explicitly, and TASK-002's tests assert a `contains`-only node reports `ca = 0, ce = 0` and `instability = None`. |
| **Incremental publishes leave stale cycle data.** `finalize_generation` deliberately skips the whole-table degree recount on a neighbourhood-scoped run, so a cycle pass piggybacked on it would go stale in both directions — a formed cycle unseen, a broken one kept. | The health pass is unconditional and whole-graph, and TASK-002 tests a two-publish sequence: publish A has no cycle, publish B adds one edge that closes it, and B must report the cycle. |
| **`trace` page boundaries drift.** `trace` sizes each row byte-exactly; a new field that the sizing does not know about makes `next` cut one row early or late, which `trace.page.json` compares byte for byte. | `item_bytes` gains `CYCLE_FLAG_BYTES` in the same task that adds the field, and TASK-104's verify includes the polyglot page golden (which has a cycle available) plus the existing `trace.page` replay. |
| **The orphan counter reads as noise.** 869 candidates on this repository is 17% of all nodes; a number that large invites an agent to act on false positives, and the entry-point exemption cannot use `is_entry` because nothing writes it. | Decision recorded: only `function|method`, `is_test = 0`, plus a name-based entry set, and the payload/docs say "candidates" and why (`references`, dynamic dispatch and reflection are not edges). Classes are listed under `detail: "health"` with the missing-`instantiates`-edge caveat. |
| **The risk number moves in a way a user notices.** `risk.score` is documented with a worked example (`TOOLS-SPEC.md` §4: 0.62 is medium) and the band floors are pinned by tests; a multiplier changes scores for existing changes. | The six weights are untouched (base still sums to 1), the multipliers are named constants with saturation, and `TOOLS-SPEC.md` §4 gains the multiplier table plus a recomputed example in the same commit. `band_of` and the floor constants do not move. |
| **Statement-cache growth.** New reader methods with per-arity SQL could push past the 200-entry cap and make `health.statement_cache_entries` climb on every call. | New methods use fixed-shape SQL with `&'static str` keys; the one `IN (…)` list reuses the existing arity-ladder pattern from `read/edges.rs` and is keyed by family, as documented there. |
| **A fixture database refuses the new build.** The three parity fixtures ship checked-in `graph.db` files at `schema_version = 4`; a build at 5 must migrate them, and a test that opens them read-only would fail. | TASK-001 covers both directions in `tests/migrate.rs`: v4 → v5 migrates forward, and a v5 file opened by a v4 reader refuses with `schema_too_new`. Fixture files are never edited in place; the suite rebuilds them under `target/`. |
| **A whole-graph pass on every publish costs a large repository.** Incremental publishes currently avoid the full degree recount above 5,000 touched nodes; the new pass removes that escape for the cycle data. | Measured cost on this repository: 12,407 coupling rows read once, Tarjan over 5,056 nodes, in a transaction that already rebuilds `graph_edges` from the same table. If a future corpus shows a real cost, the escape is a stored `health_generation` meta key, which is deliberately **not** built now. |
| **Docs drift.** Six documents must move in the same commit or `rules.md` is violated, and one of them (`gaps-n-future-works.md`) carries measured numbers that must be re-measured, not estimated. | phase_2 owns them as three small tasks with the measure-then-write order stated in each packet, and its closing task refuses to pass on a stale number. |

## Open questions

None blocking. Two decisions taken during planning that a reviewer may want to revisit, both recorded
above with their evidence:

- `class` nodes are excluded from the orphan counter (measured: 529 of 654 have no coupling inbound).
- The `flags` array carries `["hub","cycle","orphan"]`, not literal `[hub]`/`[cycle]`/`[orphan]`
  strings, because the brackets are two bytes per row and carry no information in JSON.

## Deliberately deferred

- Cycle *participation as a stored per-edge flag* — derived from the two endpoints' `scc_id` instead,
  which needs no storage and cannot go stale relative to the nodes.
- Instability of a *file* or *module* aggregate — the request is per module/symbol, and the file-level
  aggregate would need its own coupling definition (do `contains` children's edges count?).
- A WebUI health panel — `graph_edges`/`node_layouts` are untouched, so the dashboard needs no change,
  and adding a panel is a separate product decision.
- Reachability-based `is_entry`/`reachable_count` (never written today) — out of scope, and their
  absence is why the orphan exemption is name-based.
