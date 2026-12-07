# Technical specification

**Sources compared throughout:** **CRG** = [tirth8205/code-review-graph](https://github.com/tirth8205/code-review-graph) — Python MCP graph server, 2.4.0, observed at commit `bbdda4b9e4b4` (branch `staging`). **CBM** = [DeusData/codebase-memory-mcp](https://github.com/DeusData/codebase-memory-mcp) — C/Go MCP graph server, `dev`, 164 grammars.

Implementation shape for the server described in `DESIGN.md`, `TOOLS-SPEC.md` and `DATABASE.md`.
Runtime: **one native Rust binary**, built from the nine-crate workspace under `rust/` (toolchain
1.100.0, edition 2024) and shipped as one GitHub Release asset — a tarball holding that binary —
installed by `install.sh` (§15). No Bun and no TypeScript: the server, the indexer, the daemon and the
report all run inside that binary.
SQLite arrives through `rusqlite` with the engine bundled, so the binary links no system
`libsqlite3`; `tree-sitter` and the eleven grammar crates are compiled in, so there is no WASM
grammar payload and indexing needs no `node_modules`. Strict module isolation holds at crate
granularity — one crate per layer, one directory per tool (§3).

**Status:** implemented. The binary answers the seven tools over stdio and over the CLI, runs the
indexer, the daemon and its WebUI dashboard (`WEBUI.md`), and is the artifact the release tarball carries and
`install.sh` installs. §1 records the probes the design was decided on; the port and its crate map are
`RUST-MIGRATION.md`.

---

## 1. Verified runtime baseline

Probed with `bun 1.4.4` (`bun` on `PATH`, `~/.bun/bin/bun`) on the TypeScript runtime this design was
decided on: the table is that era's record, and each row states a rule the shipped binary still has to
satisfy. The port is `RUST-MIGRATION.md`.

| Capability | Result | Consequence for this design |
|---|---|---|
| `bun:sqlite` → SQLite version | **3.53.4** | modern SQL: generated columns, `VACUUM INTO`, JSON1 |
| FTS5 compiled in | **yes** — `pragma_compile_options` contains `ENABLE_FTS5`, `bm25()` works | the `search` design is viable without any extension build |
| `json_extract` | yes | `node.props` JSON column works as designed |
| FTS5 external content + `'rebuild'` | yes | `node_fts` + `node_fts_state` per `DATABASE.md` §3.5 |
| `VACUUM INTO '<file>'` | yes | seeds the publish stage from the live DB in one statement |
| `db.transaction(fn)` | yes | per-file writes inside one transaction |
| `new Database(path, { readonly: true })` | yes | reader connections |
| URI filenames `file:…?immutable=1` | **no** — `SQLiteError: unable to open database file` | CRG's immutable-reader optimisation is unavailable; readers use `readonly` only |
| `bun build --compile` | yes | single-file distribution, but **104 MB** for a hello-world |
| `package.json#/imports` map | **enforced** — an unlisted specifier fails to resolve | the module boundary can be a resolver guarantee, not a convention |
| relative imports across module dirs | **resolve fine** — the map does not block `../other-tool/x` | still needs a static check (§4) |
| `new Bun.Transpiler().scan()` | yes — returns `{imports:[{kind,path}], exports}` without executing | dependency-free, AST-accurate boundary test |
| npm registry reachable | yes | deps installable |
| `@modelcontextprotocol/sdk` | 1.32.2 | official TS SDK |
| `@toon-format/toon` | 4.4.0, `encode`/`decode` round-trip the same value | the envelope's default rendering on both surfaces; `--json` keeps one-line JSON |
| `web-tree-sitter` / `tree-sitter-wasms` / `@vscode/tree-sitter-wasm` | 0.27.2 / 0.1.13 / 0.3.1 | parser options, §9 |
| `tree-sitter-language-pack` (CRG's parser source) | npm `latest` unresolvable — it is a **PyPI** package | CRG's exact parser stack cannot be reused; a WASM stack replaces it |

---

## 2. Repository layout

The tree below is the TypeScript layout the module rules were written against; the shipped workspace is
`rust/`, nine crates, and `RUST-MIGRATION.md` maps each module to the crate that now holds it. §3
states the rule in the form the code enforces today.

```
<name>/
├── package.json                # #/imports map = the module boundary
├── tsconfig.json               # strict; paths only for "#shared"
├── biome.json                  # style only, not the boundary
├── drizzle.config.ts           # drizzle-kit: dialect sqlite, schema + out paths (§5.4.4)
├── bin/
│   └── sangkar.ts            # single CLI entry: sangkar <tool|mcp|worker|index>
├── src/
│   ├── index.ts                # composition root: builds the server, registers tools
│   ├── shared/                 # LAYER 1 — kernel + engine (the ONLY cross-module import target)
│   │   ├── config.ts
│   │   ├── global-config.ts
│   │   ├── log.ts
│   │   ├── errors.ts
│   │   ├── envelope.ts
│   │   ├── budget.ts
│   │   ├── cursor.ts
│   │   ├── paths.ts
│   │   ├── store/
│   │   │   ├── db.ts           # open, pragmas, lock, stage/publish; owns the Drizzle handle
│   │   │   ├── schema.ts       # Drizzle table defs = typed source of truth (§5.4)
│   │   │   ├── migrate.ts      # one runner, one ledger, applies both SQL streams
│   │   │   ├── migrations/     # 0000_*.sql from drizzle-kit + raw/ for FTS5 objects
│   │   │   └── read/           # typed primitives: nodes, edges, metrics, coverage, files
│   │   └── domain/
│   │       ├── resolve.ts      # free text -> node | candidates
│   │       ├── neighbors.ts    # direction/depth expansion + grouping
│   │       ├── coverage.ts     # absence assembly
│   │       ├── risk.ts
│   │       └── diff.ts
│   ├── tools/                  # LAYER 2 — one directory per tool, private
│   │   ├── status/
│   │   │   ├── manifest.ts     # name, description, input schema
│   │   │   ├── handler.ts
│   │   │   └── handler.test.ts
│   │   ├── trace/
│   │   ├── summary/
│   │   ├── search/
│   │   ├── impact/
│   │   ├── expand/
│   │   └── index/
│   └── indexer/                # LAYER 3 — the writer; never imported by tools
│       ├── worker.ts           # entry for `bin/sangkar.ts worker`
│       ├── discover.ts
│       ├── lang/
│       │   ├── registry.ts     # extension -> language
│       │   ├── types.ts        # class/function/import/call node types per language
│       │   └── custom.ts       # .sangkar/languages.toml
│       ├── extract.ts
│       ├── resolver.ts
│       ├── publish.ts
│       └── watch.ts
└── tests/
    ├── boundary.test.ts        # the module-isolation guard
    ├── envelope.test.ts        # every tool returns the contract
    └── budget.test.ts          # emit() never exceeds the budget
```

---

## 3. The module system

Nine crates with a hard directional rule, asserted in code rather than left to convention:
`rust/crates/sangkar-boundary/src/lib.rs` holds the `DAG` table — for every crate, the `sangkar-*`
crates it may depend on — and `cargo test -p sangkar-boundary` fails when a manifest declares an edge
the table does not allow. "Module" below means one crate; a tool is one directory inside
`sangkar-tools`.

| Layer | May depend on | May **not** depend on | Why |
|---|---|---|---|
| `sangkar-core` (config, log, errors, envelope, budget, cursor, paths, runtime) | third-party only | every other `sangkar-*` crate | a kernel that depends on a caller is not a kernel; it would also create cycles |
| `sangkar-store` (pragmas, migrations, publish, lock, `read/*`) | `sangkar-core` | `sangkar-domain`, `sangkar-tools`, `sangkar-index`, `sangkar-telemetry`, `sangkar-daemon`, `sangkar-cli` | `rusqlite` is this crate's dependency alone, so no other crate can open a connection |
| `sangkar-domain` (resolve, neighbors, coverage, risk, diff) | `sangkar-core`, `sangkar-store` | `sangkar-tools`, `sangkar-index`, `sangkar-daemon`, `sangkar-cli` | shaping policy reads the graph and writes nothing |
| `sangkar-tools` (one directory per tool) | `sangkar-core`, `sangkar-store`, `sangkar-domain` | `sangkar-index`, `sangkar-daemon`, `sangkar-cli` | tools are private: no tool names another |
| `sangkar-index` (the writer) | `sangkar-core`, `sangkar-store`, `sangkar-domain` | `sangkar-tools`, `sangkar-daemon`, `sangkar-cli` | the writer must not depend on the reader; tools trigger it by **process**, never by import |
| `sangkar-telemetry` | `sangkar-core` | everything else | usage recording is an append to one file, not a second kernel |
| `sangkar-daemon` (watcher, report server) | `sangkar-core`, `sangkar-store`, `sangkar-index`, `sangkar-telemetry` | `sangkar-tools`, `sangkar-domain`, `sangkar-cli` | a daemon that named the cli could not outlive it |
| `sangkar-cli` (the `sangkar` binary, composition root) | every crate above | — | the composition root is the one crate that knows all modules |

The same crate also enforces two source rules the TypeScript tree enforced with tests: no module
prints to stdout outside the protocol, and `rusqlite` appears only in `sangkar-store`. §4.1 and §4.2
record the resolver map and the boundary test the same rules were first enforced with; the manifest
scan replaces both.

### 3.1 Why one module per tool

- **Blast radius.** A bug in `trace` cannot change `summary`'s ranking, because the only code they share is
  the kernel. The measured failure mode in CRG was the opposite: 30 tools sharing hand-tuned ceiling
  helpers, and the ceilings diverged three times on the same repo.
- **Reviewability.** Each module is ~150–400 lines: schema, policy, shaping. A reviewer reads one
  directory.
- **Deletability.** A tool with zero calls (the measured problem) is one `rm -rf` plus one line in the
  composition root — not an archaeology exercise.

### 3.2 The cost, stated honestly

Cross-tool sharing now has nowhere to go except the kernel crates — `sangkar-core`, `sangkar-store`,
`sangkar-domain` — which can rot into a god crate. §5 draws the line and §4.3 makes promotion a
deliberate, reviewable act.

---

## 4. Enforcement

Three mechanisms; the first two were verified on Bun 1.4.4, on the TypeScript tree, and the rules they
enforced are what `sangkar-boundary`'s manifest scan checks today (§3).

### 4.1 Resolver map — the boundary for `#` specifiers

`package.json`:

```json
{
  "type": "module",
  "imports": {
    "#shared": "./src/shared/index.ts",
    "#shared/*": "./src/shared/*"
  }
}
```

Probed: `import … from "#shared"` resolves; `import … from "#tools/alpha/mod"` fails with
`Cannot find module '#tools/alpha/mod'`. Anything not listed is **unresolvable**, so a tool cannot import
another tool even if it tries.

### 4.2 Boundary test — the boundary for relative paths

Relative imports bypass the map (probed: `../alpha/mod.ts` resolved fine), so one test closes it:

```ts
// tests/boundary.test.ts  (shape, not implementation)
for each file under src/:
  const { imports } = new Bun.Transpiler({ loader: "ts" }).scan(await file.text())
  assert every path matches the layer's allowed set:
    shared/*    -> not tools/, not indexer/
    tools/*     -> #shared only (plus ./ siblings inside the same tool)
    indexer/*   -> #shared only (plus ./ siblings)
  assert the specifier "drizzle-orm" may appear only under src/shared/store/**
```

No lint plugin, no extra dependency: `Bun.Transpiler.scan()` gives structured import paths without
executing anything (verified). A boundary violation fails CI in milliseconds.

### 4.3 Promotion rule — when code moves into `shared`

A helper may enter `shared` only if **all four** hold:

1. used by ≥2 modules, or by a module and the indexer;
2. carries **no tool policy** — no defaults, no ranking, no output shaping (§5.3);
3. has no knowledge of a specific tool's argument names;
4. has a unit test that does not import any tool.

Otherwise the code stays in the module and is duplicated deliberately. Duplication of 20 lines beats a
shared layer that knows what `trace` means.

---

## 5. `shared/` specification

### 5.1 Files and their exported surface

| File | Exports (shape only) | Contract |
|---|---|---|
| `config.ts` | `AppConfig` — dataDir, repoRoot, home, registry/config paths, daemon address, budgets, repoDefaults; `loadConfig()`, `withRepo()` | resolved **once** at process start; no module reads `process.env` directly |
| `global-config.ts` | `GlobalConfig`, `DEFAULT_GLOBAL_SETTINGS`, `readGlobalConfig()`, `ensureGlobalConfig()`, `repoDefaultsOf()` | `<home>/config.json`, the installation's defaults; created by the first run, defensive read, one warning per broken field |
| `log.ts` | `log.{debug,info,warn,error}` → **stderr** JSON lines | never writes stdout (§11) |
| `errors.ts` | `AppError` with a closed `code` union | every thrown error crosses the boundary as one of these (§11) |
| `envelope.ts` | `Envelope<T>`, `ok()`, `ambiguous()`, `notFound()`, `fail()`, `bootstrapping()` | the only way to build a response; guarantees the 9 fields from `TOOLS-SPEC.md` §1.1 |
| `budget.ts` | `emit(envelope, budgetTokens)` | ranking-aware truncation + `next` cursor; the single size chokepoint (`DESIGN.md` §7.1) |
| `cursor.ts` | `sign(payload)`, `verify(token, {tool, argsHash})` | HMAC, stateless, generation-bound (`DATABASE.md` §8) |
| `paths.ts` | `normalizeRel`, `prefixBounds(prefix)`, `qn(path, scope, name)` | the only place path→qn formatting lives |
| `store/db.ts` | `openReader()`, `openWriter()`, `stage()`, `seal()`, `publish()`, `acquireLock()` | the transaction/publish protocol of `DATABASE.md` §5; owns the `Drizzle` handle |
| `store/schema.ts` | Drizzle table definitions — the typed source of truth for modeled tables (§5.4) | types + migration generation; **never** imported by tools |
| `store/migrations/` | `drizzle-kit` output (`0000_*.sql`) + hand-written raw SQL (`raw/0001_fts.sql`) | applied by one runner, one ledger (§5.4.4) |
| `store/read/*` | `findByQn`, `findByName`, `neighbors(id, dir, kinds)`, `members(id)`, `metrics(id)`, `coverageOf(paths)`, `census()` | typed SQL via prepared Drizzle statements. **No ranking, no limits, no formatting** |
| `domain/resolve.ts` | `resolve(query, kinds) -> Hit \| Candidates \| None` | the ambiguity contract (`DESIGN.md` §8) lives here, once, for `trace`/`search`/`expand` |
| `domain/neighbors.ts` | `expand(seedIds, {direction, depth, kinds}) -> GroupedNeighbors` | BFS with per-hop index use; returns **grouped by edge+tier**, unbounded |
| `domain/coverage.ts` | `assemble(scope) -> {coverage, unresolved, relation}` | produces `eq` vs `gte` — the absence contract (`DESIGN.md` §6) |
| `domain/risk.ts` | `score(changed, impacted) -> {score, band, drivers[]}` | one formula, so `summary` and `impact` cannot disagree |
| `domain/diff.ts` | `changedSince(base) -> {files, removed}` | git + hash comparison (`DATABASE.md` §7) |
| `telemetry/` | record types + the three builders, `jsonl_sink`/`null_sink`, `create`, `read_records` + `aggregate` (Rust: `rust/crates/sangkar-telemetry/src/{record,sink,telemetry,report}.rs`); `renderHtml`/`runTelemetry` are retired | usage records, the JSONL sink, the aggregator — imports `#shared/*` only, so the root and the indexer can both write through it (`TELEMETRY.md`) |

### 5.2 What `shared` deliberately does **not** export

- no `limit`/`maxResults`/`detail_level` knobs (budgets are applied by `emit`)
- no per-tool constants (each tool owns its defaults, in its `manifest.ts`)
- no registration (that is the composition root)
- no HTTP/UI surface, at all

### 5.3 The policy line

> `shared` may decide **what is true**. A tool decides **what to show**.

Concretely: `domain/neighbors` returns every neighbour it found, grouped, with tiers.
`tools/trace` chooses depth default 2, drops `external` nodes when over budget, and orders groups
`calls → tested_by → inherits → imports`.

### 5.4 Drizzle ORM — confined to `shared/store/**`

**Versions probed on Bun 1.4.4:** `drizzle-orm@0.45.4`, `drizzle-kit@0.31.11`. All of the following were
run on this machine against a real `bun:sqlite` database.

#### 5.4.1 What was measured

| Probe | Result |
|---|---|
| `drizzle(new Database(...), { schema })` on `bun:sqlite` | works: insert, select, `innerJoin`, `where(and(...))` |
| `.prepare()` on a query builder | exists, returns a reusable prepared query |
| `db.transaction(cb)` | executes **immediately** (does not return a thunk) and returns the callback's value; a throw rolls back |
| `db.transaction(cb, { behavior: "immediate" })` | supported — maps 1:1 onto the `BEGIN IMMEDIATE` the publish path needs |
| FTS5 through Drizzle | not modeled — but raw `sqlite.query(… MATCH ?)` on the same connection works, `bm25()` included |
| `drizzle-kit generate` | emits `drizzle/0000_init.sql` with `--> statement-breakpoint` delimiters, plus a `meta/` snapshot dir used for diffing |
| `drizzle-orm/bun-sqlite/migrator` | exports `migrate` |
| `getTableConfig` | lives in `drizzle-orm/sqlite-core` (**not** the root export); returns `{columns, indexes, foreignKeys}` |
| import cost at startup | 9.7 ms (`drizzle-orm`) + 18.6 ms (`drizzle-orm/bun-sqlite`) |
| compiled binary size | **104 MB** — identical to the no-Drizzle baseline, i.e. Drizzle adds nothing measurable to `bun build --compile` |

#### 5.4.2 The performance result that becomes a hard rule

20 000 identical point reads against an indexed table on `bun:sqlite`:

| Path | Total | Per query | vs raw |
|---|---|---|---|
| raw prepared (`sqlite.query(sql).get()`) | 13.8 ms | 0.69 µs | 1× |
| Drizzle builder re-built per call (`db.select().from(t).where(…)`) | **854.1 ms** | 42.7 µs | **62×** |
| Drizzle `.prepare()` reused | 34.3 ms | 1.7 µs | 2.5× |

Rules that follow, non-negotiable:

1. **Never build a Drizzle query inside a loop, a request handler, or a BFS hop.** Building the query is
   25× the cost of the raw round trip.
2. **`.prepare()` and cache by query shape** in `store/db.ts`. Drizzle has no statement cache of its own
   whose eviction policy we control.
3. **The three hottest primitives may drop to raw `sqlite.query()`** on the same connection: `neighbors`
   (per hop), `metrics` (per hit), `coverageOf` (per call). Raw and Drizzle share one connection, so this is
   a local decision inside `store/read/**`, invisible to callers.
4. Budget for it: `trace` p95 < 40 ms assumes ~35 µs of query time per call, which the prepared path
   meets and the builder path does not at depth 2–4.

#### 5.4.3 What stays raw SQL, always

Drizzle models tables, columns, indexes and foreign keys. It does **not** model any of the following, and
pretending otherwise is how a schema drifts:

| Stays raw (`shared/store/migrations/raw/*.sql` + `sqlite.query`) | Why |
|---|---|
| `node_fts` (FTS5 virtual table) and its `MATCH` / `bm25()` queries | virtual tables are outside the model |
| `node_fts_state` mirror maintenance (`insert … select`, delta replay) | bulk SQL, no row-level type value |
| `VACUUM INTO`, `PRAGMA` set, `wal_checkpoint`, `quick_check`, `journal_mode` | not DDL/DML that types help with |
| `rename()` of the stage file, lock files, fs operations | not SQL at all |
| generated columns (if ever added) | keep the `local_name` plain column design of `DATABASE.md` §3.3 |

If a raw query returns rows, it must be typed at the boundary — `sqlite.query<Row, Params>()` — and the
row type declared next to it, so nothing untyped leaks past `store/read/**`.

#### 5.4.4 Migrations: two streams, one ledger

`schema.ts` is the typed source of truth for modeled tables; FTS5 and the mirror have no representation
there. That creates two SQL streams, and they must not produce two ledgers.

| Stream | Produced by | Applied by |
|---|---|---|
| modeled tables/indexes/FKs | `drizzle-kit generate` → `store/migrations/000N_*.sql` (committed) | **our runner** |
| FTS5, mirror, any other raw object | hand-written → `store/migrations/raw/000N_*.sql` (committed) | **our runner** |

Our runner (`store/migrate.ts`) keeps a single `schema_migration` ledger, applies both streams in order,
sets `meta.schema_version`, and honours `meta.rebuild_required` (`DATABASE.md` §10).

**Why not `drizzle-orm/bun-sqlite/migrator`:** it writes its own `__drizzle_migrations` ledger with its own
hash bookkeeping, giving two ledgers and no place for `rebuild_required` — a forward-only graph store needs
the rebuild flag more than it needs hash-based tracking. Use `migrate()` in **tests only**, to prove the
generated SQL applies cleanly to an empty database.

Two CI checks keep the streams honest:

1. **no drift** — `drizzle-kit generate` on a clean checkout must produce no diff (schema.ts and the
   committed migration agree).
2. **schema parity** — apply all migrations to an empty DB, then compare the live schema against
   `getTableConfig(schema)` (`drizzle-orm/sqlite-core`) for every table: columns, indexes, FKs. This is the
   check that catches a `schema.ts` edit that was never migrated.

#### 5.4.5 Type boundary

```
tools/*            -> domain types from shared        (never Drizzle types)
shared/domain/*    -> domain types                     (never Drizzle types)
shared/store/read  -> Drizzle row types ($inferSelect) internally, mapped to domain types on return
```

Drizzle types stop at `store/read/**`. Two reasons: tools must be unit-testable against a fake reader
(§6), and the ORM stays replaceable without touching seven modules. §4.2's boundary test enforces the
import half of this rule; the mapping half is a review rule with a single grep-able check — no
`$inferSelect` outside `src/shared/store/`.

#### 5.4.6 What Drizzle buys, stated narrowly

| Benefit | Consequence |
|---|---|
| column and row types generated from the schema | no hand-written row interfaces to drift from the DDL |
| `drizzle-kit generate` diffing | the `DATABASE.md` schema becomes an auditable SQL diff per change |
| `{ behavior: "immediate" }` | the publish transaction is the one the design requires, expressed declaratively |
| index/FK declarations in one place | `DATABASE.md` §4's index plan becomes `schema.ts`, reviewable in a PR |

Not adopted: the relational query API (`db.query.node.findMany({ with })`). It batches related rows behind
the caller's back, which is exactly the N+1-avoidance-as-hidden-magic that makes a BFS over `edges`
unpredictable. Explicit joins only.

---

## 6. Tool module anatomy

Every module exports the same three things, and the composition root is the only importer.

```ts
// src/tools/trace/manifest.ts   (shape, not implementation)
export const manifest = {
  name: "trace",
  description: "<the verbatim text from TOOLS-SPEC.md §3>",
} as const;

export const input = {
  query:     { type: "string", required: true  },
  direction: { type: "enum", values: ["all","in","out"], default: "all" },
  kinds:     { type: "array", items: { type: "enum", values: [...] } },
  depth:     { type: "integer", default: 2, min: 1, max: 4 },
  budget:    { type: "integer", default: 3200 },
  cursor:    { type: "string" },
};

// src/tools/trace/handler.ts
export async function handle(ctx: ToolContext, args: TraceArgs): Promise<Envelope<TracePayload>>;
```

`ToolContext` (built once by the root, passed to every handler):

| field | type | Why it is injected rather than imported |
|---|---|---|
| `reader` | `GraphReader` | lets every tool be unit-tested against a fake reader with no database |
| `cursor` | `{sign, verify}` | bound to this generation; tools never see the HMAC key |
| `log` | `Logger` scoped to the tool name | log lines are attributable without every call site naming itself |
| `now` | `() => Date` | makes staleness and cursor expiry testable |
| `config` | `AppConfig` | a tool must not read `process.env` |
| `dbSizeBytes` | `number \| null`, optional | the size recorded for the file this reader opened (the store fingerprint's `size`, taken before the handle was opened), never re-measured, so a handler cannot publish a size that belongs to a file this handle is not serving |

Rules for handlers:

1. **Return** an envelope; never throw. `throw` is reserved for genuine bugs and is caught by the root.
2. **Never** construct an envelope by hand — go through `envelope.ts`, so `read_status` and `coverage` can
   never be forgotten.
3. **Never** size-check manually — hand the payload to `emit()` with the requested budget.
4. **Never** open the database — the reader is injected.

---

## 7. Composition root

`src/index.ts` does exactly four things:

1. `loadConfig()`; resolve the repo root; open the reader; run the open-time guard
   (`DATABASE.md` §5: `root_mismatch` / `wrong_project_db` / `unsupported_filesystem` / `schema_too_new`).
2. Import the seven manifests explicitly and register all seven unconditionally — one surface, no
   per-client filtering — building the `ToolContext` every handler receives.
3. Select the repository for each call from the registry (or the pinned `--repo-root`) and serve it
   from the pooled reader; start no watcher — the daemon owns every watcher, one per registered repo.
4. Wire signal handlers to release the write lock and close the DB.

Explicit import list, no directory scanning: with seven tools, the registry is seven lines and the
dependency graph stays readable. (Directory scanning would also defeat §4.1, since every module would then
need to be resolvable.)

---

## 8. Processes and concurrency

```mermaid
flowchart LR
    A["agent (MCP client)"] -->|stdio| B["sangkar mcp<br/>thin server, one per session"]
    B -->|"read registry, read only"| S[("$SANGKAR_HOME/sangkar.json")]
    B -->|"readonly handle, one per selected repo"| DB[("repo/.sangkar/graph.db")]
    D["sangkar daemon run<br/>one per machine"] -->|"read per reconcile tick"| S
    D -->|"one watcher per registered repo"| C["sangkar worker<br/>one child per index run"]
    C -->|"stage -> seal -> rename"| DB
    C -->|"write.lock"| L[("repo/.sangkar/write.lock")]
    D -->|"loopback only"| P["WebUI dashboard:<br/>every registered repo"]
```

The daemon is a sidecar, not a server: it speaks no MCP, opens no graph, and holds only the pid file,
the registry, the watchers and the report listener. Every arrow into a `graph.db` above is either a
read-only handle held by a session or a publish by the one worker that ran for that tree.

| Decision | Choice | Reason |
|---|---|---|
| Indexing in-process? | **No** — spawned child (`bin/sangkar.ts worker`) | a WASM parser OOM or a panic kills the worker, not the MCP session. CBM ships a whole supervisor (restart caps, quarantine journal) for exactly this reason |
| Worker pool size | `min(cpus, 8)` parser threads inside the worker | CRG's default; matches the measured full-build time on the reference corpus |
| Server ↔ worker | stdin/stdout JSON lines, or exit code + stage file | the worker's only output contract is "did the stage publish" |
| Write lock | **create-exclusive file** (`wx`) containing PID + start time, mtime heartbeat | **Bun has no `flock`**; SQLite's own lock protects the DB, this only prevents duplicate work (CRG used `flock`; not available here) |
| Stale lock | PID dead, or heartbeat older than 60 s → reclaim and log | a killed worker must not wedge the repo |
| Readers during publish | their own handle keeps the previous generation | the `rename()` publish protocol (`DATABASE.md` §5) |
| Watcher | poll `git HEAD` + `git status --porcelain -uall` + the mtime and size of every parseable path that status names, on the repo's own `watch_interval` (default 2 s, clamped to 1000–300000 ms), debounce 500 ms | the status text names which paths differ, never how much, so the per-path stamp is what turns a second save to an already-dirty file into a change (2026-11-23: a 19-minute stall without it); a save to a dirty path therefore costs one spawn, while a bare `touch` of a clean one costs none; portable, no inotify/FSEvents dependency; `node:fs.watch` behaves differently across platforms |
| Cancellation | MCP `notifications/cancelled` → abort signal into the handler; the worker is killed on cancel | CRG checks cancellation at every `check_cancel` boundary |

---

## 9. Parser strategy

The single riskiest dependency. The shipped implementation compiles `tree-sitter` 0.27 and eleven
grammar crates into the binary — option C below: a grammar is code, there is no WASM payload, and
indexing needs no `node_modules`. CRG's stack (`tree-sitter-language-pack`, native `.so` per language)
is **PyPI-only** and cannot be reused here.

| Option | Version | Pros | Cons |
|---|---|---|---|
| A. `web-tree-sitter` + `tree-sitter-wasms` | 0.27.2 / 0.1.13 | pure WASM: no native build | ~2–3× slower than native; grammar set fixed by the bundle; a WASM payload in the artifact |
| B. `@vscode/tree-sitter-wasm` | 0.3.1 | maintained by VS Code, curated, versioned together | fewer languages than A |
| **C. the `tree-sitter` grammar crates, compiled in** — shipped | `tree-sitter` 0.27, grammars 0.23–0.25 | fastest; no runtime load and no payload beyond the binary | rebuild on every toolchain move; the grammar set is fixed at build time |
| D. regex/heuristic extractors | — | zero deps | recall collapse; rejected |

**Recommendation: C**, with the language layer still *data*: an extension map plus four node-type lists
per language (`class`, `function`, `import`, `call`) — the node-vs-edge decision stays a table lookup,
so adding a language is a data change, not a code change.

v1 language set (12): python, typescript, tsx, javascript, go, java, rust, c, cpp, csharp, php, ruby —
plus `.sangkar/languages.toml` for user additions (`GRAPH-MODEL.md` rules: built-ins win, capped count).

### 9.1 Parser spike acceptance criteria (before any tool code)

1. All 12 languages parse without `ERROR` nodes on the reference corpus — the CRG repository at commit
   `bbdda4b9e4b4`, 530 files (capture method: `TOOL-OUTPUTS.md`).
2. p50 ≤ 4 ms/file, p95 ≤ 25 ms/file on this machine.
3. The four-table representation reproduces ≥95 % of CRG's node counts per language on the same corpus
   (CRG is the oracle: 13 955 nodes / 130 044 edges measured).
4. Memory ceiling: peak RSS ≤ 1 GB while parsing the reference corpus with 8 workers.

If A fails (1)–(4), fall back to B, then to a 6-language v1.

---

## 10. Data flow

### 10.1 A tool call

```mermaid
sequenceDiagram
    participant C as MCP client
    participant R as root (index.ts)
    participant T as tools/trace
    participant S as shared
    participant D as SQLite (readonly)

    C->>R: tools/call trace {query, direction, budget}
    R->>R: parse args against manifest.input (no surface check)
    R->>T: handle(ctx, args)
    T->>S: resolve(query, kinds)
    S->>D: node(qn) / node(name,kind)
    S-->>T: Hit | Candidates | None
    alt ambiguous
        T->>S: ambiguous(candidates)
        S-->>C: envelope, status=ambiguous, no payload
    else hit
        T->>S: neighbors(id, direction, depth=2)
        S->>D: edge(dst_id,kind) x depth
        S-->>T: GroupedNeighbors (unbounded)
        T->>S: coverage.assemble(scope)
        S->>D: unresolved, not_indexed, file
        S-->>T: {coverage, relation}
        T->>S: emit(envelope, budget)   %% truncate by rank, mint cursor
        S-->>C: envelope + next cursor
    end
```

### 10.2 An index run

```mermaid
sequenceDiagram
    participant W as watcher / index tool
    participant P as index worker
    participant G as git + fs
    participant X as extractors (wasm)
    participant DB as graph.db

    W->>P: spawn worker (lock acquired)
    P->>G: HEAD, changed files, hashes
    P->>DB: stage = VACUUM INTO stage.db, or empty on force
    loop changed files
        P->>X: parse with language tables
        X-->>P: nodes + edges + unresolved
        P->>DB: delete file rows, insert replacements (one txn per file)
    end
    P->>DB: node_metrics, FTS delta, tombstones
    P->>DB: seal (checkpoint, journal=DELETE, sync=FULL, quick_check)
    P->>DB: rename stage -> live
    P-->>W: exit 0 + counts
```

---

## 11. Errors, logging, stdout discipline

MCP over stdio uses **stdout for the protocol**. Any stray `console.log` corrupts the session.

| Rule | Enforcement |
|---|---|
| stdout is protocol-only | `console.log` banned by lint rule; the SDK owns stdout; a smoke test asserts a clean `initialize`/`tools/list` round-trip |
| all logs to **stderr**, JSON lines | `shared/log.ts`, the only logger |
| handlers return, never throw | caught in the root and converted to `envelope.fail(code)` |
| error codes are a closed union | `errors.ts`; adding one is a visible diff |
| worker failures surface via exit code + a `meta.consecutive_failures` bump | `status.health` reports them (`DATABASE.md` §5) |

Error codes used so far (from `DATABASE.md` §5 and the tool specs): `wrong_project_db`,
`unsupported_filesystem`, `schema_too_new`, `cursor_invalid`, `cursor_expired`, `cursor_mismatch`,
`budget_too_large`, `bootstrapping`, `not_found`, `ambiguous`.

Usage telemetry is the second write path, and it is local-only: records go to
`<dataDir>/telemetry/YYYY-MM-DD.jsonl`, never to stdout and never to the network, and the whole path is
gated by the selected repository's `telemetry` setting, with the global config as fallback and
`SANGKAR_TELEMETRY=off` overriding both. A completed operation appends one record without a buffer;
write errors do not change the answer. The retired `sangkar telemetry` verb answered with one human line;
the dashboard's Telemetry page (`WEBUI.md`) now reads the same files. See [TELEMETRY.md](TELEMETRY.md) for schemas and privacy rules.

---

## 12. Testing strategy

| Level | What it proves | Cost |
|---|---|---|
| **boundary** (`tests/boundary.test.ts`) | no module import escapes §3 | ms, no DB |
| **unit per tool** | policy: defaults, grouping, ordering, ambiguity handling — against a fake `GraphReader` | fast, no DB |
| **contract** (`tests/envelope.test.ts`) | every tool returns all 9 envelope fields; `eq` only when coverage complete and no unresolved rows | fast |
| **budget** (`tests/budget.test.ts`) | property test: for random payload sizes and budgets, `emit()` output ≤ budget + 10 % and always carries `total_relation` | ms |
| **cursor** | tampered/expired/mismatched cursors are refused, and `expand` cannot cross a generation | ms |
| **schema parity** (`tests/schema-parity.test.ts`) | migrations applied to an empty DB match `getTableConfig(schema)` — columns, indexes, FKs — for every table; catches a `schema.ts` edit with no migration (§5.4.4) | ms |
| **statement cache** | the prepared-statement map stays bounded under 10 k distinct query shapes and its size is reported in `status.health` | ms |
| **integration** | real `bun:sqlite` DB built from the reference corpus (the CRG repository at commit `bbdda4b9e4b4`, 530 files) — the same fixture both parents were measured on | seconds |
| **absence** | for a symbol with zero callers *and* an unresolved call site, `trace` returns `gte` + the unresolved row; with coverage incomplete, `complete: false` | seconds |
| **regression vs oracle** | node/edge counts per language compared against CRG's measured numbers (`TOOL-OUTPUTS.md`) | one run |

The absence and regression tests are the two that matter: they are the contract the whole design exists to
protect, and the only ones with an external ground truth to compare against.

---

## 13. Tooling

```sh
# from the repository root
(cd rust && cargo build --release --locked -p sangkar-cli --target x86_64-unknown-linux-gnu)
strip rust/target/x86_64-unknown-linux-gnu/release/sangkar   # the workflow strips this output in place
(cd rust && cargo fmt --all --check)
(cd rust && cargo clippy --workspace --all-targets -- -D warnings)
(cd rust && cargo test --workspace)   # 1218 passed, 0 failed, 1 ignored, 77 suites
(cd rust && cargo test -p sangkar-cli --test goldens -- --nocapture)   # 60 compared (60 identical)
# the release asset, assembled the way the workflow does it
mkdir -p dist && tar -czf dist/sangkar-<version>-x86_64-unknown-linux-gnu.tar.gz \
  -C rust/target/x86_64-unknown-linux-gnu/release sangkar
tar -tzf dist/sangkar-<version>-x86_64-unknown-linux-gnu.tar.gz   # one entry: `sangkar`, archive root
sh -n install.sh                      # the installer parses, flags and all
```

- `rust/rust-toolchain.toml` pins the toolchain — channel 1.100.0 with `rustfmt` and `clippy`; `rust/Cargo.toml`
  pins `resolver = "3"` and `edition = "2024"`. `rust/Cargo.lock` is committed and every release build
  passes `--locked`.
- Formatting and lints are `rustfmt` and `clippy`, and neither is the boundary. **The boundary is §3,
  enforced by `sangkar-boundary`** — a rule that lives in review is not a rule.
- `rusqlite` is the only database dependency and lives in `sangkar-store` alone; `tree-sitter` and the
  grammar crates live in `sangkar-index` alone. Both are source rules the boundary crate checks.
- CI: `.github/workflows/ci.yml` runs `cargo fmt --check --all`, `cargo clippy --workspace --all-targets --
  -D warnings` and `cargo test --workspace` — the last includes the golden replay.
  `.github/workflows/release.yml` runs that release build on `ubuntu-22.04`, strips the output in place,
  asserts ELF, x86-64 and a highest `GLIBC_*` version at or below 2.35, and runs the same build for
  `x86_64-pc-windows-msvc` on `windows-2022` with a PE assertion in place of the ELF and glibc ones;
  `publish` then attaches exactly three assets to the Release: the Linux tarball holding the one binary,
  the Windows zip holding `sangkar.exe`, and one `SHA256SUMS` with a line for each archive. A tag build
  also asserts that `v<Cargo.toml version>` equals `$GITHUB_REF_NAME`; `workflow_dispatch` builds and
  uploads both archives as workflow artifacts without creating a Release. Nothing goes to a package
  registry.

## 14. Performance budgets

From `DATABASE.md` §9, restated as CI gates:

| Path | Target | Gate |
|---|---|---|
| `trace` p95 | < 40 ms | integration benchmark on the fixture |
| `search` p95 | < 60 ms | ditto |
| `summary(change)` p95 | < 120 ms | ditto, dominated by `git diff` |
| incremental publish (1 file) | < 300 ms | integration |
| full publish (530 files) | < 45 s | integration, informational |
| payload size | ≤ requested budget + 10 % | property test (this is the failure CRG had 3×) |

## 15. Distribution

Two native binaries, three release assets, two installers. Every size below was measured on
`x86_64-unknown-linux-gnu` with toolchain 1.100.0, by the command quoted beside it; no Windows size is
quoted because none was measured on a machine that builds the MSVC target.

| Piece | Path | Size, measured | Command |
|---|---|---|---|
| release binary, as cargo leaves it | `rust/target/x86_64-unknown-linux-gnu/release/sangkar` | 34,416,888 bytes (33M), 2026-11-25 | `ls -l` |
| that build, stripped locally | the same path after `strip` | 31,056,160 bytes (30M), 2026-11-25 | `strip` then `ls -l` |
| binary as shipped | `sangkar` at the archive root of `sangkar-<version>-x86_64-unknown-linux-gnu.tar.gz` | 30,879,400 bytes (29M), 2026-11-26 | `stat -c %s` on the extracted file from the `v0.7.0-beta.2` asset |

`.github/workflows/release.yml` strips its cargo build output in place, and `strip` is the only
difference between the first two rows: it drops 3,360,728 bytes of symbols and changes no behaviour.
The third row is the one a user downloads, and it is 176,760 bytes smaller than this machine's strip
because it is a different build of the same source — the workflow's links against glibc 2.35, this
machine's against 2.39, so their symbol tables differ. Gzip adds little over the binary: the
`v0.7.0-beta.2` tarball is 6,102,581 bytes.
`ldd` on the stripped binary lists `libc`, `libm`, `libgcc_s` and the dynamic loader, and nothing of
its own — no `libsqlite3`, no tree-sitter library: the SQLite engine and the eleven grammar crates are
inside the file.

**The release carries three assets, and nothing else.** A tag `v<version>` produces
`sangkar-<version>-x86_64-unknown-linux-gnu.tar.gz`, whose only member is the binary `sangkar` at the
archive root; `sangkar-<version>-x86_64-pc-windows-msvc.zip`, whose only member is `sangkar.exe` at the
archive root; and `SHA256SUMS`, two lines — the tarball first, the zip second — each
`<sha256>  <bare file name>` written from inside the directory holding both archives. The `publish`
job writes that file once and refuses a release whose file is not exactly two lines, because each build
job uploads an archive rather than a checksum and each installer matches the line whose name is its own.
The version in those names is `rust/Cargo.toml`'s `[workspace.package] version`, mirrored by
`rust/Cargo.lock` in its nine member entries — a lock that disagrees fails the `--locked` build — and
each binary reports the same value at runtime through `env!("CARGO_PKG_VERSION")`. There is no
`--version` flag: the version is in the asset name and in what the binary says about itself. A tag
build also asserts that `v<Cargo.toml version>` equals `$GITHUB_REF_NAME`; `workflow_dispatch` builds
both platform jobs and uploads their artifacts without creating a Release. Nothing is published to any
package registry.

**The installers are `install.sh` and `install.ps1`, and each is the only install path for its
binary.** Canonical URLs `https://raw.githubusercontent.com/Alfar-Lab/sangkar-mcp/main/install.sh` and
`https://raw.githubusercontent.com/Alfar-Lab/sangkar-mcp/main/install.ps1`. With no argument each reads
the newest release from `https://api.github.com/repos/Alfar-Lab/sangkar-mcp/releases?per_page=1`,
pre-releases included, because the newest release is the channel; then it downloads its own archive and
`SHA256SUMS` and verifies the archive against the matching line before it writes anything. `--version
V` and `-Version V` pin another release and strip a leading `v`. `install.sh` puts the binary in
`--bin-dir DIR` (default `$HOME/.local/bin`) and configures a systemd user unit unless `--no-service`;
`install.ps1` puts `sangkar.exe` in `-BinDir DIR` (default `%LOCALAPPDATA%\Programs\sangkar\bin`) and
registers a Task Scheduler task named `Sangkar` unless `-NoService`. The remaining switches are the
same on both: `--dry-run`/`-DryRun`, `--uninstall`/`-Uninstall`, and `-h|--help` for `install.sh`,
`-Help` for `install.ps1`. `install.sh` refuses any host that is not Linux x86_64 with glibc 2.35 or
newer; `install.ps1` refuses any host that is not Windows x86_64. Both refusals happen before the first
network call.

**npm distribution is retired as of this change.** There is no parent package, no per-platform package
and no launcher in the tree; the two archives on the Release, installed by `install.sh` and
`install.ps1`, are the whole distribution story. The last TypeScript build stays on the npm registry at
`sangkar-mcp@0.6.0-beta.1` and is unmaintained — readable, installable, and no longer the way anything
gets a binary.

**The glibc floor is 2.35, and the release image decides it.** The `linux-x64` job in
`.github/workflows/release.yml` builds on `ubuntu-22.04`, so the linker may not use a symbol version
newer than that image's glibc — 2.35, which is Debian 12, Ubuntu 22.04+ and Fedora 36+. The workflow
enforces the promise instead of assuming it: it reads the highest `GLIBC_x.y` symbol version out of the
shipped binary and fails the release when that is above 2.35. A build on a newer machine inherits that
machine's libc: this checkout builds `GLIBC_2.39`, and the workflow's own idiom is what says so:

```sh
objdump -T rust/target/x86_64-unknown-linux-gnu/release/sangkar | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1
```

That developer build runs here and on nothing older; only the workflow's build carries the 2.35
promise, and the promise belongs to the tarball alone. The Windows zip has no libc floor to declare:
what the `windows-x64` job asserts about its file is the PE image, not a symbol version.

**Two targets are published, and this table is the list.**

| Target | Built on | Asset | Installer | What runs after the install |
|---|---|---|---|---|
| `x86_64-unknown-linux-gnu` | `ubuntu-22.04`, `GLIBC_FLOOR: 2.35` | `sangkar-<version>-x86_64-unknown-linux-gnu.tar.gz`, one stripped `sangkar` at the archive root | `install.sh` | a systemd user unit, with `loginctl` lingering when the account allows it |
| `x86_64-pc-windows-msvc` | `windows-2022`, with the MSVC toolchain that image carries | `sangkar-<version>-x86_64-pc-windows-msvc.zip`, one `sangkar.exe` at the archive root | `install.ps1` | a Task Scheduler task named `Sangkar` (`schtasks /SC ONLOGON`) that runs `sangkar daemon run` as the user |

Each build job asserts the format it produced before it uploads anything: the Linux job reads the ELF
header and the highest glibc symbol version, the Windows job reads `MZ` at offset 0, `e_lfanew` at
`0x3C` pointing at `PE\0\0`, and machine `0x8664`. A file of the wrong format fails that job rather
than reaching a user.

macOS, arm64, 32-bit and musl stay unpublished: no archive exists for them and both installers refuse
them by name. The Windows build has limits, stated as facts rather than as intentions. It carries no
long-path manifest, so `MAX_PATH` applies. And `MoveFileEx` cannot replace a file another handle has
open without `FILE_SHARE_DELETE`, which SQLite's Windows VFS does not take, so a publish that meets a
reader waits out a bounded budget (`PUBLISH_RETRY_BUDGET_MS`, 5 000 ms, in `PUBLISH_RETRY_STEP_MS`,
200 ms, keyed on the raw OS codes 5 and 32) and then fails loudly with the previous generation still
serving — the protocol is `DATABASE.md` §5's, and what Windows adds is the wait before the refusal.
The end-to-end dashboard suite stays a Linux gate.

**The two former blockers are resolved, and the mechanisms are the record.** Liveness was `/proc/<pid>`
alone — `pidlock.rs` for `daemon.pid`, `lock.rs` for `write.lock` — so an owner on another kernel would
have read as stale. It is one probe now, `sangkar_core::platform::process_alive`: `/proc` on Linux,
`OpenProcess`/`GetExitCodeProcess` on Windows, and every ambiguous answer stays alive because a wrong
*dead* is the one that hands a lock to a second holder. The reader's stale-payload check needed the same
treatment: `sangkar_core::platform::file_identity` is `st_ino` on Unix and a handle query on Windows, and
`paths::{strip_verbatim, same_path, strip_repo_prefix}` exist because a Windows path may come back
verbatim (`\\?\C:\...`) and compare unequal to the plain path it names. The second blocker was the
unconditional unix API. `rust/crates/sangkar-cli/src/mcp.rs` installs the platform's termination
streams — `SIGINT` and `SIGTERM` on unix; ctrl-c, ctrl-break, `CTRL_CLOSE` and `CTRL_SHUTDOWN` on
Windows, four streams because a console hands the process events rather than signals, and a console
close with no listener used to be a kill. `rust/crates/sangkar-daemon/src/lifecycle.rs` creates the
detached child with `DETACHED_PROCESS` (`0x0000_0008`) on Windows instead of `CommandExt`, and where a
unix daemon is stopped with a signal, a Windows one is asked through the `daemon.stop` request file the
loop polls every 250 ms.

**Exit code 70 belongs to nothing.** It is `EX_SOFTWARE`, it was reserved for the launcher that is
now deleted, and no path in this binary emits it. The refusal it used to carry moved into the two
installers, which fail before a binary is written rather than after one fails to start.

## 16. Spikes, in order

| # | Spike | Passes when |
|---|---|---|
| S1 | ~~`bun:sqlite` FTS5 + JSON1 + VACUUM INTO~~ | **done in §1** — all available; URI/immutable is not |
| S2 | Parser: `web-tree-sitter` + `tree-sitter-wasms` on the 12 languages | §9.1 criteria 1–4 |
| S3 | Absence envelope end-to-end on the fixture | `eq`/`gte`/`not_indexed`/`stale` all reachable and asserted |
| S4 | Publish atomicity with a concurrent reader | a reader holding the old handle completes its query unchanged while a publish renames over it |
| S5 | Boundary enforcement in CI | a deliberate `../other-tool` import fails the build with a readable message |
| S6 | Drizzle prepared-statement discipline holds the latency budget | with `.prepare()` caching, `trace` p95 < 40 ms at depth 2–4 on the fixture; re-running the same benchmark with per-call builders must fail the gate, proving the rule is load-bearing |

S2 is the long pole and gates all extractor work; S3 gates `trace`, `summary` and `impact` together; S4
gates the watcher. Do them in that order — none of the seven tools should be written before S2 and S3 pass.

## 17. Open questions

These are the TypeScript design's open questions, kept because the answers have to outlive the runtime
they were asked on; `RUST-MIGRATION.md` records which ones the port settled and how.

1. **MCP SDK vs hand-rolled protocol.** `@modelcontextprotocol/sdk` 1.32.2 is TS-first and works on Bun;
   a hand-rolled stdio loop is ~200 lines and removes a dependency that historically breaks majors
   (`fastmcp<4` pinning in CRG). Recommend the SDK, with the tool registration isolated in the root so it
   can be swapped.
2. **Zod for schemas, or literal JSON Schema.** Zod gives TS types for free but doubles the dependency
   surface and produces schemas the model sees. The spec's args are simple (string/enum/int) — a literal
   JSON Schema plus one tiny validator may be leaner. Decide at S2.
3. **Prepared-statement cache key.** Drizzle has no statement cache whose eviction we control, and the
   measured gap between a re-built builder (42.7 µs) and a prepared query (1.7 µs) makes the cache
   load-bearing. Plan: a bounded map in `store/db.ts` keyed by `(sql, param-shape)`, LRU-capped, with a
   counter exposed in `status.health` so cache growth is observable rather than guessed at. S6 validates it.
4. **WASM module lifetime.** `web-tree-sitter` parsers are per-language objects; keeping 12 resident costs
   memory, recreating per file costs time. Measure at S2; likely a bounded LRU keyed by language.
5. **Worker protocol.** Full JSON-serialised file results, or write results to the stage DB inside the
   worker and return only counts? The latter is what CBM does and it keeps the child's memory bounded —
   but it means the worker owns the writer, so the server can never index in-process without violating §3.
