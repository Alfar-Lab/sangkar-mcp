# Test map

Which tests guard which change. Entry point: [`AGENTS.md`](../../AGENTS.md).

`cargo test --locked --workspace` measured on the current workspace: 1,054 passed, 0 failed, one ignored (the log
subprocess in `rust/crates/sangkar-core/tests/kernel.rs`). Integration tests live in `rust/crates/*/tests/`;
a unit test sits in the `#[cfg(test)]` module at the bottom of the module it covers, so a change to that
module moves its own test with it. The oracle is the committed goldens under `rust/tests/golden/`:
`scripts/parity/` captured them and cannot run now, because it imported the deleted TypeScript tree, and a
payload that moves on purpose moves its golden in the same commit.

| If you change… | These will tell you |
|---|---|
| module imports, the crate DAG, `rusqlite`'s location, a print macro outside a test, a tool naming another tool | `rust/crates/sangkar-boundary/tests/dag.rs`, with the rules in `rust/crates/sangkar-boundary/src/lib.rs` — each rule is proved against the real tree and against a synthetic break |
| the envelope, `emit()`, truncation, budgets, the `eq`→`gte` downgrade | `rust/crates/sangkar-core/tests/envelope_budget.rs`; the truncation point itself in `rust/crates/sangkar-core/src/budget.rs` |
| a cursor's bytes: key order, integer spelling, base64url padding, the page arithmetic, expiry | `rust/crates/sangkar-core/tests/cursor_interop.rs`, over the vectors in `rust/tests/vectors/cursor_vectors.json`; `rust/crates/sangkar-core/src/cursor.rs` |
| the error-code union, the one stderr line, the path and qn helpers | `rust/crates/sangkar-core/tests/kernel.rs`; `rust/crates/sangkar-core/src/log.rs` |
| config precedence, the tree `sangkar` autodetects, the machine registry, which tree a call selects | `rust/crates/sangkar-core/tests/config_registry.rs` |
| the instructions text shipped to an agent, and the `next_tools` table | `rust/crates/sangkar-core/tests/instructions.rs`, which pins `rust/crates/sangkar-core/assets/INSTRUCTIONS.md` byte for byte |
| the installation's settings file, one tree's settings file, its defaults and its clamp, the daemon's pid file | `rust/crates/sangkar-core/tests/settings_pidlock.rs`; `rust/crates/sangkar-core/src/pidlock.rs` |
| the process facts a telemetry record carries (`runtime_version()`, os, arch, git) | `rust/crates/sangkar-core/tests/runtime.rs` |
| schema, migrations, the ledger (`schema_version` 5), a v4 database migrating forward to the four health columns, and `schema_too_new` | `rust/crates/sangkar-store/tests/migrate.rs`; `rust/crates/sangkar-store/src/migrations.rs`, `rust/crates/sangkar-store/src/schema.rs` |
| connection PRAGMAs, the prepared-statement cache, `write.lock` | `rust/crates/sangkar-store/tests/db_lock.rs`; `rust/crates/sangkar-store/src/db.rs`, `rust/crates/sangkar-store/src/lock.rs` |
| publish: the stage, the seal, the rename, the discard path | `rust/crates/sangkar-store/tests/publish.rs`; `rust/crates/sangkar-store/src/publish.rs` |
| the reader surface, method by method, against the TypeScript reader's own answers | `rust/crates/sangkar-store/tests/reader_golden.rs`, over `rust/tests/golden/reader/` (one dump per fixture) |
| the aggregate reader, the four analytics queries, the pool, the `ToolContext` a handler is handed | `rust/crates/sangkar-store/tests/read_reader.rs`; the context in `rust/crates/sangkar-store/src/read/context.rs` |
| the row shapes `rust/crates/sangkar-store/src/read/nodes.rs`, `rust/crates/sangkar-store/src/read/edges.rs` and `rust/crates/sangkar-store/src/read/metrics.rs` return | `rust/crates/sangkar-store/tests/read_nodes_edges.rs` |
| what was skipped and why, which files cover a prefix, the per-language census | `rust/crates/sangkar-store/tests/read_coverage_files.rs` |
| the health read surface: the coupling columns on a metrics row, `instability()` as `None` when `ca + ce == 0`, the census, the cycle list and its size-then-qn order, the orphan candidates, and `scc_ids` | `rust/crates/sangkar-store/tests/read_health.rs` |
| resolution, neighbours, expansion | `rust/crates/sangkar-domain/tests/resolve_neighbors.rs` |
| coverage arithmetic and the risk score, including `CYCLE_MULTIPLIER` over an impacted cycle, `HUB_MULTIPLIER` over the widest `instability`, a fact set with neither, and the clamp at 1.0 | `rust/crates/sangkar-domain/tests/coverage_risk.rs` |
| the change set and the freshness verdict | `rust/crates/sangkar-domain/tests/diff_freshness.rs` |
| the unresolved taxonomy, its bucket order and the `material` predicate | `rust/crates/sangkar-domain/tests/unresolved.rs` |
| `status`'s trust answer: indexed, skipped with a reason, unknown, and the census | `rust/crates/sangkar-tools/tests/status.rs` |
| `summary`'s three scopes and the census that explains an unresolved total | `rust/crates/sangkar-tools/tests/summary.rs` |
| `trace`'s group order, ambiguity, near misses and page boundary | `rust/crates/sangkar-tools/tests/trace.rs` |
| `search`'s BM25 order and its slicing | `rust/crates/sangkar-tools/tests/search.rs` |
| `impact`'s digest, change set, risk and page | `rust/crates/sangkar-tools/tests/impact.rs` |
| `expand`'s three modes, including the SHA-256 check before `what: "source"` | `rust/crates/sangkar-tools/tests/expand.rs` |
| `index`: the child's exit status mapped onto an envelope, and the command coming from `AppConfig` | `rust/crates/sangkar-tools/tests/index.rs`; `rust/crates/sangkar-tools/src/index/manifest.rs` |
| the seven manifests as tools/list returns them — names, descriptions, argument schemas, order | `rust/crates/sangkar-cli/tests/mcp_surface.rs`, against the recorded session; the descriptor parser in `rust/crates/sangkar-cli/tests/args_render.rs` |
| the two intentional `detail` additions to the recorded `tools/list` (`status`, `search`) — the expected overlay both tests compare against | `rust/crates/sangkar-cli/tests/support/tools_list.rs`, used by `rust/crates/sangkar-cli/tests/mcp_surface.rs` and `rust/crates/sangkar-cli/tests/dispatch.rs`; the capture in `rust/tests/vectors/` stays unedited |
| the language table: every declared node type, probed against the grammar this binary loads | `rust/crates/sangkar-index/tests/lang.rs`; the rows in `rust/crates/sangkar-index/src/lang/registry.rs` |
| parsing, the stored error ranges, the parser pool's bound | `rust/crates/sangkar-index/tests/parse.rs`; `rust/crates/sangkar-index/src/parse.rs` |
| discovery: what is accepted, what is excluded, the reason for every skipped path | `rust/crates/sangkar-index/tests/discover.rs`; `rust/crates/sangkar-index/src/discover.rs` |
| declaration extraction: kinds, qns, `contains`, `is_test`, `signature`, `props`, `imports` | `rust/crates/sangkar-index/tests/extract_declare.rs` |
| site extraction: `calls` receivers, both inheritance kinds, `references`, sites with no name | `rust/crates/sangkar-index/tests/extract_sites.rs` |
| binding: the tier order, the edges it refuses, the ambiguity it keeps | `rust/crates/sangkar-index/tests/resolve.rs` |
| one file's rows, and every row a removal records | `rust/crates/sangkar-index/tests/persist_unit.rs` |
| the whole-graph derivations: degrees, `tested_by`, `tested_depth`, the FTS delta, the generation row, weighted layout, R-Tree viewport, and the health pass — `ca`/`ce`, `scc_id`, `in_cycle`, a three-member ring, a self-loop, containment that is not coupling, and a cycle only a later publish closes | `rust/crates/sangkar-index/tests/persist_finalize.rs` |
| the worker's process contract: four exit codes, an untouched stdout, `meta` rows on failure | `rust/crates/sangkar-index/tests/worker.rs` |
| the watch loop's timing, debounce and single-spawn rule | `rust/crates/sangkar-index/tests/watch.rs` |
| the graph the writer produces, against the TypeScript indexer's census of the same corpus | `rust/crates/sangkar-index/tests/census.rs`, over `rust/tests/golden/census/polyglot.ts.json` and `rust/tests/golden/census/broken.ts.json` |
| the telemetry record's bytes, the install id's rotation, the sink's failure path | `rust/crates/sangkar-telemetry/tests/record_sink.rs`; `rust/crates/sangkar-telemetry/src/record.rs` |
| the recorder: its flush triggers, the per-session `seq`, the consent gate | `rust/crates/sangkar-telemetry/tests/recorder.rs` |
| execution telemetry: config precedence, immediate CLI/MCP append, and argument-name privacy | `rust/crates/sangkar-core/tests/settings_pidlock.rs`; `rust/crates/sangkar-cli/tests/dispatch.rs`; `rust/crates/sangkar-cli/tests/mcp_surface.rs` |
| the report's arithmetic: mixed execution/v1 JSONL, time windows, counts, percentiles, ratios, torn lines | `rust/crates/sangkar-telemetry/tests/report.rs` |
| the dashboard: project isolation, automatic file pagination, fixed desktop panel sizing and scroll boundaries, whole-graph pagination and one-hop navigation, impact prefill, indexing confirmation, JSON/TOON switching without another tool call, live telemetry, and hostile text escaping | `webui/e2e/dashboard.spec.js` |
| the graph filter pipeline end to end: preset and chip clicks, hide-disconnected, the active-subgraph counters and summary, the filtered-empty notes, and a single projection request per generation | `webui/e2e/dashboard.spec.js` (the `graph:` tests) |
| the browser half of `SANGKAR_PASSWORD`: the dialog on first open, a wrong password refused with the dialog still up, the stored session surviving a reload, a corrupt entry returning the dialog, a token the server refuses sending the shell back to the dialog, and no password in any storage key | `webui/e2e/password.spec.js` (the `secured:` tests). It runs on the `secured` fixture, which logs in before mapping repo ids; the `daemon` fixture deletes an inherited `SANGKAR_PASSWORD`, so the dashboard suite stays unsecured |
| the WebUI loopback transport: the listener, the admission gate, the static dashboard and `/webui/api` routes | `rust/crates/sangkar-cli/src/webui/server.rs` lib tests; the loopback double in `rust/crates/sangkar-daemon/tests/integration.rs` |
| the WebUI's password mode: which `Host` values each mode accepts, the Bearer gate and its 401s, the login route's token minting and 250 ms refusal, the Host-derived Origin rule, a failed login not holding a slot, and no response echoing the password | `rust/crates/sangkar-cli/src/webui/server.rs` lib tests (`a_tunnel_host_is_accepted_only_with_a_valid_token`, `a_failed_login_does_not_hold_an_admission_slot`, `no_response_ever_contains_the_password`, and the rest of the auth matrix) |
| a session token's bytes and lifetime: the RFC 4231 vectors including the 131-byte key, expiry boundaries, tampering, malformed shapes, and constant-time password comparison | `rust/crates/sangkar-core/src/session.rs` lib tests |
| `SANGKAR_PASSWORD` itself: read once, empty means unset, and never printed by any `Debug` render | `rust/crates/sangkar-core/tests/config_registry.rs` (`the_webui_password_is_read_once_and_an_empty_value_is_unset`, `the_webui_password_never_reaches_a_debug_render`) |
| the daemon's pid lock, start, stop, status against real processes | `rust/crates/sangkar-daemon/tests/lifecycle.rs` |
| one reconcile pass: missing, unwatched, retuned, forgotten | `rust/crates/sangkar-daemon/src/reconcile.rs`; the registry walk end to end in `rust/crates/sangkar-daemon/tests/integration.rs` |
| the daemon's composition order, and the four `daemon` CLI answers | `rust/crates/sangkar-daemon/tests/integration.rs` |
| the `status` object an operator reads, and its nullability | `rust/crates/sangkar-daemon/src/types.rs` |
| the argument parser, both renderings of one envelope, and the dashboard payload in TOON | `rust/crates/sangkar-cli/tests/args_render.rs` (TOON decoded back to the same value, one-line JSON under `--json`, `exit_code_of`) |
| the process entry point: five verbs, else a tool name; the streams and the exit code | `rust/crates/sangkar-cli/tests/dispatch.rs`; the post-conditions in `rust/crates/sangkar-cli/src/route.rs` |
| the `repo` verb: add, remove, list, config | `rust/crates/sangkar-cli/tests/repo_cmd.rs` |
| the index gate: its five facts, the question, the refusal, `--yes` | `rust/crates/sangkar-cli/tests/index_gate.rs` |
| the store lifecycle: what the handle opened, the reopen after a publish, `schema_too_new` | `rust/crates/sangkar-cli/tests/store_refresh.rs` |
| an amendment to a golden: an `append` key landing last in its object, a `replace` site that must still hold its `from`, RFC 6901 pointers, the declared order, and `added_keys` | `rust/crates/sangkar-core/tests/golden_overlay.rs`; the mechanism in `rust/crates/sangkar-core/src/golden_overlay.rs` |
| any tool's answer on the three fixtures — key order, values, array order, `next`, exit code and machine index publication | `rust/crates/sangkar-cli/tests/goldens.rs`, which replays all 60 goldens in `rust/tests/golden/` against the binary cargo just built; the changes this build makes on purpose are declared per pointer in `rust/tests/golden/amendments.json`, applied after the round-trip gate |
| the MCP handshake, the framing, an in-band error, stdout discipline | `rust/crates/sangkar-cli/tests/mcp_surface.rs`, over `rust/tests/vectors/mcp_session.ndjson` and `rust/tests/vectors/mcp_session_ts_only.json`; the server itself in `rust/crates/sangkar-cli/src/mcp.rs` |
| WebUI project scoping, route validation, telemetry, tree and project graph paging, and tool responses | `rust/crates/sangkar-cli/tests/webui_api.rs`; unit tests in `rust/crates/sangkar-cli/src/webui/` |
| WebUI telemetry polling and schema-driven tool forms | `npm --prefix webui test`, covering `webui/tests/telemetry-poll.test.js` and `webui/tests/tool-form.test.js`; `npm --prefix webui run build` checks page wiring |
| session storage: the `sangkar.session` key, the two stored fields, the expiry boundary in Unix seconds, missing/corrupt/wrongly shaped values, and a storage that throws | `npm --prefix webui test`, covering `webui/tests/session.test.js` |
| the dashboard's edge-type filter and weighted layout: family mapping, presets, `subgraph()` extraction, the Barnes-Hut layout with its warm start and normalization, per-component packing, overlap relaxation, and label priority/hover forcing | `npm --prefix webui test`, covering `webui/tests/graph-subgraph.test.js`, `webui/tests/graph-layout.test.js` and `webui/tests/graph-label.test.js` |
| the shipped artifact: a binary that answers, indexes and serves with no interpreter on `PATH` | `rust/crates/sangkar-cli/tests/binary_smoke.rs` |
| the release installer and its systemd user service | `sh scripts/test-install.sh`, with a simulated user manager and a local release fixture |

The fixture repositories those parity rows replay are `rust/tests/parity/fixtures/polyglot`,
`rust/tests/parity/fixtures/broken` and `rust/tests/parity/fixtures/empty`; a new fixture is a capture, and
the capture harness is retired — see [`gaps-n-future-works.md`](gaps-n-future-works.md).

What this map does **not** cover — the four measured product gaps no suite catches — is in
[`gaps-n-future-works.md`](gaps-n-future-works.md).
