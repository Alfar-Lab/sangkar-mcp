# Approach

## Current state (verified on `aab51db`, 07-12-2026)

Facts below were read from the tree, not assumed. Line numbers are from that commit.

**Compile blockers are three sites in one file.** `rust/crates/sangkar-daemon/src/lifecycle.rs` imports
`std::os::unix::process::CommandExt` (`:34`), calls `.process_group(0)` (`:524`) and imports
`tokio::signal::unix::{Signal, SignalKind, signal}` (`:50`, used at `:217`, `:218`, `:265`, `:269`,
`:307`, `:325`). Everything else that is Unix-only is already `#[cfg]`-gated:
`cli/src/mcp.rs:805-880`, `cli/src/store_lifecycle.rs:94-103`, `tools/src/index/handler.rs:1034-1044`,
`cli/src/webui/projects.rs:195-210`, `index/tests/discover.rs:10-456`. `cargo check -p sangkar-core --lib
--target x86_64-pc-windows-msvc` already succeeds today.

**The dangerous gaps compile fine and misbehave.**
- `core/src/pidlock.rs:383` and `store/src/lock.rs:504` decide liveness by `/proc/<pid>` existence. On
  Windows that path never exists, so every held lock reads `stale`, `acquire_pid_lock_with`
  (`pidlock.rs:230-240`) deletes a live daemon's pid file, and `lifecycle.rs:549` makes `daemon start`
  wait `START_TIMEOUT_MS` for a child that is already running and then report failure.
- `store/src/publish.rs:638` swaps generations with one `fs::rename`. SQLite's win32 VFS opens the database
  with `FILE_SHARE_READ | FILE_SHARE_WRITE` and no `FILE_SHARE_DELETE`
  (`libsqlite3-sys-0.40.0/sqlite3/sqlite3.c:53698`), so a rename over a file any reader holds fails with a
  sharing violation on Windows. Readers are per-call (`cli/src/store_lifecycle.rs` re-checks the
  fingerprint on every call), so the window is small but real.
- `core/src/config.rs:345` reads only `HOME` and falls back to `/`; `:381` prefers `XDG_CONFIG_HOME`. On
  Windows both produce a drive-relative `\sangkar…` path that fails with access-denied.
- `core/src/registry.rs:59` canonicalizes and persists/prints the result; on Windows `canonicalize`
  returns a verbatim `\\?\C:\…` path, which then becomes the project id input
  (`cli/src/webui/api.rs:79-81`) and appears in JSON.
- `index/src/watch.rs:913-929` and `domain/src/diff.rs:824` relativise with `strip_prefix`, which is
  case- and spelling-sensitive; a canonicalized child never matches a caller-spelled root.
- `cli/src/store_lifecycle.rs:94-103` reports inode `0` for every file off unix, so a publish that keeps
  size and mtime is invisible. `std::os::windows::fs::MetadataExt::file_index` is still unstable
  (`windows_by_handle`, issue 63010, confirmed in the 1.100.0 std source), so the probe must come from
  `windows-sys`.
- `cli/src/mcp.rs:850-861` observes only `ctrl_c`; a console close or logoff ends the session without the
  accepted-call drain at `:790-800`.
- `daemon/src/lifecycle.rs:613` stops the daemon with the `kill` utility and `:623` recognises ESRCH by
  matching glibc's English "no such process" text. Neither exists on Windows.

**Test surface.** 24 unix-only sites: 21 in test files, 3 in `src` (the daemon import above plus two
gated helpers). Measured: `cargo check -p sangkar-core --all-targets --target x86_64-pc-windows-msvc`
fails with exactly three errors, all in `core/tests/settings_pidlock.rs` (`:20`, `:278`), which confirms
that crate's test surface is otherwise Windows-clean and is what `TASK-013` gates. Seven binaries need
item-level gating because they drive POSIX shells or permission
bits: `cli/tests/{goldens,dispatch,mcp_surface}.rs`, `core/tests/settings_pidlock.rs`,
`daemon/tests/{integration,lifecycle}.rs`, `tools/tests/index.rs`. Two are fixable rather than gated
(`index/tests/census.rs:1006` looks for a sibling binary named `sangkar`, not `sangkar.exe`;
`daemon/tests/{lifecycle,integration}.rs` and `store/tests/db_lock.rs:467` spawn `true` as a dead pid).
The goldens cannot run on Windows at all: `goldens.rs:96-98` compares `/payload/project/root` exactly,
that path is absent from the `IMPRECISE` table at `goldens.rs:121-131`, and the fixture pins
`"root": "/tmp/sangkar-parity-capture/polyglot/polyglot"` (`rust/tests/golden/polyglot/status.json:3`).

