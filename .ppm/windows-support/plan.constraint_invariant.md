# Constraints and invariants

Every task must respect these. They are copied from `AGENTS.md`, `.agents/prompts/rules.md` and the
release procedure; a task that cannot honour one stops and reports instead of working around it.

## Behaviour to preserve on Linux

- Linux x86_64 + glibc 2.35 stays byte-for-byte the platform it is: `install.sh`'s gate, the
  `ubuntu-22.04` runner, `GLIBC_FLOOR=2.35`, the tarball shape (one `sangkar` at the archive root) and
  the systemd user unit are unchanged except where a task says otherwise.
- The MCP stdout discipline: every log line goes to stderr through `sangkar_core::log`; `println!`,
  `print!`, `eprintln!` and `std::io::stdout` stay banned outside tests (`sangkar-boundary` scans for
  them).
- The crate DAG, `rusqlite` confined to `sangkar-store`, one composition root, tools never naming each
  other: `cargo test -p sangkar-boundary` must stay green after every task.
- The goldens are a contract. `rust/tests/golden/**` and `rust/tests/vectors/**` are never regenerated,
  and no assertion is weakened to make a Windows build pass. A test that encodes a POSIX assumption is
  gated, not deleted.
- `total_relation: "eq"` downgrade logic (`sangkar-core/src/budget.rs`), the publish order
  (stage → `seal` → rename → sidecar removal) and the stale-payload rule
  (`sangkar-cli/src/store_lifecycle.rs`) stay as designed; a Windows-specific path is additive.

## Windows correctness rules

- Machine state lives in `%LOCALAPPDATA%\sangkar` (pid, log, state, `sangkar.json`, `config.json`).
  Per-repository data stays `<repo>/.sangkar`. `SANGKAR_HOME` overrides both platforms unchanged.
- A lock is reclaimed only when its holder is provably gone. "Cannot prove dead" means alive — never the
  reverse. Two daemons per home and two concurrent indexers are the failure modes this rule exists for.
- Nothing relies on the `kill` utility, `/proc`, `/bin/*`, `sh`, `tar`, `uname` or `systemd` on Windows.
- Paths stored in the database stay `/`-separated (`sangkar-core/src/paths.rs`); a Windows-only path form
  never reaches the wire, the goldens, or a project id. A `\\?\` verbatim path is never persisted or
  printed.
- No new package enters `Cargo.lock`. The only new manifest edge is `windows-sys` (0.61.2, already in the
  lock as a transitive dependency) under `[target.'cfg(windows)'.dependencies]` of `sangkar-core`.
- Release assets keep their documented shape: `<sha256>  <name>` with a bare file name, archives carrying
  the executable at the root, and one `SHA256SUMS` shared by both platforms.

## Verification environment

- This machine: Linux x86_64, glibc 2.39, toolchain `1.100.0` pinned by `rust/rust-toolchain.toml`;
  `cargo` is at `~/.cargo/bin` and is **not** on the default `PATH` — every task exports
  `PATH="$HOME/.cargo/bin:$PATH"` first. Node/npm are at `~/.local/bin`.
- `x86_64-pc-windows-msvc` std is installed, but an MSVC linker does not exist here, so
  `cargo check --target x86_64-pc-windows-msvc` fails at `libsqlite3-sys`'s `cc-rs` step. Local Windows
  type-checking uses the mingw proxy target `x86_64-pc-windows-gnu` (toolchain installed under
  `~/.local`, no sudo) and is a proxy: it proves `cfg(windows)` code compiles, not that MSVC links.
- There is no `pwsh` on this machine. `install.ps1` and `scripts/test-install.ps1` are proven on the
  `windows-latest` CI job; locally only the file's own syntax can be reasoned about, and that limitation
  is reported rather than glossed over.
- No database migration, no network service and no registry write is needed for any verify step. Test
  homes are temporary directories; `scripts/test-install.sh` fakes `curl`, `systemctl`, `loginctl`,
  `uname` and `getconf`, and `scripts/test-install.ps1` must fake the same way.
- Forbidden: `git push`, `git tag`, editing `.ppm/*/tasks/*.json` by hand, `cargo fmt` on files a task does
  not own, regenerating goldens, deleting or weakening a test without replacing its guarantee.
