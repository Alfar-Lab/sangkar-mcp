# Changelog

## [0.10.0-beta.1] — 2026-12-03

- Browse registered repositories in the daemon’s loopback dashboard. Explore files and symbols, navigate the project graph by mouse or keyboard, and inspect calls, containment, inheritance, and imports.
- Run tools from the dashboard, confirm reindexing, and switch an answer’s payload between JSON and TOON without running the tool again.
- **Breaking:** `sangkar telemetry` and its standalone HTML report are gone. Open the Telemetry page at the URL shown by `sangkar daemon status --json` to view executions and per-tool outcomes and latency. Older telemetry logs remain readable. See the [dashboard guide](docs/my-product/WEBUI.md).
- **Graph storage:** The index now stores a spatial layout for the dashboard. If the whole-project graph is empty after upgrading, run `sangkar index --mode full --force` in the repository to rebuild it.

## [0.9.0-beta.1] — 2026-12-01

- Telemetry now summarizes executions by tool: call counts, outcomes, and median and maximum latency.
- New records include numeric exit codes and fixed, privacy-safe exit messages. Older logs remain readable.
- HTML reports hide legacy metric panels when no matching records exist, instead of showing unmeasured zeros.

## [0.8.0-beta.1] — 2026-12-01

**Breaking CLI/MCP response changes.** Applies to both JSON and TOON. Tool names and the graph database schema are unchanged.

- **Envelope:** Removed `read_status.decisive` and `next_tools`. Use `read_status.stale` for freshness and `coverage.complete`, `coverage.unresolved_edges`, `totals.total_relation`, and `truncated` for completeness. Use the embedded instructions for tool routing.
- **Status:** Replaced `payload.unresolved.total` with `coverage.unresolved_edges`. `payload.project.db_path` moved to `payload.graph.db_path` under `detail: "diagnostics"`, which also includes database size, config source, path hashes, language details, unresolved buckets, and healthy daemon diagnostics. Without an index, `status --json` now returns `bootstrapping` and exits `1`; plain `status` still prints a message and exits `0`.
- **Search:** Default results omit raw `score` and `degree`. Request `detail: "ranking"` to include them. Ordering is unchanged.
- **Summary and impact:** Use `coverage.unresolved_edges` and `totals.unresolved_material` instead of duplicate payload counts. Area summaries replace `payload.dependents_total` with `payload.incoming_edges_total`, the sum of incoming edges, not a count of unique callers. Impact omits `drivers` when empty or low risk.
- **Trace and expand:** Trace uses canonical `node`, `totals`, and `coverage` fields; ambiguity counts reflect candidates shown after truncation. Expand omits `why` when it adds no information; a source drift response returns `content: null` and explains the reason in `read_status.stale_reason`.
- **Index:** `coverage` is always `null`; call `status` for graph coverage. Counts moved to `payload.files`: unknown counts are `null`, unmeasured `skipped` is absent, and a confirmed no-op reports `parsed: 0` and `failed: 0`. `sangkar index --json` prints the run envelope.
- **Correctness:** Stale results report `totals.total_relation: "gte"`, never an exact count.

See the [client migration guide](docs/my-product/TOOLS-SPEC.md#0-consumer-migration-compact-output-cutover) for field mappings. To roll back, reinstall `0.7.0-beta.4` using `sh install.sh --version 0.7.0-beta.4`. No database migration is needed.

[0.10.0-beta.1]: https://github.com/Alfar-Lab/sangkar-mcp/releases/tag/v0.10.0-beta.1
[0.9.0-beta.1]: https://github.com/Alfar-Lab/sangkar-mcp/releases/tag/v0.9.0-beta.1
[0.8.0-beta.1]: https://github.com/Alfar-Lab/sangkar-mcp/releases/tag/v0.8.0-beta.1
