# Risks

## Risks

- **Fold cost.** The new `functions[]` keeps one duration vector per function (the existing per-tool fold does the
  same over calls), and `days[]`/`surfaces[]` are small maps. A 30-day window with dense telemetry grows the fold
  linearly in executions, which the read already streams. Mitigation: one pass, no second file read, no per-record
  allocation beyond the existing accumulators; the existing "latest rows are capped without changing window
  aggregates" test guards that the cap did not move into the fold.
- **Delta window boundaries.** Subtracting a 2N window from an N window assumes additive counts and identical
  window ends; the comparison request lands milliseconds later, so the boundary can shift by that much, and a
  window with no previous traffic has no baseline. Mitigation: the chip is informational, `—` when the previous
  count is 0 or the comparison request fails, `title` states "vs previous N days"; a unit test pins
  `deltaPercent(x, 0) === null`.
- **Seven parallel component tasks against one helper contract.** Drift shows up as six broken imports. Mitigation:
  phase_0 fixes and tests every exported signature; `Snapshot.jsx` composition is a separate task that
  `pre_request`s all section tasks, so a mismatch fails one small job, not the phase.
- **Wide container overreach.** `max-w-[100rem]` on a 1440 px screen gives cards wider proportions than the
  reference. Mitigation: `grid-cols-1 sm:grid-cols-2 xl:grid-cols-4` for cards, a max width on the two tables'
  cells, and `overflow-x-auto` so narrow screens scroll instead of squeezing.
- **e2e flakiness and strict-mode collisions.** The suite allows 15 s for the first poll, the new page also
  awaits a comparison request, and the redesign repeats the text 'Execution Events' and every function name in
  more than one table — an unscoped locator then resolves to two elements and fails strict mode. Mitigation: named
  regions (`approach.md` 12) for every section, region-scoped locators in TASK-012, a test title containing
  `telemetry` so a grep selection includes it, request comparison filtered to `?since=` URLs, and `--workers=1`
  because each Playwright test boots its own daemon. No test asserts a timing-sensitive countdown value.
- **Rust surface ripple.** `ReportData` gains a field; no exhaustive struct literal exists outside `report.rs`
  (verified: `aggregate`, `aggregate_with`, `aggregate_with_executions` are the only constructors), and
  `sangkar-cli/tests/webui_api.rs` asserts only `report.totals.records`. Adding a serialized field is additive.
- **Doc drift.** `TELEMETRY.md` and `WEBUI.md` both describe this page, and `assets/` screenshots of the Telemetry
  page become stale. Mitigation: both doc edits are planned tasks; the screenshots are an open question.
- **Bounded machine.** Playwright plus a debug build plus the Vite build on a load-sensitive host can OOM or
  time out. Mitigation: the check gate and `-j 1`/`nice`/`ionice` rules in `plan.constraint_invariant.md`, and the
  e2e task reports a deferral instead of retrying blindly.

## Open questions

- **`assets/telemetry.png`.** `README.md:20` embeds it and the redesign invalidates it. Recapturing needs a daemon
  serving this repository plus a browser capture. Deliberately not in scope; recorded as an explicit follow-up
  task for a later plan, not as a silent omission. Non-blocking — answered by the user.
- **Delta refresh cadence.** The chip is computed once per window selection. If a rolling refresh is wanted, the
  comparison fetch moves into the poll and the request budget doubles. Non-blocking — answered by the user;
  this plan keeps one request per window.
- **Active Days denominator deviates from the mockup label.** The mockup reads `6 / 7d`; the server's `7d` window
  covers eight UTC dates, so the honest label is `6 / 8 days`. Decided in favour of the accurate count (the bars
  must sum to the Execution Events card). Non-blocking; revisit only if the label matters more than the number.
- **`Errors & Not Found` versus "not an error".** `TELEMETRY.md:28` says `other` statuses such as `bootstrapping`
  and `ambiguous` are not treated as errors. Decided: the chip groups every status other than `ok` (so
  `busy`/`nothing_to_do`/`bootstrapping`/`ambiguous` count as problems), while `statusClass` still renders them
  as `other` rather than `error`, and TASK-001 keeps that clause in the doc rewrite rather than contradicting it.
  Non-blocking; recorded so a reviewer can challenge it without re-planning.
- **`surface` for dotted non-surface names.** Decided as "prefix before the first dot, else `other`". A record
  whose function is `sangkar.status` would therefore group under `sangkar`. Non-blocking; nothing in the
  recorder writes that shape today (`webui.`, `mcp.`, `cli.` prefixes only).
