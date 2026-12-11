# Indexing pipeline: triggers, registration, and the per-repo policy file

**Scope:** who starts an index run, what a successful run does to the machine registry, and where a
repository's watch policy comes from. The stages are deliberately not restated here — `DESIGN.md` §10
owns the lifecycle and the publish protocol, `DATABASE.md` §5 owns the write path, and
`docs/research/INDEXING-PIPELINE.md` is the CRG/CBM comparison this design was drawn from.

---

## 1. Who triggers a run

Every way in ends in the same child, `sangkar worker` (`bin/sangkar.ts`). No tool handler indexes
in-process, and no process writes a graph except that child.

| Trigger | Started by | What it is |
|---|---|---|
| the per-repo watcher | `sangkar daemon run` | one watcher per registered, watchable repository, plus the linked checkouts derived from them (§5); it polls `git HEAD`, the porcelain status, and the mtime and size of every parseable path that status names, debounces, and spawns one `sangkar worker` per change |
| `sangkar index` | the operator | the first index, or a forced repair — works with no daemon running |
| `sangkar index --no-register` | the operator | the same run, with the registry left exactly as it was |
| `sangkar index --yes` | the operator | the same run, answering the confirmation in §1.1 without a prompt |
| the `index` tool | a `sangkar mcp` session | the repair path; the same child, spawned by the root that owns the process |

An MCP session never polls a tree. The daemon owns every watcher, which is what keeps a session's cost
per call independent of how many repositories are registered.

### 1.1 The verb confirms a guessed tree; the tool cannot

The tree is guessed by the walk in `shared/config.ts` (`detectTree`), so the `index` **verb** reports
the guess and, when it can, asks before spawning the worker. The `index` **tool** and the watcher never
ask: MCP has no terminal, and a watcher is spawned for a tree the registry already names.

| The tree was… | stdin is a terminal | otherwise |
|---|---|---|
| named by `--repo-root`, or `--yes` given | run | run |
| the working directory itself (`levels: 0`) | run | run |
| found above the working directory | print the chain and the resolution, then ask | registered **and** ≤ `MAX_AUTODETECT_LEVELS` (3) levels up: run; else refuse |

The refusal is `refused: … Nothing was indexed.` on stderr with exit 2, and it happens **before the
worker is spawned**, so a refused run creates no data dir, no database, and no registry entry — the
reason the order in `main()` matters. Enter, an unreadable answer and a stdin that closes are all a
no. `MAX_AUTODETECT_LEVELS` is a budget, not a rule: it exists because a `.sangkar` in `$HOME` makes
every directory below the home directory resolve to it, and `--yes` is how an operator says the deep
tree is the one they mean.

## 2. A successful run registers the repository

Registration is a convenience for the next call, so it is never allowed to fail the run that earned it.

- **What counts as success:** exit 0 (published) or exit 2 (nothing to do). Exit 1, exit 75 (another
  index holds the lock) and a rejected spawn do not register: a repository the next call cannot read is
  worse than one nobody added. Exit 2 is shared with the refusal in §1.1 — which returns before the
  worker and never reaches `registerIfAsked` — so the code alone does not say whether a run wrote.
- **The `index` verb** registers after the run, unless `--no-register` was given.
- **The `index` tool** registers after its envelope is mapped, when the `register` argument is on (it
  defaults to `true`; `--no-register` turns it off).
- **`worker` never registers.** It is spawned by a server for a tree the registry already names, and a
  watcher run must never resurrect a repository an operator removed.
- **A failed registration is one warning.** The write is logged as `index.register_failed` with the
  reason, and the run keeps the exit code and the envelope it already had. `registerRepo` swallows the
  IO error and answers `added: false`, so the caller checks that the returned registry contains the
  root instead of trusting the flag — "already registered" reports `added: false` too.
- **The write is atomic:** a temp file plus a `rename()` of `$SANGKAR_HOME/sangkar.json`, so the daemon
  reading that file sees the previous list or the new one, never a truncated registry.

## 3. Policy: the machine defaults and the per-repo override

Two files, one precedence. `<home>/config.json` (`shared/global-config.ts`) is the installation's
default and holds more than a repository can: the three repository keys below, the report server's
default address, and the two budgets. `<repo>/.sangkar/config.json` (`shared/repo-config.ts`) narrows
the three repository keys for one tree. A wider override wins: command-line flag, then environment
variable, then the machine file, then the built-in default.

### 3.0 The machine file: `<home>/config.json`

Written with every default by the first real run, hand-editable afterwards, and resolved from the file
whenever a process loads its configuration. The daemon's long-lived process reads it once at start, so
an edit retunes it on the next start rather than on the next reconcile tick — the per-repo file is the
one that is re-read every tick. The registry beside it, `sangkar.json`, is §2.

