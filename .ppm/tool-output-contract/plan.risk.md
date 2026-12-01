# Risks

## Risks

- Parser break: removing old fields, or changing `coverage` to null for index, changes a published output. Announce the canonical readers first; cut over in an explicitly breaking release. Keep the correctness release independently shippable. Roll back the binary only if the cutover fails; neither change requires a graph migration.
- False certainty: overriding stale metadata, pruning unresolved rows, or mixing repo and path counts may hide critical evidence. Keep machine status, relation, truncation, canonical counts, and explicit reasons. Test absent, empty, incomplete, moved root and wrong root separately.
- Another run or noisy subprocess: route graphless index only after selecting a repo and validating args. Keep the gate on CLI, lock in worker, refuse wrong DB, and discard child stdout on machine paths. Test no-op, lock and failures without user registry or a real daemon.
- Pagination and golden drift: compact output may change how many items fit and cursor positions legitimately. Re-capture from real isolated CLI fixtures. Keep byte comparisons and fixture floors; review cursor, counts, evidence and all non-shape differences against expected semantics.
- App compatibility: telemetry keeps the existing internal coverage schema, but index must stop feeding run counts into graph-coverage telemetry. Preserve raw index execution accounting and exclude new detail fields from accidental telemetry leakage.

## Open questions

- Blocking before execution: executor must provide Rust/Cargo 1.100.0 on a local or CI runner; not on planning shell PATH.
- Non-blocking to implementation: release maintainer sets the exact cutover version and checks known consumers migrated. No version/tag/publish action in this plan.
