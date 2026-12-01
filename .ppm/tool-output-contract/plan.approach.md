# Approach

## Current state

- `rust/crates/sangkar-cli/src/route.rs` adds `root_mismatch` after the handler computes totals; MCP guards the stored root in `mcp.rs` while CLI does not apply that same guard. A moved temporary repo reproduced stale `eq` in MCP and false-fresh scoped search/trace in CLI.
- `rust/crates/sangkar-cli/src/dispatch.rs` prints a raw line for cold status and leaves successful index stdout empty; `mcp.rs` exits on absent graph before invoking index. `rust/crates/sangkar-tools/src/index/handler.rs` already normalizes worker events but depends on `ToolContext`.
- Handlers in `rust/crates/sangkar-tools/src/` duplicate payload and envelope facts; `rust/crates/sangkar-core/src/instructions.rs` provides static routing tips also added to every envelope. Existing `rust/crates/sangkar-cli/tests/goldens.rs` replays isolated live fixtures and normalizes generation only where already controlled.

## Design

- Keep JSON/TOON semantics and MCP protocol framing. Make the shared root guard authoritative without adding I/O to tools. Recheck the total relation from final freshness/coverage/truncation, preserving lower bounds.
- For index, reuse worker report normalization and inject an optional prior generation snapshot; do not make a fake graph reader. Route cold MCP only for index after repo resolution, never on refused DB. CLI JSON retains worker exit behavior and gate; non-JSON remains unchanged. Success includes `payload.outcome: published|nothing_to_do`; errors retain `error.code`, including `index_locked`, with retry info. Before graph publication `status --json` emits `bootstrapping` with exit 1; pre-dispatch refusals stay outside this guarantee.
- Optional controls only where no existing scoped path suffices: `status --detail diagnostics` / `detail:"diagnostics"` and `search --detail ranking` / `detail:"ranking"` (both default compact). Use existing trace unresolved filter, expand modes and pagination. Keep useful compact conditionals; no global verbosity flag.
- Public removals follow a documented cutover, not a quiet default change. In the compatible phase document preferred fields and preserve legacy fields except corrected false claims. At cutover, preserve ranked order, semantic counters and context-specific next actions; move static routing to embedded instructions. Make no changes to the database or graph computation.
- Index `coverage` at cutover is JSON/TOON `null` (not measured for the run), only for index tool/run envelopes. Keep concrete in-process graph `Coverage` and existing telemetry schema; use explicit tool-aware wire projection in the shared renderer to avoid global graph-model churn. Index has no pageable lists, so this shrinking projection never creates an oversized output. CLI non-JSON verb is unchanged.

## Phases

### phase_0: Correctness and machine-readable outcomes

Fix freshness and accepted CLI JSON outcomes; add graphless MCP index using the common report path. Establish the consumer migration notice and pass cross-surface regressions before editing public compact shapes.

### phase_1: Compact read-tool payloads

Implement six read-tool slices with explicit detail triggers and preserve meaning. Verify replayed CLI goldens (`OUT-108`), align handler assertions (`OUT-110`), and pin the two additive tools/list schema changes without rewriting the historical captures (`OUT-111`). Check that ambiguity counts reflect the rows actually returned after trimming (`OUT-112`). Run the integrated CLI/MCP and tool gate (`OUT-109`) before changing the common envelope projection.

### phase_2: Common envelope cutover and release verification

Omit static `next_tools` and deprecated `decisive` on both wire formats, finish normalized index accounting, update product guidance, and validate all contracts and fixture outputs. This phase completes code readiness, not authorization to release.