```json
{
  "watch": true,
  "watch_interval": 2000,
  "telemetry": true,
  "daemon": { "host": "127.0.0.1", "port": 7317 },
  "budgets": { "default_tokens": 1200, "max_tokens": 32000 }
}
```

`daemon.host` and `daemon.port` are what `daemon run` binds when `--host` /
`--port` are absent, so `daemon start` — which passes neither — agrees with the foreground run. The
loopback policy is `webui/server.rs`'s: a non-loopback host is refused before the socket binds. A
port must be an integer in 0..65535, where `0` asks the kernel for one. `budgets.default_tokens` is the
fallback for a call that sends none and is clamped to `max_tokens`, which is the ceiling above which a
call is refused `budget_too_large`. The file can lower that ceiling, never raise it: `budget.ts`'s
32000 is a hard limit, so a larger `max_tokens` is clamped to it.

An absent file is the fresh installation and is silent; an unreadable one, invalid JSON, or a field of
the wrong type is one warning naming the path and the field, with that field's built-in default
substituted. A missing key is not a warning: this file is written by hand, so a partial file is
expected. `watch_interval` is the exception on both sides of the two files: an out-of-band number is
clamped and a nonsensical one takes the default without a warning, because the interval is a
measurement rather than a consent.

### 3.1 Per-repo policy: `<repo>/.sangkar/config.json`

The daemon re-reads this file on every reconcile tick; CLI and MCP tool calls read it for the
selected repository. Each omitted key inherits the machine value from §3.0.

```json
{ "watch": true, "watch_interval": 2000, "telemetry": true }
```

| Field | Accepted | Otherwise |
|---|---|---|
| `watch` | a JSON boolean — `false` means the daemon reports the repo as `skipped` and holds no watcher for it | the machine value, one warning |
| `watch_interval` | an integer, clamped into **1000–300000 ms** | a non-integer, a zero, a negative or a wrong type takes the machine interval |
| `telemetry` | a JSON boolean — overrides the global recording default for this tree | the machine value, one warning |

Both ends of the interval are clamped rather than honoured: a number outside the band is a mistake in
the file, not a reason to stop watching. A missing file silently falls back to the machine values;
an unreadable or invalid file makes the same fallback with a warning. `SANGKAR_TELEMETRY=off`
disables recording even for trees with `telemetry: true`.

---

## 4. Index outcomes for consumers

The worker's exit codes are unchanged by the migration. Consumers classify a run by these codes:

| Exit | Outcome | Registers |
|---|---|---|
| `0` | worker published | yes, when registration is enabled |
| `2` | worker found nothing to do | yes, when registration is enabled |
| `75` | another indexer holds the lock | no |
| `1` | worker failure, spawn failure, or signal termination | no |
| other nonzero | raw worker exit, passed through unchanged | no |
| `2` (pre-dispatch) | usage error or tree-confirmation refusal from §1.1; the worker never starts | no |

- Worker `2` and pre-dispatch refusal `2` share a number. A consumer tells them apart by whether a worker
  ran: `index --json` reports the run's `payload.outcome` (`TOOLS-SPEC.md` §0.3).
- `index --json`: one envelope line on stdout, `payload.outcome` `published` or `nothing_to_do`, a structured
  `index_locked` error with `retry_after_ms` for exit `75`, and structured `internal` error envelopes for other
  failures. Pre-dispatch refusals stay outside that guarantee.
- `payload.files` counts follow `TOOLS-SPEC.md` §0.3: numbers when measured, `null` when unknown. `skipped` is absent
  until measured. A confirmed no-op reports `parsed: 0`, `failed: 0`. Top-level `coverage` becomes `null` on `index`
  answers at cutover (`TOOLS-SPEC.md` §8).
- The `index` tool is for an absent graph (`bootstrapping`) only, under MCP. It never bypasses an unreadable
  or wrong-tree database. A valid warm graph keeps the existing tool behaviour. See `TOOLS-SPEC.md` §0.1.
- Migration mapping and cutover procedure: `TOOLS-SPEC.md` §0 and `docs/maintainers.md`.

---

## 5. Linked worktrees: derived watchers, and the manual fallback

One repository can have several checkouts (`git worktree add`), and the daemon cannot watch a tree
nobody told it about. So a pass asks Git once per repository family — once per common Git directory,
at the first **watched, registered** checkout in registry order, whose interval becomes the family's
default — with `git worktree list --porcelain -z`, verifies every answer against disk
(`reconcile/worktrees.rs`), and adopts the checkouts that survive. Adoption is policy, not
membership: a derived checkout is watched with its own `<checkout>/.sangkar` and its own graph, and it
is never written to `sangkar.json`, never a row in the daemon's report and never an entry in
`<home>/daemon.state.json`. The set lives in the running process, so a checkout nobody registered
cannot outlive the daemon that adopted it.

- **The anchor is the registry's.** No watched, registered checkout in a family means no derived
  checkout from it, because a checkout that would not open anchors nothing. A registered
  `watch: false` is the explicit statement, so it wins over a listing that proposes the same tree.
