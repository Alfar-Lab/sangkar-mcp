## Current state
- sangkar-daemon/src/main.rs already starts and closes an injected ReportServer with the daemon lock. sangkar-daemon/src/cli.rs supplies the legacy fallback; CLI dispatch is the integration point.
- sangkar-cli/src/mcp.rs already has Surface::answer_for_repo with store identity/staleness and index bootstrap guards. Existing descriptors and parse_args define tool inputs.
- sangkar-telemetry/src/report.rs folds both JSONL formats. sangkar-store/src/read/{files,nodes}.rs already read graph rows. CI and release currently build with Cargo only.

## Design
- Mount static UI at / on daemon origin. Keep /healthz and daemon status.report fields. Build Vite output first for release, embed an allowlisted asset manifest in Cargo build.rs under webui-assets. No Node runtime. Backend-only development build returns 503 for / with build instructions, not legacy HTML after cutover.
- JSON routes: GET /webui/api/projects, /tools, /projects/:id/telemetry?since=7d, /projects/:id/tree?after=... or ?file=...&after=... ; POST /projects/:id/tools/:tool under the same prefix. Tool POST body is the argument object, with repo forbidden. API errors use {error:{code,message}}; once a tool runs, HTTP 200 carries its own envelope, including logical errors. Contract detail lives in phase 0 task packets and resulting WEBUI.md.
- Telemetry defaults to 7d, uses existing date-window parser, caps display event rows server-side, polls one request at a time every 5 seconds on the active page, cancels on switch and retains last success on transient failure.
- Tree loads path-ordered indexed files by page and symbols on demand. Graph reuses trace at depth 1 and has a keyboard-accessible edge list; no separate graph API or renderer dependency. Tools use descriptor-driven forms with explicit confirmation for index, no automatic write retry.

## Phases
### phase_0: Kontrak dan fondasi
Freeze URL/schema and common safety checks; verify Rust route dispatcher, shared tool invocation and Preact build before feature work.
### phase_1: Halaman dan data
Build project selector, telemetry, tree/graph, and tool console against the contract, then verify isolated fixtures before daemon cutover.
### phase_2: Cutover dan rilis
Connect verified UI to daemon lifecycle, remove old report surfaces, embed and ship assets, and run native plus real browser acceptance tests.
