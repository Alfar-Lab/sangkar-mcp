## Objective
Surface architecture health (cycles, stable-but-heavily-used hubs, orphans) and an interactive blast radius inside the Sangkar dashboard. One click on any graph node answers "what breaks, how far, and is it tested" without leaving the canvas, and the numbers are the published ones the tools already answer with.

## Scope
- In: a WebUI read model over the health facts published by `.ppm/graph-health` (`node_metrics.ca/ce/scc_id/in_cycle`, `read::health` census/cycles/orphans, `NodeMetrics::instability`); one new reverse-walk read and domain algorithm for blast radius; three WebUI routes with a generation-keyed blast snapshot; canvas highlight/dim states; a Node Inspector card; a Health audit drawer; unit, integration and browser parity tests; the docs that name the new modules and routes.
- Out: deriving SCC, coupling or orphans again (`.ppm/graph-health` owns that pass, its migration `0004_graph_health.sql` and its reindex), any migration or schema change of our own, a new MCP tool or CLI verb, publish-time population of `is_entry`/`reachable_count`, endpoint extraction, project registration from the browser, whole-repo export, new frontend dependencies, new theme palette.

## Sources
- Dependency plan: [`../../.ppm/graph-health/plan.approach.md`](../../.ppm/graph-health/plan.approach.md) and its `tasks/phase_0.json` (columns, `NodeMetrics`, `read::health`, hub/orphan predicates), `tasks/phase_1.json` (summary/search/trace payloads).
- Routes, errors, caps: [`docs/my-product/WEBUI.md`](../../docs/my-product/WEBUI.md), [`DATABASE.md`](../../docs/my-product/DATABASE.md), [`TOOLS-SPEC.md`](../../docs/my-product/TOOLS-SPEC.md) §6 (impact), [`DESIGN.md`](../../docs/my-product/DESIGN.md) (absence semantics).
- Verified read model: `rust/crates/sangkar-store/migrations/0000_init.sql:87-98` (`node_metrics` DDL), `rust/crates/sangkar-index/src/persist/finalize.rs:25-28,57-107` (degrees and `tested_by`; `is_entry`/`reachable_count` unwritten), `rust/crates/sangkar-store/src/read/{graph.rs,metrics.rs,edges.rs}`, `rust/crates/sangkar-domain/src/neighbors.rs:39-41` (`EXPAND_DEPTH_MAX = 4`), `rust/crates/sangkar-index/src/extract/mod.rs:31-36` (`endpoint` declared, never produced).
- Rules and maps: [`.agents/prompts/rules.md`](../../.agents/prompts/rules.md), [`test-map.md`](../../.agents/prompts/test-map.md), [`project-layout.md`](../../.agents/prompts/project-layout.md).
- Current WebUI: `webui/src/pages/sangkar/{helper.ts,layout.ts}`, `components/main_panel/{GraphBody.jsx,GraphHeader.jsx,GraphFilters.jsx}`, `components/ProjectGraph.jsx`, `sangkar.jsx`, `webui/src/theme.css`, `webui/tests/graph-*.test.js`, `webui/e2e/dashboard.spec.js`.

## Done when
- `GET /webui/api/projects/:id/graph/health`, `/graph/health/orphans` and `/graph/node/:id/blast` answer per generation with fixed caps and `eq`/`gte` absence flags, reading the published columns and adding no migration of their own.
- The dashboard's cycles, orphan count and hub rows are equal to `summary` with `detail: health` and `search` with `detail: ranking` on the same published graph; only the blast radius is new.
- Clicking a node highlights its reverse `calls`/`imports` closure and dims unrelated nodes and edges; the inspector shows `In`/`Out`, `Ca`/`Ce`, `I`, cycle membership and reachable tests, and states the entry-point absence instead of inventing one.
- The Health drawer lists cycles (cross-file first), ranked low-`I`/high-fan-in hubs and paged orphans; every row is keyboard reachable and clicking one highlights and focuses the canvas.
- Scale evidence exists for 15 000 nodes / 130 000 edges on the blast walk, and `cargo test --locked --workspace`, `npm --prefix webui test && npm --prefix webui run build`, the bundled-binary Playwright suite and `git diff --check` all exit 0.