- **The checkout keeps its own policy.** `<checkout>/.sangkar/config.json` is re-read every pass and
  still decides the interval (`watch_interval`, clamped as in §3.1) or opts the checkout out
  entirely (`watch: false`). What it does not say inherits the anchor's resolved interval, not the
  machine default: the operator registered a policy, and the family inherits it.
- **A failed listing is not an empty one.** `Err` says the question could not be answered, so the
  checkouts the last good answer justified stay watched for as long as each is still there and still
  says `watch: true`; `Ok(vec![])` is an answer, and it removes that family's derived watchers.

### 5.1 The first build, and the daemon's one slot

A derived checkout — and a registered one that is a linked checkout — is opened with the bootstrap
flag: its first observation may spawn a run with no change to wait for, because waiting for an edit
would leave a checkout that is only read unindexed indefinitely. The destination decides, through the
same classifier a manual run meets:

| The data dir holds… | The first observation does |
|---|---|
| nothing, or a private same-family copy that may be repaired | one run, immediately |
| a graph this checkout already owns | nothing; the ordinary change detector takes over |
| a graph it may not write (foreign, shared, linked, unsealed, newer schema) | one note on stderr, no run, re-probed later — a change noticed meanwhile cannot turn it into a refresh |

A manual run that published while the bootstrap was queued makes the queued run redundant, so the
spawn is dropped once the slot is granted rather than repeated. A failed first build retries like any
other failure, and exit `75` keeps the intent without counting as one.

Every watcher of one daemon — registered and derived — shares one worker slot: a refresh of a
registered tree goes first, then arrival order, with one ticket per checkout, so a second request for
a checkout already queued is declined and offered again on the next poll. The wait is cancelable, so
`sangkar daemon stop` never hangs on a queued job, and the slot is released only once the spawned
child has been killed and reaped. Nothing is preempted: a grant is valid until its child ends. The
queue belongs to the daemon, so `sangkar index` and the `index` tool do not queue behind it — they run
their own worker against the same per-checkout `write.lock`, which is what actually serialises two
writers.

### 5.2 The manual fallback

One command builds a checkout's graph with no daemon and no automation:

```sh
sangkar index --repo-root /work/app.feature --no-register
```

`--no-register` leaves `sangkar.json` exactly as it was, which is what a temporary checkout wants;
without it a successful run registers the tree and the daemon may then watch it in its own right. The
verb spawns the same `sangkar worker` the daemon spawns (`SANGKAR_WORKER_CMD` can point it at another
binary; the default is this executable's own `worker` mode), so the manual path meets the same
ownership checks as the automatic one — there is no second, looser writer.

### 5.3 Reads, and the wrong-owner database

Reads change nothing here: CLI and MCP reads never start a watcher and never index. On a checkout
whose graph does not exist yet, `sangkar status` answers the cold `bootstrapping` state without
creating that checkout's data dir, touching the registry or running a worker. Once a graph exists, an
explicit read is answered from that checkout's own graph only, never by falling back to another
checkout's. Naming a checkout is unchanged too: a registered path, a unique registered basename and
the path of a linked checkout of a registered repository still resolve, and derivation adds no new
way to name one — it decides which checkouts the daemon watches, not what a call may ask for. A
graph whose recorded `project_root` is a different checkout that still exists is refused
`wrong_project_db`, naming the owner; a recorded root that no longer exists is served with
`stale_reason: root_mismatch` and `gte` totals (`DATABASE.md` §3.1, §5).

A data dir belongs to the checkout whose canonical directory it is, and the writer says so before it
writes: the path precheck refuses a link or a reparse point on the way, a nested checkout, a path
through a Git administrative directory and, for a linked checkout, a data dir outside that checkout —
all before `create_dir_all` and before `write.lock` exists — and the identity probe classifies again
under the held lock, before `.gitignore`, migration, the diff or any failure metadata. The
classification is *missing*, *owned*, or *a same-family copy to repair* — a graph recorded for
another checkout of the same Git family that still exists, in a directory that is not that
checkout's own store and not a second name for it. A repair takes the graph over by rebuilding it:
every row is written from *this* checkout's tree into an empty stage, which is sealed and renamed
over the copy, so the copied live file is never migrated from, seeded from, mutated or deleted on
the way (`DATABASE.md` §5.1).

Everything else is refused as `wrong_project_db` and left untouched, `--force` included: a foreign
family, a store physically shared with its owner's data dir, a link, a reparse point or a hard link
where a plain file belongs, a graph with no recorded `project_root` or one that no longer resolves.
So the operator has two options, and neither is a deletion — let automation repair a private
same-family copy, or point `--data-dir` at a fresh private directory inside the checkout. Deleting
another checkout's database and sharing one graph between two checkouts are both worse than a cold
graph.
