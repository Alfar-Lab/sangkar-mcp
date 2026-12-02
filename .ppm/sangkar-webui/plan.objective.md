## Objective
Replace the legacy telemetry HTML with one local dashboard served by the Sangkar daemon. Pick any registered project; monitor telemetry without reloading, browse the actual index, and run Sangkar tools without leaving the browser.

## Scope
- In: Preact + Vite, Tailwind CSS, Lucide Icons; Telemetry and Sangkar pages; Rust-only /webui/api; all seven tools (status, search, summary, trace, impact, expand, index); bundled single-binary deployment.
- In: Remove standalone telemetry HTML export and serve commands. Keep existing JSONL, consent settings, and telemetry reports as data. Existing HTML files are not deleted from disk.
- Out: remote hosting/auth, project registration from browser, new database schema, editing sources, whole-repo graph export, background index queue.

## Sources
- User request and decisions: serve through daemon, remove old HTML, expose all seven tools.
- [Telemetry](../../docs/my-product/TELEMETRY.md), [tool contracts](../../docs/my-product/TOOLS-SPEC.md), [indexing](../../docs/my-product/INDEXING-PIPELINE.md), [crate boundaries](../../.agents/prompts/rules.md).

## Done when
- Daemon status returns its dashboard URL. Two registered repos with the same basename remain distinguishable and isolated. Telemetry updates in an open tab within one successful 5-second poll.
- Sangkar shows indexed files and nested symbols, renders a selected symbol’s one-hop graph, and runs all seven tools with existing semantics. Index requires confirmation; unknown projects cannot trigger any work.
- Legacy report commands are gone. Existing MCP/CLI tools, telemetry capture, and publish contracts pass regression tests. The frontend, Rust workspace, bundled daemon browser tests, and diff checks pass (see `TASK-030`).
