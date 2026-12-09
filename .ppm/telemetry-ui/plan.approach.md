# Approach

## Current state (verified)

- `webui/src/pages/telemetry/telemetry.jsx` (57 lines) renders a window fieldset with three buttons, one
  `role="status"` line and `<Snapshot snapshot={…} />`. It owns window state and the poll from
  `createTelemetryPoll`.
- `webui/src/pages/telemetry/helper.ts` (128) holds `POLL_INTERVAL_MS = 5000`, `TELEMETRY_WINDOWS`,
  `windowStartDate`, the formatters (`number`, `percent`, `text`, `counts`, `clock`), `statusMessage`,
  `isSnapshot` and the poll itself (one request in flight, next scheduled after settle, epoch-guarded `stop`).
- `webui/src/pages/telemetry/components/Snapshot.jsx` (127) renders the recording-off banner, a no-records note
  and five sections — Totals (8 stat cards), Tools, Relations and coverage, Index history, Execution events — all
  through `components/Table.jsx` (23 lines, no sorting, no filtering, no row interaction).
- `webui/src/main.jsx:79` wraps every non-workspace view in `dashboard-frame` → `max-w-6xl`.
- Payload: `GET /webui/api/projects/:id/telemetry?since=<1d|7d|30d>` →
  `{ project_id, recording_enabled, report }` (`rust/crates/sangkar-cli/src/webui/telemetry.rs`), where
  `report` is `ReportData` (`rust/crates/sangkar-telemetry/src/report.rs:266`):
  `totals, executions, tools, status_mix, error_mix, truncation, relations, coverage, arg_names, index_runs,
  unresolved_trend, sessions, window`.
- `tools`, `status_mix`, `error_mix` are folded over **call** records (`TelemetryRecord::Call`) only
  (`report.rs:654-700`). Execution records (`ExecutionRecord`: `timestamp, function, args, status, exit_code,
  error_code, exit_message, duration_ms`) reach the page only as the capped row vector
  (`DETAIL_LIMIT = 200`, drained in `webui/telemetry.rs`). Consequence: per-function outcome counts, execution
  latency percentiles, the surface share and per-day execution counts have **no source in today's payload**.
- The fold already receives the full execution slice (`aggregate_with_executions(records, executions, …)`), and
  execution timestamps already feed `totals.days` and the window bounds — so the aggregates belong there.
- `docs/my-product/TELEMETRY.md:28` already states the page "shows an Execution summary … grouped by tool" with
  outcome counts and median/maximum duration; the page does not. This plan makes payload, page and doc agree.
- `docs/my-product/WEBUI.md:258` describes the page's poll, windows and error copy — it must grow the new
  sections.
- e2e today: `webui/e2e/dashboard.spec.js:84` pins `heading 'Execution events'`; `:886` pins a Function cell
  holding a hostile string. Both must survive the redesign.
- Telemetry line counts on this machine (7-day window): a real window is ~200 executions, so ordering and
  tie-breaking rule matter for a stable UI.

## Design

1. **Fold execution aggregates server-side** into `ReportData.execution_summary`, next to `executions`.
   Rationale: the row list is capped, the fold already holds every record, and one field serves the WebUI and any
   later reader. Shape:

   ```text
   ExecutionSummary {
     calls: u64,
     latency_ms: DurationStats,            // p50, p95, mean, max — nearest-rank, existing percentile()
     statuses: BTreeMap<String, u64>,      // ordered by key
     functions: Vec<FunctionStats>,        // calls desc, then function name asc
     surfaces: Vec<SurfaceShare>,          // calls desc, then surface asc
     days: Vec<ExecutionDay>,              // date ascending
   }
   FunctionStats { function, surface, calls, statuses, duration_ms: DurationStats }
   SurfaceShare { surface, calls, share }        // share = round4(calls / summary.calls)
   ExecutionDay { date, calls, statuses }
   ```

   `surface` is the segment before the first `.` of `function`, and `other` when the name has no dot — the
   recorder's own name shape (`webui.trace`, `mcp.search`, `cli.status`, and a bare `search` from fixtures). Every
   duration is `u64` ms cast to `f64` for the existing `percentile`/`mean_of`/`max_of` helpers. An empty window
   yields `calls: 0`, zeroed `latency_ms`, empty maps and empty vectors.

2. **Legacy sections keep their labels and data.** The KPI cards, breakdown, surface bar and events table read
   only `execution_summary` + `executions`; the collapsible panel keeps `tools`, `relations`, `coverage`,
   `truncation`, `sessions`, `index_runs`. Nothing is re-labelled to look like it describes executions.

3. **Two different totals are labelled differently.** The Execution Events card shows
   `totals.execution_records` (whole window); the events table shows the capped `executions` rows and says so
   ("latest 200"). Filter chip counts are counts of the loaded rows.

