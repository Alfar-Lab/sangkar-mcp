# Objective

Ship Windows x86_64 as a first-class target of sangkar-mcp: the same binary, the same seven tools, the
same MCP surface, a working daemon and dashboard, a release asset built by the release workflow, and a
native PowerShell installer — so a Windows user stops being told to install the unmaintained TypeScript
build `sangkar-mcp@0.6.0-beta.1`.

Parity is full: CLI, MCP stdio, indexer, daemon (`start`/`stop`/`status`/`run`), WebUI, telemetry. Not
"compiles and indexes"; the singleton daemon invariants must hold on Windows too.

## Scope

**In**
- `rust/crates/**`: remove the three Windows compile blockers, replace the Linux-only pid-liveness probe,
  resolve the machine home on Windows, make the publish swap survive Windows sharing semantics, keep
  project identity stable under `canonicalize`, make test binaries portable or explicitly gated.
- `install.ps1` + `scripts/test-install.ps1`: verified install, PATH, logon-scheduled daemon, uninstall.
- `.github/workflows/release.yml`: a Windows build job, a single `SHA256SUMS` for both platforms, a
  publish job, three assets, a two-platform release body.
- `.github/workflows/ci.yml`: a `windows` job (build, clippy, tests, installer harness).
- Docs that today assert a single platform: `README.md`, `AGENTS.md`, `docs/maintainers.md`,
  `docs/my-product/TECH-SPEC.md` §15, `docs/my-product/RUST-MIGRATION.md`,
  `.agents/prompts/{run-build,project-layout,test-map,gaps-n-future-works}.md`,
  `.agents/skills/build-n-deploy/SKILL.md`, `agent/README.md`, `agent/install.sh`, `CHANGELOG.md`.
- Version identity for the release this docs set describes: `0.12.0-beta.1`.

**Out**
- macOS, arm64, 32-bit, musl. `install.sh` keeps refusing them, in one line; only the Windows path is
  added.
- A Windows Service (`sc.exe`). Autostart is a per-user Task Scheduler entry at logon.
- A Microsoft Store/`winget`/`scoop` manifest, an `.msi`, code signing, or an authenticated installer.
- Porting the POSIX-shell test stubs to cross-platform helpers. Tests that need `/bin/sh` semantics are
  gated `#![cfg(unix)]`; Windows coverage comes from the portable suites plus new Windows-specific tests.
- Running the goldens on Windows. Their fixtures embed `project.root = /tmp/sangkar-parity-capture/...`
  (`rust/crates/sangkar-cli/tests/goldens.rs:121-131`), so they stay a Linux gate.
- Tagging, pushing, or creating the GitHub Release. The plan ends at a green preflight plus a
  `workflow_dispatch` rehearsal; the tag is a separate approval.

## Sources

- [`docs/my-product/TECH-SPEC.md`](../../docs/my-product/TECH-SPEC.md) §15 "Adding a platform is deferred
  work" — the four-step list this plan executes.
- [`docs/maintainers.md`](../../docs/maintainers.md) §Distribution, §The installer.
- [`AGENTS.md`](../../AGENTS.md), [`.agents/prompts/rules.md`](../../.agents/prompts/rules.md),
  [`.agents/prompts/run-build.md`](../../.agents/prompts/run-build.md).
- [`.agents/skills/build-n-deploy/SKILL.md`](../../.agents/skills/build-n-deploy/SKILL.md) — the release
  procedure whose steps 5, 8 and 9 this plan changes.
- [`docs/my-product/DATABASE.md`](../../docs/my-product/DATABASE.md) — the publish protocol the Windows
  swap must still honour.

## Done when

1. The workspace compiles for a Windows target: `cargo check --workspace --all-targets --target
   x86_64-pc-windows-gnu` (local mingw proxy) is green, and the `windows-latest` CI job's
   `cargo clippy --workspace --all-targets -- -D warnings` plus `cargo test --workspace` are green.
2. The Windows singleton invariants are proven by tests that run on Windows: a live pid is reported live,
   a live lock is never reclaimed, `daemon start` observes its own child, `daemon stop` ends it through
   the stop request rather than a signal, and the machine home resolves to `%LOCALAPPDATA%\sangkar`.
3. `cargo test -p sangkar-cli --test goldens` still prints `60 compared (60 identical)` on Linux, and
   `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo fmt --all
   --check`, `npm --prefix webui test`, and `sh scripts/test-install.sh` are all green on this machine.
4. `workflow_dispatch` on the release workflow produces three artifacts whose names match the documented
   shape — `sangkar-<version>-x86_64-unknown-linux-gnu.tar.gz`, `sangkar-<version>-x86_64-pc-windows-msvc.zip`,
   and a `SHA256SUMS` with exactly one line per archive — and the Windows runner's installer harness
   (`pwsh -NoProfile -File scripts/test-install.ps1`) passes.
5. The Windows publish limit is documented where the publish protocol lives: a publish cannot land while a
   SQLite reader holds `graph.db`, so the swap fails loudly after its budget and the previous generation
   keeps serving — stated in `docs/my-product/DATABASE.md`, `.ppm/windows-support/plan.risk.md` and
   `.agents/prompts/gaps-n-future-works.md`.
6. No document still claims one platform. This check must be able to go red, so it is two statements and
   not one `||` chain:

   ```sh
   if grep -rn 'Only one platform is built\|exactly two assets\|macOS and Windows have no native build\|One target exists\|stay on the last TypeScript\|Requires Linux x64\|one target, two assets\|are not published: this Release is the only platform' \
        README.md AGENTS.md install.sh scripts docs .agents agent .github/workflows; then
     echo 'stale single-platform claim' >&2; exit 1
   fi
   ```

   and every remaining `x86_64-unknown-linux-gnu` mention is a Linux-specific command rather than a
   whole-platform claim.
