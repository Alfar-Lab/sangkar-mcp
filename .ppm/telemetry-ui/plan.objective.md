# Telemetry page redesign

## Objective

Replace the Telemetry page's eight flat panels with the dashboard design in the two reference screenshots: a page
header (project badge, title, live badge, window presets with their `since` dates, updated clock and a refresh
countdown), four KPI cards (execution events with a window-over-window delta, success rate with outcome chips,
median latency with p95/max, active days with a per-day sparkline), a surface distribution bar, an execution
breakdown table per function (calls, ok/not_found/error, p50/p95/max, sortable), a collapsible
tools / relations & coverage / index history panel, and an execution-events table with filter chips, search,
relative timestamps and a per-row payload inspector.

Why: the page is the only place a user sees whether the seven tools behave and how fast they answer. Today it
renders counts and raw rows only — no outcome split, no latency percentile, no per-day picture, and no surface
breakdown — so a slow `status` or a rising `not_found` rate is invisible.

## Scope

In:

- The execution fold in `sangkar-telemetry` (`ReportData.execution_summary`): per-function, per-surface, per-day
  and latency aggregates over the whole window.
- The Telemetry page under `webui/src/pages/telemetry/` — helpers and one component per section, plus the wide
  container it needs.
- `docs/my-product/TELEMETRY.md` (execution summary paragraph) and `docs/my-product/WEBUI.md` (page behaviour).
- `webui/e2e/dashboard.spec.js` assertions for the new page.

Out:

- The record schema and what the recorder writes (`sangkar-telemetry/src/record.rs`,
  `src/execution.rs`), recording consent, the CLI/MCP tool surfaces.
- The Sangkar page, the graph pipeline, the daemon lifecycle, installers, release workflow.
- Raising the WebUI's 200-row detail cap (`DETAIL_LIMIT`).
- New dependencies (no chart library; bars are CSS).
- Re-capturing the `assets/` screenshots (open question in `plan.risk.md`).

## Sources

- `docs/my-product/TELEMETRY.md` (§0 read/fold, §4 record fields; the "Execution summary" sentence at line 28 is
  the promise this plan makes true)
- `docs/my-product/WEBUI.md` (`/telemetry` route table at line 129, "Telemetry page" bullet at line 258)
- `docs/my-product/DESIGN.md`
- `AGENTS.md`, `.agents/prompts/rules.md`, `.agents/prompts/test-map.md`, `.agents/prompts/run-build.md`
- The two reference screenshots supplied by the user (not in the repository): Telemetry page, 7-day window,
  collapsed and expanded breakdown.

## Done when

- `GET /webui/api/projects/:id/telemetry?since=7d` returns `report.execution_summary` with `calls`, `latency_ms`,
  `statuses`, `functions[]`, `surfaces[]`, `days[]`, ordered as `plan.approach.md` pins.
- The page renders the six sections in the screenshot's order at a wide viewport, and keeps the existing
  recording-off banner, loading/stale/error status line, and inert rendering of telemetry-supplied text.
- `cargo fmt --all --check`, `cargo clippy -p sangkar-telemetry -p sangkar-cli --all-targets -- -D warnings`,
  `cargo test -p sangkar-telemetry`, `cargo test -p sangkar-cli --lib`, `cargo test -p sangkar-cli --test
  webui_api`, `cargo test -p sangkar-boundary`, `npm --prefix webui test`, `npm --prefix webui run build`, and
  `npm --prefix webui run test:e2e` all pass with the counts recorded in the closing task's progress.