4. **Delta chip from one comparison request, not from a wider fold.** The report carries one window, so the page
   requests `comparisonWindow(windowId)` (`1d→2d`, `7d→14d`, `30d→60d`) once per window selection. That response
   describes the doubled window, so the previous period is the difference the composition computes:
   `previous = cmp − cur`, then `delta = deltaPercent(cur, previous)`. No refetch per poll, no server field for a
   previous window. `—` when the comparison is missing, non-finite, negative or the previous count is 0.

5. **Countdown is derived, never invented.** `createTelemetryPoll` emits `nextRefreshAt` (`now() + intervalMs`)
   with every settled state; the page ticks one 1 s clock and renders `Refreshes in Ns`, floored at 0.

6. **Wide container owned by the page.** `telemetry.jsx` renders
   `mx-auto w-full max-w-[100rem] px-4 sm:px-6`, and `main.jsx` stops wrapping the telemetry view in
   `dashboard-frame`. Other views keep the 6xl frame.

7. **Every per-day figure covers N + 1 dates.** A `7d` window starts on `windowStartDate(7, now)` and includes
   today, so it spans eight UTC calendar dates; `calendarDays(days, now)` returns exactly those, the sparkline
   draws one column per date, and the Active Days denominator is that length (rendered `6 / 8 days` for the
   7-day preset). Showing `days` columns would drop the window's first day and make the bars sum to less than the
   Execution Events card.

8. **One component per section, props only.** New files under `webui/src/pages/telemetry/components/`:
   `KpiCards.jsx`, `SurfaceDistribution.jsx`, `BreakdownTable.jsx`, `EventsTable.jsx`, `DetailPanels.jsx`.
   `Snapshot.jsx` becomes the composer. Every derivation lives in `helper.ts` as a pure export so
   `node --test` can pin it without a DOM:

   ```ts
   comparisonWindow(windowId) -> '2d' | '14d' | '60d'
   calendarDays(days, now) -> string[]                  // ascending YYYY-MM-DD, ends today (UTC)
   activeDays(summary, days, now) -> {date, calls, statuses}[]   // one entry per calendar day, zeros filled
   deltaPercent(current, previous) -> number | null
   relativeTo(timestamp, now) -> 'just now' | 'Nm ago' | 'Nh ago' | 'Nd ago'
   surfaceOf(function) -> string                        // before the first '.', else 'other'
   statusClass(status) -> 'ok' | 'not_found' | 'error' | 'other'
   successRate(statuses) -> number | null               // ok / all statuses
   functionRows(summary) -> {function, surface, calls, ok, notFound, error, p50, p95, max}[]
   sortFunctionRows(rows, key, direction) -> rows
   eventCounts(executions) -> {all, problems, mcp, webui, cli}
   filterExecutions(executions, filter, needle) -> rows  // problems = status !== 'ok'
   ```

9. **Sorting and filtering are client-side.** One window's data is already in the payload; adding query
   parameters would change the endpoint contract for a page-only convenience.

10. **CSS bars, no dependency.** The stacked surface bar and the per-day sparkline are flex children with
   `width` percentages and the theme's `accent`/`warning`/`danger` tokens, each with an `aria-label` summary and
   the numbers also in visible text.

11. **Interaction semantics.** Sortable headers are `button`s inside `th` carrying `aria-sort` on the
    `th`; filter chips are `button aria-pressed`; the row inspector is a `button aria-expanded` that reveals a
    second row with `args`, `exit_code`, `error_code`, `exit_message` (all rendered as text).

12. **Named regions, because labels repeat.** The KPI card label and the events section heading both say
    'Execution Events', and the breakdown table repeats every function name the events table shows. Every
    section is therefore a `<section aria-labelledby>` with a stable accessible name ('Surface Distribution',
    'Execution Breakdown', 'Execution Events'), and the e2e locators are scoped by region — an unscoped
    `getByRole('heading'|'cell', …)` would resolve to two elements and fail Playwright strict mode.

## Phases

### phase_0: report contract and page helpers

Deliverable: `report.execution_summary` with pinned ordering and Rust tests, plus the complete `helper.ts` API
with unit tests (including `nextRefreshAt`), plus the `TELEMETRY.md` execution-summary paragraph. Barrier: six
component tasks in phase_1 consume these two contracts; a late shape change would be paid six times.

### phase_1: page sections

Deliverable: the page composed of the six design sections in the wide container, with the recording-off banner,
status line and poll unchanged. Barrier: e2e assertions and `WEBUI.md` describe the rendered page, so they can
only be written once the sections exist and the bundle builds.

### phase_2: browser evidence and docs

Deliverable: `webui/e2e/dashboard.spec.js` asserting the redesigned page (and the hostile-text test still green),
`WEBUI.md`'s page bullet rewritten to match the shipped behaviour, and one closing gate that runs the full check
set once and records the counts. Barrier: the plan ends here; nothing downstream consumes it.
