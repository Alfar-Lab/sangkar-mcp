# Risks and decisions

## Risks

| Risk | Mitigation / proof |
|---|---|
| Wrong DB modified by live migration or post-failure metadata | Classify before any writer, with safety proof before lock and under lock. Test DB/sidecar/owner bytes on refusal and injected repair failure. |
| Symlink, junction, hard link, or unresolved file identity | Reject path indirection and nonexclusive/unknown filesystem proof. Compare physical identifiers where needed, not just strings. Sangkar's lock coordinates Sangkar writers; hostile concurrent filesystem replacement is not part of this feature. |
| Stale prior owner, unknown metadata or newer DB | Fail closed on write; existing reads unchanged. Use a different private data dir instead of deleting user's DB. |
| Listing parse or Git command failure drops healthy watchers | NUL parsing, verify candidates and retain only still-eligible known targets on transient failure. Test spaces and copied marker, successful removal, and failure isolation. |
| CLI/daemon contention or leaked queue slot | Single daemon gate, existing per-DB lock, cancellation tied to watcher lifecycle, and deterministic blocked-child/spawn-failure tests. |
| Feature edits wake primary via shared Git admin data | Compare per-checkout signatures only; integration test requires unchanged primary generation and spawn count. |
| Old DB visible mid-repair or replace blocked on Windows | Reuse stage sealing and atomic replacement. Refuse on rename failure without deleting original. Require native Windows test before release. |
| Lower-priority bootstrap delayed during sustained registered refresh | Explicit v1 trade-off: no preemption and no guaranteed latency under continuous higher-priority work. Revisit only with evidence of real starvation. |

## Open questions

- None blocking the plan. Native Windows execution is a release verification item, not a prerequisite for authoring the plan. No compatibility claim for Git versions that lack the NUL listing option: daemon discovery degrades without disturbing normal registered watching; manual CLI stays available.
- Simpler operator fallback: keep per-worktree manual CLI index when daemon is unavailable. No shared graph, new registry entry, config flag, or WebUI controls needed.
