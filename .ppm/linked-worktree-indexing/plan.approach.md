# Implementation approach

## Current state

- [Git routing](../../rust/crates/sangkar-core/src/registry.rs) already proves a linked worktree’s admin directory, common directory and backlink. It does not enumerate sibling worktrees.
- [Daemon reconcile](../../rust/crates/sangkar-daemon/src/reconcile.rs) iterates registry roots every 5 seconds. [Watcher](../../rust/crates/sangkar-index/src/watch.rs) uses checkout-specific HEAD/status/stat signatures and a debounce window. First poll normally records a baseline only; each watcher can spawn independently.
- [Worker](../../rust/crates/sangkar-index/src/worker.rs) currently migrates live before staging and can record failure into live outside the lock. [Finalization](../../rust/crates/sangkar-index/src/persist/finalize.rs) preserves seeded `meta.project_root`. Normal indexing of a copied DB can therefore publish a new generation still labeled with another checkout’s root. [Route guard](../../rust/crates/sangkar-cli/src/route.rs) correctly refuses that graph when the recorded owner still exists.

## Design

### Worker authority

| State under target lock | Action |
|---|---|
| Absent at safe destination | Existing first-build path. |
| Owned (same canonical checkout) | Existing incremental/forced paths and migration guards. |
| Proven other live checkout in same Git family; target is a verified linked checkout; target DB is private and inside its own data dir | Full rebuild from empty stage, then atomic replacement. Never migrate or seed the live copy. |
| Foreign, shared/aliased, missing/unreadable owner, ambiguous path, newer mismatched schema | Refuse unchanged; point operator to a new private data dir. Read behavior for legacy/moved graphs is separate and unchanged. |

Precheck location before touching the lock; revalidate physical path and ownership under lock. Proof includes real path confinement for linked targets, rejection of symlink/reparse/aliased graph and auxiliary files, link count for regular files, and full filesystem identity where comparing paths; soft pool fingerprints are not sufficient. Keep owner probe non-mutating, including no SQLite sidecar creation. No guessing ownership from failure to read metadata. Keep failure-note write inside the lock and only for confirmed-owned DBs. Copy repair sets effective full build even without `--force`; no first-build/plan query may seed or consult that copy for graph diff.

### Discovery and policy

Use safe `Command` argv (no shell) for `git worktree list --porcelain -z`, once per Git common directory per reconcile. Ignore Git location env overrides. Accept only existing linked entries that independently validate to that common dir; skip bare, prunable, invalid, and missing entries. Keep existing valid derived targets through transient scan failure, but do not add unverified targets. Re-evaluate anchor eligibility and target existence independently of scan success. Dedup by canonical root; process explicit registrations first (including their opt-outs), derive watch defaults from an eligible anchor and then read the linked checkout’s overrides. Stable anchor choice: first eligible registered root in registry order. Existing registry view and persisted status stay registered-only; structured daemon logs diagnose derived watchers.

### Watch and dispatch

Wire bootstrap probe into first observations for verified linked targets (whether derived or explicitly registered), using the same worker inspection, not a second ownership policy. Schedule absent/repairable even with unchanged signature; already-owned graphs start the normal baseline. Recheck the probe before launch so manual publication wins. Use existing debounce and backoff, retain desire to bootstrap through temporary failure or lock contention; no retry worker for a known refused target. Refresh and bootstrap requests use a daemon-local gate, not an extra daemon timer. Filter canceled targets, coalesce one ticket/root, and hold the permit until the real child has exited/reaped. Registered refresh ranks above other work; FIFO among peers, no promise of bounded wait under continuous higher-priority load. At grant, re-observe that checkout’s signature before spawning and after success advance only to the covered key. Count real spawns, never queue admission. Do not change behavior of watchers outside the daemon gate.

## Phases

### phase_0: Worker ownership and repair

Land reusable Git/filesystem identity, read-only metadata probe, worker preflight and staged repair. Gate worker and manual CLI behavior before enabling any automatic builds.

### phase_1: Discovery and bounded daemon dispatch

Build discovery, watcher gate, and scheduler as separate pieces. Wire the production factory and reconciler only after their contracts exist. Gate deterministic priority/cancellation plus real daemon publication and edit isolation before handoff.

### phase_2: Contract documentation and release checks

Align public and embedded guidance, repository docs, and test map. Verify CLI/MCP coverage, crate boundaries, and format/workspace checks. No release action.
