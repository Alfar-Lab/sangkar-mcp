# Constraints and invariants

## Behaviour to preserve

- The telemetry record schema and its writers are untouched. This plan only reads and folds JSONL
  (`sangkar-telemetry/src/report.rs`), never `record.rs` or `execution.rs` fields.
- Window arithmetic stays the server's: `parse_since` floors `now - N days` to UTC midnight, so an `Nd`
  window covers N + 1 UTC calendar dates, starting on `windowStartDate(days, now)` and including today. Every
  per-day figure on the page iterates exactly those dates.
- `report.executions` and `report.index_runs` keep the WebUI cap (`DETAIL_LIMIT = 200`,
  `rust/crates/sangkar-cli/src/webui/telemetry.rs`). New aggregates are folded before the drain, so they describe
  the whole window; the events table is "latest 200 rows" and must not claim otherwise.
- `totals`, `tools`, `status_mix`, `error_mix`, `relations`, `coverage`, `truncation`, `sessions`, `index_runs`,
  `unresolved_trend` keep their current meaning (legacy *call* records) and their current values.
- Poll semantics: one request in flight, the next scheduled only after the previous settles, 5000 ms
  (`POLL_INTERVAL_MS`), abort on unmount/window change, a failed refresh keeps the last snapshot and marks it
  stale. A new field may be added to the emitted poll state; the scheduling rules may not change.
- Telemetry-supplied strings render as text only. No `innerHTML`/`dangerouslySetInnerHTML`, no `href`/`src` built
  from a record. `webui/e2e/dashboard.spec.js` ("escape: hostile telemetry text …") must stay green.
- Existing visible copy that tests or docs pin stays: "Loading telemetry…", "Retrying every 5 seconds.",
  the recording-off banner, and the "No telemetry records in this window." note.
- Accessibility floor: every interactive control is a real `button`/`input`/`summary`, focus-visible stays
  visible, `aria-pressed` / `aria-sort` / `aria-expanded` describe state, and each chart carries a text
  alternative (numbers in visible text plus an `aria-label` summary).
- Only the Telemetry view changes width. `dashboard-frame` (`max-w-6xl`) still wraps every other non-workspace
  view.

## Forbidden

- No new npm or Cargo dependency for charts, tables or date math.
- No live-database, registry or network mutation: verification reads temp directories and the isolated e2e
  fixture only. Do not run `sangkar index` against this repository with its real `.sangkar` data dir, and do not
  register repositories in the user's real `~/.config`/`sangkar.json` (the e2e fixture sets an isolated `HOME`
  under a temp dir and asserts it).
- No unrelated refactor of `pages/sangkar/**`, `components/**`, `lib/helper.ts`, or the `Table.jsx` consumers
  outside the telemetry page.
- Docs stay in sync with the change: `docs/my-product/TELEMETRY.md` (report field), `docs/my-product/WEBUI.md` (page behaviour) and `.agents/prompts/test-map.md` (the webui-unit row gains `webui/tests/telemetry-format.test.js`, because `rules.md` requires a test file added or re-scoped to travel with its map row). No other doc, README or asset is edited.
- Do not reformat untouched files: `cargo fmt --all --check` and a scoped `git diff --stat` are the check.

## Verification environment

- Rust: `export PATH="$HOME/.cargo/bin:$PATH"`; the workspace manifest is `rust/Cargo.toml`, so every command
  passes `--manifest-path rust/Cargo.toml` from the repository root. No database, no network, no release asset.
- Report tests use temp dirs and synthetic JSONL lines (`rust/crates/sangkar-telemetry/tests/report.rs` helpers
  `call_line`, `index_run_line`, `line_of`, `write_jsonl`). Execution lines are written by the same helper
  shape the existing `compact_execution_lines_are_read_…` test uses.
- WebUI unit tests: `npm --prefix webui test` (`node --test`, picks up every `webui/tests/*.test.js`). No DOM
  library is available, so the page helpers must be pure functions and are tested directly; components are
  covered by the Playwright suite and by `npm --prefix webui run build`.
- Playwright: `npm --prefix webui run build` then
  `cargo build --manifest-path rust/Cargo.toml -p sangkar-cli --features webui-assets` (the suite boots
  `rust/target/debug/sangkar`; `SANGKAR_BIN` overrides it). `webui/playwright.config.js` sets
  `fullyParallel: true, workers: 2` and each test boots its own daemon, so every e2e command passes
  `--workers=1` on this host. Playwright Chromium is installed under
  `~/.cache/ms-playwright`; `CHROME_BIN` overrides the browser. The fixture writes only into a temp `HOME` and
  temp repo roots.
- Machine hygiene (this host: 8 GB class, load-sensitive): before any cargo build/test or Playwright run,
  check `vmstat 1 2 && free -m`. Defer the run if CPU load (`100 - id`) ≥ 85%, `wa` ≥ 25%, any swap in/out, or
  available RAM < 1.5 GB. Run heavy jobs with `nice -n 10 ionice -c2 -n7` where available, force
  `-j 1`/`--maxWorkers=1`, never two heavy jobs at once, always with a timeout, and cap output with
  `tail`/`head`. A scoped `-p <crate>` test run is preferred over `--workspace`; the full workspace suite is not
  required by this plan.
- Formatting and lint gates for changed Rust crates: `cargo fmt --all --check` and
  `cargo clippy -p sangkar-telemetry -p sangkar-cli --all-targets -- -D warnings`. The webui has no linter;
  match the existing 2-space, single-quote, `.jsx` (preact, `class=`) style.
