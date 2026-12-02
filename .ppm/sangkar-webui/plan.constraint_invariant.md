## Invariants
- Browser app data uses relative /webui/api paths exclusively; no browser access to SQLite, direct MCP transport, JSONL, remote APIs, fonts or CDNs.
- Loopback listener on 127.0.0.1 / ::1 / localhost (localhost resolves to a literal loopback address before bind); reject a nonmatching Host before routing; POST requires JSON and exact same-origin Origin; no CORS. Vite development proxies requests to a configured loopback Rust origin and rewrites Host/Origin only for its own matching local origin.
- Project selection resolves an exact opaque ID from the current registry; no path, basename, symlink alias or tool repo argument controls it. Re-resolve each request; use per-repo default storage as the daemon does, not its startup --data-dir override.
- Existing crate DAG and stdout rules hold; sangkar-cli composes daemon, tools and index. SQL stays in sangkar-store. No new migration; existing publish lock and atomic replacement stay authoritative. Tool result is original JSON envelope; render repository/telemetry strings as text.
- Respect telemetry consent, existing log schemas and privacy; no argument values in newly recorded tool telemetry. Do not export existing logs or load any real graph for verification.

## Verification environment
- Repo root unless noted. Use Rust 1.100.0 with rustfmt/clippy on PATH (if absent here: export PATH="$(echo ~/.rustup/toolchains/1.100.0-*/bin):$PATH"); Git 2.53.0; local Node v26.3.0/npm 11.16.0, CI Node 22.12+; curl and Google Chrome installed. npm registry resolves; no production network/service required at runtime.
- Rust tests use temporary homes, fixture worktrees and ephemeral ports. Browser suite provisions two temporary Git repositories, generates JSONL and indexes only those repos with the local binary; fixture runner shuts down its daemon and removes temp home. Default local Chrome path discovered from PATH, or CHROME_BIN; CI provisions Playwright Chromium using its lockfile version.
- Asset bundling is opt-in for plain Rust-only checks; shipping builds enable webui-assets and fail if frontend dist is missing. No generated frontend assets committed. Rust verification tasks use default Cargo target path.
