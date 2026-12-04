# Constraints and invariants

## Product contract

- **Seven tools, forever.** `status`, `summary`, `trace`, `search`, `impact`, `expand`, `index`. A new
  tool module or a registry row beyond the seven is a failed plan. New signal travels inside existing
  payloads, or behind an existing tool's `detail` argument.
- **The nine envelope fields stay intact**: `status`, `summary`, `read_status`, `coverage`, `totals`,
  `truncated`, `truncation_reason`, `next`, `next_tools`, `payload`. Nothing moves out of `payload`.
- **Absence stays honest.** A missing measurement is "not measured", never zero: `instability` is
  `None` when `ca + ce == 0`, and the payload omits the key rather than writing `null`.
- **`total_relation: "eq"` is a claim.** Adding a `<list>_total` is allowed; `emit()` alone may
  downgrade `eq` to `gte`, and no handler may set `eq` because of a new health list.

## Write path

- **Never publish a partial graph.** The health pass runs inside the caller's transaction in
  `finalize_generation`, before the generation row is inserted. A failure discards the whole stage.
- **One migration, one owner.** `rust/crates/sangkar-store/migrations/0000_init.sql` is immutable
  drizzle-kit output. New columns arrive as `migrations/raw/0004_*.sql`, added to `MIGRATIONS` in
  `rust/crates/sangkar-store/src/migrations.rs`, with `schema_version()`'s `const` assertion raised.
  Exactly one task (TASK-001) owns migrations; every other task must not touch that directory.
- **Forward only.** A newer database opened by an older build is refused with `schema_too_new`, never
  downgraded. Do not add a down-migration.

## Layering (enforced by `cargo test -p sangkar-boundary`)

- SQLite stays behind `sangkar-store`. `rusqlite` may not appear in `sangkar-index`, `sangkar-domain`,
  `sangkar-tools` or `sangkar-core`. The indexer writes through `sangkar_store` types, never through a
  raw driver it opened itself.
- Tools never name each other, and a tool module never names `crate::tools`.
- Shared machinery lives in `core`, `store` or `domain`. `core` gains no dependency.
- No `println!`/`print!`/`eprintln!` outside a test; diagnostics go through `sangkar_core::log`.

## Query path

- **No query built in a handler or a loop.** Prepared statements only, through `Conn::prepared` with a
  `&'static str` key; an `IN (…)` list keeps its existing arity ladder (see `read/edges.rs`).
- Every read goes through `ctx.reader` (`GraphReader`). A handler may not see a `Conn`.
- The statement cache is capped at 200; adding methods must not add unbounded key families.

## The oracle

- **`rust/tests/golden/**` is never edited.** `rust/tests/parity/README.md`: "What is never correct is
  editing a golden to match the port." New expected keys are declared in
  `rust/tests/golden/amendments.json` and applied by one shared function, mirroring the existing
  `rust/crates/sangkar-cli/tests/support/tools_list.rs` precedent.
- The amendment is applied **after** `byte_compare`'s round-trip gate, so the byte assertion still
  runs. Amending before that gate silently disables the strongest assertion in the bank.
- Every amendment entry asserts what it amends: a captured site that already carries the key fails
  loudly, so drift shows up as a failure and not as a silently moved oracle.
- `rust/tests/vectors/` is never edited either; `support/tools_list.rs` overlays the new `summary`
  `detail` property the same way it already overlays `status` and `search`.

## Sizing

- `instability` is **derived, never stored**. Two integers (`ca`, `ce`) are stored; the ratio is
  computed in Rust at read time so no float rounding is ever pinned into a database.
- Coupling degrees are computed over `('calls','imports','inherits','implements')` only. `contains`
  and `tested_by` are containment and a derived test relation, not dependencies; including them makes
  `instability` meaningless (measured: 1,645 nodes would read `I = 0` from containment alone).
- The cycle pass is **whole-graph on every publish**, including incremental runs. A local edit can
  create or destroy a cycle anywhere, so it cannot reuse the neighbourhood-scoped degree path.

## Verification environment

- Commands run from `rust/`. No test needs a network, a GPU, a daemon, or a logged-in git identity.
- Goldens replay against `$TMPDIR`-relative fixture roots. The `broken` fixture's `locked/` directory
  needs a non-root uid to be unreadable; under uid 0 that fixture is skipped out loud by the suite
  itself, which is expected and not a failure.
- Fixture databases under `rust/tests/parity/fixtures/*/.sangkar/graph.db` are **checked-in artifacts
  at schema_version 4**. Tasks must not edit them; the fixture DB is rebuilt by the suite. A task that
  needs a fixture graph re-indexes it into `target/`, never in place.
- The executor must not migrate, vacuum or write to `.sangkar/graph.db` at the repository root: it is
  this project's own live graph and reads it at schema_version 4 until a maintainer re-indexes.