**Release surface.** `release.yml` has one job (`:30`), `TARGET= x86_64-unknown-linux-gnu` (`:26`),
`GLIBC_FLOOR=2.35` (`:27`), two assets assembled in-job (`:141-158`) and a release body at `:174-199` that
states macOS and Windows are not published. `ci.yml` has one `linux` job (`:19`) that also runs
`sh -n install.sh` and `sh scripts/test-install.sh` (`:30-32`). `install.sh` has one `arch_name`
(`:13`), a glibc gate (`:173-195`) and a systemd user unit by default. `scripts/test-install.sh` fakes
`curl`/`systemctl`/`loginctl`/`uname`/`getconf`. `install.sh:249-268`'s `checksum_for` already matches a
single named line, so a second platform can share one `SHA256SUMS` without touching that logic.

## Design

Decisions, each with the reason it beat the alternative.

1. **One new module, `sangkar-core/src/platform.rs`, owns process liveness.** `process_alive(pid)` is
   `/proc/<pid>` on Linux (only `NotFound` is dead — the existing errno rule), `OpenProcess` +
   `GetExitCodeProcess` on Windows (`ERROR_ACCESS_DENIED` = alive, `STILL_ACTIVE` = alive, handle closed
   always), and `true` where the platform cannot answer, because "cannot prove dead" must never reclaim a
   lock. Both `pidlock.rs` and `lock.rs` call it and keep their own files and their own staleness rules.
   Chosen over shelling out to `tasklist`: one `OpenProcess` beats a ~100 ms process spawn on every
   `status`, and `windows-sys` 0.61.2 is already in `Cargo.lock` as a transitive dependency, so the
   package count is unchanged.
2. **`windows-sys` is a `[target.'cfg(windows)'.dependencies]` edge of `sangkar-core` only**, with the
   features the two calls need. The boundary manifest reader takes the last table segment
   (`sangkar-boundary/src/lib.rs:229-236`), so a target table is parsed as a dependency table; the DAG
   asserts pin only `sangkar-*` edges, so no rule changes.
3. **The machine home is `%LOCALAPPDATA%\sangkar` on Windows.** `SANGKAR_HOME` still wins; `XDG_CONFIG_HOME`
   and `$HOME/.config` keep serving Linux. Roaming `%APPDATA%` is wrong for a pid file, and a uniform
   `%USERPROFILE%\.config` layout would put daemon state in an unmanaged, hidden directory users do not
   expect on Windows.
4. **Path identity is one helper pair in `core/src/paths.rs`**: strip a verbatim prefix (`\\?\C:\x` →
   `C:\x`, `\\?\UNC\srv\share` → `\\srv\share`) and compare/relativise case- and separator-insensitively
   on Windows. Registry, change sets, discovery containment and the WebUI project id all route through it,
   so the `\\?\` form can never reach the database, the wire or a project id.
5. **`daemon stop` on Windows is a stop request file, `<home>/daemon.stop`.** A detached process has no
   console to send a Ctrl-Break to, `kill` is absent, and `taskkill /F` gives no shutdown at all. The loop
   polls the marker in its existing `select!` (250 ms), shuts down in the same order it does for a signal
   (stop advertising, then release the lock), and `start` clears a stale marker before spawning so a
   request left by a failed stop cannot kill a fresh daemon. Unix keeps `kill -TERM`, so systemd and
   `tests/lifecycle.rs` are unchanged.
6. **Windows detach uses `creation_flags(DETACHED_PROCESS)`** (`0x8`) through
   `std::os::windows::process::CommandExt`: the std-only analogue of `process_group(0)` plus detachment,
   no dependency. `CREATE_NEW_PROCESS_GROUP` is deliberately not set — nothing in this design sends a
   Ctrl-Break (stop is a request file) and the flag's interaction with `DETACHED_PROCESS` is not
   documented well enough to rely on.
7. **The Windows publish retries the rename, bounded, and never deletes the live file.** SQLite's win32
   VFS opens the database with `FILE_SHARE_READ | FILE_SHARE_WRITE` and no `FILE_SHARE_DELETE`
   (`libsqlite3-sys-0.40.0/sqlite3/sqlite3.c:53699-53703`), so a rename over a file a reader *holds* fails
   for as long as that handle lives — no budget can outwait it. The retry therefore buys the ordinary case
   (readers are per call, so the swap lands between calls); a genuinely held file fails the publish loudly
   after the budget, which keeps the previous generation serving and the "never publish a partial graph"
   invariant. Delete-then-rename is rejected because it trades that invariant for freshness. The budget is
   a named constant and the consequence is documented in `DATABASE.md`, because it is a product limit, not
   an implementation detail.
8. **File identity on Windows is a 64-bit fold of `GetFileInformationByHandle`'s volume serial and file
   index**, exposed as `sangkar-core::platform::file_identity(path) -> u64` so the CLI keeps its existing
   `u64 inode` field and `same_file` keeps its shape. The probe lives in core because that is the only crate
   that may carry `windows-sys`; `inode_of` changes from `&Metadata` to `&Path` because a `Metadata` holds
   no handle. `0` stays the documented "platform refused" value.
9. **Test policy: gate what needs POSIX, fix what only needs a spelling.** `#![cfg(unix)]` for the six
   binaries that drive `/bin/sh`, `chmod` or `/proc`; a two-line fix where the only problem is an `.exe`
   suffix or a `true` executable. Windows gets its own tests for the new guarantees (liveness, lock
   reclaim, stop request, home resolution, publish retry, file identity) so the gated coverage is replaced
   by behaviour that matters on Windows.
