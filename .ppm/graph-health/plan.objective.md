# Objective

Add structural health to the graph — strongly connected components over the coupling subgraph, per-node
afferent/efferent coupling and the instability index it yields, and orphan/dead-code candidates — and
surface it through the **seven existing** tools only. No eighth tool, no new argument on `impact` or
`trace`: the signal arrives inside answers the agent already calls.

The product principle is "minimum action, maximum info": one publish-time whole-graph pass costs ~12k
edge rows on this repository, and in exchange every `summary`, `search --detail ranking`, `trace` and
`impact` answer gains a cycle/orphan/instability fact without an extra call or an extra schema token.

## In scope

- `node_metrics` gains coupling degrees (`ca`, `ce`), an SCC id and a cycle flag, written by one new
  whole-graph pass in the indexer's publish transaction.
- `summary`: a two-key `health` block on all three scopes, plus `detail: "health"` listing the cycles
  and orphan candidates with file/line.
- `impact`: cycle participation and the widest dependant's instability enter `risk::score` as
  multipliers, and reach the wire in the existing `drivers` sentences.
- `search`: under the existing `detail: "ranking"`, each hit gains `instability` and a `flags` array
  (`hub`, `cycle`, `orphan`).
- `trace`: an edge whose two endpoints share a strongly connected component gains `cycle: true`.
- The golden oracle gains a declared-amendment mechanism so the sixteen affected captures keep their
  captured bytes unedited.

## Out of scope

- Any new MCP tool, and any new argument on `impact` or `trace`.
- Any change to `graph_edges` / `node_layouts` / the R-Tree viewport, and therefore to the WebUI.
- Unstoring `instability`: it stays a derived value, never a column.
- `class` nodes in the orphan counter (see the approach: 529 of 654 classes have no coupling inbound
  because the graph has no `instantiates` edge).
- Re-index-path changes: `resolve.rs`, `extract/`, `discover.rs` are untouched.

## Sources

- `docs/my-product/DATABASE.md` — tables, index plan, publish protocol.
- `docs/my-product/TOOLS-SPEC.md` — per-tool payload keys and budgets.
- `docs/my-product/DESIGN.md` — absence semantics, the risk answer's shape.
- `.agents/prompts/rules.md` — the six module rules and the "docs move with the change" table.
- `.agents/prompts/test-map.md` — the change-to-test map.
- `rust/tests/parity/README.md` — why a captured golden is never edited, and what a replay asserts.

## Done when

`cargo test --locked --workspace && cargo fmt --all --check && cargo clippy --workspace --all-targets
-- -D warnings && cargo test -p sangkar-boundary` passes from `rust/`, the goldens replay with **zero
edited files under `rust/tests/golden/`** (new expected keys live in `rust/tests/golden/amendments.json`),
and a fresh `sangkar index --mode full` over this repository then answers:

- `sangkar summary` (default scope) shows `health: {cycles: N, orphans: M}` with `N` = 5 and `M` = 869
  ±the drift of the tree since this plan was written;
- `sangkar summary --detail health` lists those cycles with member qns and file/line;
- `sangkar search <hub name> --detail ranking` shows `instability` and a `flags` entry;
- `sangkar trace <name in a cycle>` marks the cycle-closing edge with `cycle: true`;
- `sangkar impact --paths <path>` reports `in_cycle` in its risk drivers when the change reaches a cycle.
