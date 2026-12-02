## Risks
- Loopback still reachable from unrelated websites or DNS rebinding: exact HTTP Host and POST Origin checks, no CORS, bounded input, closed asset manifest, explicit index confirmation. Local trusted CLI processes remain within trust boundary; do not expose via reverse proxy.
- Re-index, root mismatch, duplicate basenames, and registry removal: use exact IDs and fresh repository validation; existing tool and store guards; reset stale client requests on selection and state transitions.
- Large repositories and log volume: page tree results, cap displayed events, default to a 7-day window, poll only active telemetry page, scope graph to one hop and normal budgets. Do not read an unbounded index into browser. If file parsing or indexing needs progress streaming, add it only after measurement.
- Legacy users lose offline export and standalone serve: document daemon replacement; preserve JSONL/files, configuration, health probe and status contract. Rollback via previous binary; no data migration.
- Optional assets could be omitted from release: explicit release feature, build fails on missing dist, browser tests use the bundled Rust binary, no Vite fallback in acceptance tests.

## Open questions
- None blocking. Poll cadence (5s), 7d default and symbol-centered graph are planning defaults; confirm during plan review.