10. **One `SHA256SUMS` for both platforms, assembled by a `publish` job.** Two build jobs upload their
    archive as an artifact; `publish` downloads both, writes both checksum lines, and creates the Release
    with three assets. `install.sh`'s `checksum_for` already ignores a line that is not its own file, and
    `install.ps1` uses the same rule.
11. **The Windows asset is a `.zip` with `sangkar.exe` at the root**, named
    `sangkar-<version>-x86_64-pc-windows-msvc.zip`. `Expand-Archive` and Explorer are the two tools a
    Windows user has; a `.tar.gz` would need `tar` from Windows 10's optional tooling. The PE check
    replaces the ELF/glibc assertions: `MZ`, `PE\0\0`, machine `0x8664`. No `strip`: MSVC binaries strip
    through the linker and there is no glibc-style promise to assert.
12. **`install.ps1` mirrors `install.sh` option for option** (`-Version`, `-BinDir`, `-NoService`,
    `-DryRun`, `-Uninstall`, `-Help`, plus `SANGKAR_API_URL`/`SANGKAR_DOWNLOAD_BASE` seams), verifies the
    checksum before writing anything, stops a running daemon before replacing its executable (Windows locks
    it), and owns exactly one Task Scheduler entry at logon whose description marks it
    installer-managed — the analogue of the `# Managed by the Sangkar installer.` marker in the systemd
    unit.
13. **Version identity is `0.12.0-beta.1`**, set once in `rust/Cargo.toml` and refreshed by cargo into
    `rust/Cargo.lock`, so every doc in phase 4 names an installable release.

## Phases

### phase_0: Platform primitives and their contracts

Deliverable: `sangkar-core/src/platform.rs` with `process_alive`, the Windows-aware home resolution, and
the path-identity helpers, each with tests, plus the two locks and the version bump consuming them. This is
the sync barrier: every later task compiles against these signatures, so they must exist and be tested
before any fan-out.

### phase_1: Windows behaviour in the daemon, the store and the readers

Deliverable: the daemon starts, stops and stays singleton on Windows; the publish swap survives a reader;
readers recognise a replaced generation; the MCP session drains on a console close; registry ids and change
sets stop leaking verbatim paths. Fan-out: the five writers touch disjoint files.

### phase_2: Test portability and the Windows CI job

Deliverable: `cargo test --workspace` compiles and runs on `windows-latest` with the POSIX-dependent
binaries gated and the fixable assumptions fixed, the dashboard's own unit suite runs there too (the Node
test runner, `node --test` per `webui/package.json:12`, no browser), and the new `windows` job proves build, clippy, tests, the PowerShell parse check and
the installer harness. Barrier because the job's green run is what proves phases 0 and 1 on the real
platform.

### phase_3: Release assets and the Windows installer

Deliverable: `install.ps1` and its harness, a `release.yml` that builds Linux and Windows and publishes
three assets with one `SHA256SUMS`, and an `install.sh` whose suite covers the shared checksum file. Barrier
because phase 4's documentation may only describe assets that the workflow actually produces.

### phase_4: Documentation, then the closing verification

Deliverable: every document that claimed one platform states two, the release procedure covers the Windows
job and the rehearsal, and the closing task runs the whole preflight on this machine and reports the
`workflow_dispatch` steps. Fan-out over disjoint documents, with a `verify` closing task.
