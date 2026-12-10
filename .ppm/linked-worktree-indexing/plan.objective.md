# Automatic linked-worktree indexing

## Objective

After `git worktree add`, a running Sangkar daemon prepares and maintains the new linked checkout’s own graph when a watched, registered checkout belongs to the same Git repository. No manual index, force, or additional registration in the normal case. A copied graph must not cause Sangkar to write to another checkout’s DB.

## Scope

- In: verified Git worktree discovery, one watcher per checkout, automatic first build or safe copied-graph repair, worker write preflight (including manual CLI index), bounded daemon scheduling, isolated regression tests, and operator/agent docs.
- Out: new SQLite schema or migration, CLI/MCP selector or payload changes, query-triggered writes, WebUI changes, new config keys, registry auto-enrollment, and deletion of graph data on watcher removal. Explicit MCP `index` remains a write operation with its existing routing; recovery of a wrong-owner DB is through the daemon or CLI `index`, not a read call.

## Sources

- Approved behavior: daemon-only automation for watched Git families, independent baselines/graphs, staged repair, and one concurrent daemon worker.
- [Current user contract](../../README.md), [indexing pipeline](../../docs/my-product/INDEXING-PIPELINE.md), [database and publication](../../docs/my-product/DATABASE.md), [tool selection](../../docs/my-product/TOOLS-SPEC.md), [repository invariants](../../.agents/prompts/rules.md).

## Done when

1. With an isolated daemon and a watched, registered primary checkout, add a linked checkout after startup. No edit or manual index is needed. CLI/MCP status targets the cold checkout (`bootstrapping` before publication); after publication its root matches, it is fresh, and the registry is unchanged.
2. Burst-edit only that checkout: its generation changes and the new source is visible. Primary generation and primary worker-spawn count do not change. Remove a pending checkout: it cannot spawn. Disabled/unregistered anchors leave no derived watcher unless another eligible anchor exists.
3. An independent same-family copy is rebuilt from an empty stage, not migrated or seeded. The original DB remains unchanged. Foreign, shared, unreadable, or unproven targets are refused, including with `--force`.
4. At most one real daemon worker is active and one request per checkout is pending. A ready registered refresh wins over a queued linked bootstrap without preemption. Cancellation, spawn failure, lock contention, and shutdown release the slot without leaking a child.
5. Final gate: from the repo root, `cd rust && cargo fmt --all -- --check && cargo test --locked -j 1 --workspace` (run sequentially in resource-bounded batches if needed). Run the focused worktree integration cases on Linux and native Windows before release; do not claim Windows verification from Linux.
