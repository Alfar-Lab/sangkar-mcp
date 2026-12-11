//! The daemon's automatic linked-worktree lifecycle as an operator meets it: real Git, the real
//! `sangkar` binary, and one foreground daemon per case group over a temporary machine.
//!
//! The daemon and indexer suites drive the reconciler and the watch loop through seams, so they can
//! state a Git family or a listing failure without a repository. The four claims below are only true
//! of the composed product:
//!
//! - a linked checkout added **after** the daemon was already watching its primary is discovered,
//!   adopted and published with no edit and no manual `index` run — the evidence is
//!   `worker.published` naming the checkout in the daemon's own stderr, which its worker child
//!   inherits;
//! - a burst edit confined to that checkout publishes a new generation carrying the new
//!   declaration, while the primary's generation and its actual worker-spawn count do not move;
//! - a same-family *copy* of the primary's graph, planted in a second checkout before the daemon
//!   starts, is repaired into that checkout's own identity with the primary's graph bytes untouched;
//! - removing a watched checkout stops its watcher, issues no further run for it, and leaves the
//!   daemon serving the primary.
//!
//! Isolation: every case owns a unique temporary root ([`TempDir`]), states `SANGKAR_HOME`, `HOME`
//! and `USERPROFILE` as its own home for every child, and starts the daemon with `--port 0` and its
//! stderr in a file this suite reads. Every wait is bounded by [`PATIENCE`] and quotes the daemon's
//! stderr tail on failure. A `sleep` is only the pause between two observations, or the burst window
//! the debounce must coalesce; it is never the evidence.
//!
//! Safety: [`Fixture`]'s `Drop` asks the daemon to stop, reaps it, and only then lets the temp root
//! go, so an assertion that fires mid-case still leaves no process, no registration and no database
//! outside the fixture. `the_fixtures_drop_reaps_the_daemon_when_an_assertion_fails` proves that
//! path deliberately. Nothing here uses a POSIX shell, `/bin` or a Unix-only API, so the same
//! fixtures are written to run on a Windows host as well; only a host without Git skips, and it
//! skips out loud instead of passing silently.
//!
//! The live-daemon cases take one process-wide lock. They measure worker timing on a shared
//! machine, and running them at once would let a slow compile look like a missed publish. Each
//! group still starts its own daemon, so no assertion borrows another case's evidence.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sangkar_core::config::RepoConfigSource;
use sangkar_core::registry::{REGISTRY_VERSION, Registry, canonical_root, write_registry};
use sangkar_core::repo_config::{RepoConfig, WATCH_INTERVAL_MIN_MS, write_repo_config};
use serde_json::Value;

/// The binary on trial: the one cargo built for the package that declares it, so the daemon under
/// test spawns this build rather than a `sangkar` on some `PATH`.
const SANGGAR: &str = env!("CARGO_BIN_EXE_sangkar");

/// The pid file the daemon holds for the length of its run, named as `sangkar_core` names it.
const PID_FILE: &str = "daemon.pid";

/// How long any single step may take. The daemon reconciles every five seconds and a watcher polls
/// at one, so the observed cost of one adoption is under ten; a minute is a bound, not a budget.
const PATIENCE: Duration = Duration::from_secs(60);

/// The bound on a graceful stop. `daemon stop` itself waits five seconds for the pid file, and the
/// loop still has to join every watcher, so this is comfortably longer.
const STOP_PATIENCE: Duration = Duration::from_secs(30);

/// The pause between two observations, and the gap between the writes of one burst.
const POLL: Duration = Duration::from_millis(50);
const BURST_GAP: Duration = Duration::from_millis(10);

/// How many stderr lines a failure quotes.
const TAIL_LINES: usize = 40;

/// The two lines a worker child writes once per run. `repoRoot` on either is the run's tree, which
/// is what makes the daemon's stderr a per-spawn record rather than a pass counter.
const WORKER_RUNS: [&str; 2] = ["worker.published", "worker.nothing_to_do"];

// The fixture sources. Each declaration is one token on purpose: search answers with the caller's
// own phrase, so a name that split into tokens another row also carries could answer a question
// about a symbol it does not describe.
const SHARED_FILE: &str = "src/lib.rs";
const SHARED_SOURCE: &str = "pub fn anchorshared() -> u32 { 1 }\n";
const PRIMARY_FILE: &str = "src/primary_side.rs";
const PRIMARY_SOURCE: &str = "pub fn primaryanchor() -> u32 { 2 }\n";
const BURST_DECL: &str = "pub fn burstanchor() -> u32 { 7 }\n";
const COPY_FILE: &str = "src/copy_side.rs";
const COPY_SOURCE: &str = "pub fn copyanchor() -> u32 { 3 }\n";

/// Serialises the cases that start a daemon: they are wall-clock measurements, and cargo runs the
/// tests of one binary in parallel unless told otherwise. A panic poisons the lock, so every holder
/// recovers the guard instead of failing on an unrelated poison reason.
static LIVE: Mutex<()> = Mutex::new(());

fn live_case() -> MutexGuard<'static, ()> {
    LIVE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// -------------------------------------------------------------------------------------------
// Temporary roots and the machine-level files a case states
// -------------------------------------------------------------------------------------------

/// A temporary directory that removes itself, so no home, checkout or database outlives the suite.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let unique = format!(
            "sangkar-worktree-daemon-{label}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir_all(&path).expect("create the temp directory");
        // The product canonicalises every root it records, and so does this suite: on a system whose
        // `$TMPDIR` is a symlink, an uncanonicalised spelling would make every comparison here a
        // comparison of two different names for one directory.
        Self(canonical_root(&path, None))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// One machine: a temporary root, its home (`SANGKAR_HOME`), a neutral working directory for the
/// CLI children, and at most one daemon.
struct Fixture {
    root: TempDir,
    home: PathBuf,
    /// The host's `PATH`. It is the one ambient value the fixtures need: the product runs `git` for
    /// a checkout's identity, and a unix `daemon stop` sends SIGTERM with the `kill` utility.
    path: Option<OsString>,
    daemon: Option<Daemon>,
    /// The daemon's reaped exit code, shared so a case can read it after the fixture is gone.
    reaped: Arc<Mutex<Option<i32>>>,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let root = TempDir::new(label);
        let home = root.path().join("home");
        fs::create_dir_all(&home).expect("create the fixture home");
        fs::create_dir_all(root.path().join("work")).expect("create the fixture work directory");
        Self {
            root,
            home,
            path: std::env::var_os("PATH"),
            daemon: None,
            reaped: Arc::new(Mutex::new(None)),
        }
    }

    fn home(&self) -> &Path {
        &self.home
    }

    fn work(&self) -> PathBuf {
        self.root.path().join("work")
    }

    fn daemon(&self) -> &Daemon {
        self.daemon
            .as_ref()
            .expect("the case started no daemon before asking for its log")
    }

    /// One CLI child on this fixture's machine. Inheriting the rest of the environment keeps the
    /// platform's own variables (`SystemRoot` on Windows) and nothing the product reads: the home,
    /// the consent switch and the worker command are all stated here, so a developer's
    /// `SANGKAR_HOME` or `SANGKAR_WORKER_CMD` cannot reach a run.
    fn command(&self, argv: &[&str]) -> Command {
        let mut command = child_command(&self.home, &self.work(), &self.path);
        command.args(argv);
        command
    }

    fn run(&self, argv: &[&str]) -> Run {
        let output = self
            .command(argv)
            .output()
            .unwrap_or_else(|error| panic!("cannot start {SANGGAR}: {error}"));
        Run {
            code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        }
    }

    /// A tool invocation pinned to one checkout and its own data dir.
    fn run_at(&self, tool: &str, checkout: &Path, extra: &[&str]) -> Run {
        let data = checkout.join(".sangkar");
        let pinned = [
            tool.to_owned(),
            "--repo-root".to_owned(),
            text(checkout),
            "--data-dir".to_owned(),
            text(&data),
            "--json".to_owned(),
        ];
        let mut line: Vec<String> = pinned.to_vec();
        line.extend(extra.iter().map(|arg| (*arg).to_owned()));
        let argv: Vec<&str> = line.iter().map(String::as_str).collect();
        self.run(&argv)
    }

    fn status_json(&self, checkout: &Path) -> Run {
        self.run_at("status", checkout, &[])
    }

    fn search_json(&self, checkout: &Path, query: &str) -> Run {
        self.run_at("search", checkout, &["--query", query])
    }

    fn daemon_status_json(&self) -> Run {
        self.run(&["daemon", "status", "--json"])
    }

    /// A checkout whose graph exists and describes this tree, or `None` while that is still untrue.
    /// The answer is the envelope, so a caller can read the generation it proves.
    fn fresh_checkout(&self, checkout: &Path) -> Option<Value> {
        let run = self.status_json(checkout);
        if run.code != 0 {
            return None;
        }
        let envelope: Value = serde_json::from_str(&run.stdout).ok()?;
        let rooted = envelope["payload"]["project"]["root"]
            .as_str()
            .is_some_and(|root| root == text(checkout));
        let fresh = envelope["read_status"]["stale"] == Value::Bool(false);
        (fresh && rooted).then_some(envelope)
    }

    /// A checkout the daemon has published, proved by both of its independent records: the daemon's
    /// stderr carries one `worker.published` naming it, and the graph then answers fresh for this
    /// root.
    ///
    /// The run's record is waited for *first*, so this suite never opens a database a first build is
    /// still creating. `migrate_through_writer` opens a missing live graph in WAL, migrates it and
    /// closes it with `PRAGMA journal_mode = DELETE`; a read-only handle on that file at the wrong
    /// instant makes the switch answer `database is locked`, the run fails, and the half-built graph
    /// then has no `project_root` for the next bootstrap probe — a reader must not turn an indexer's
    /// first build into a permanent refusal. The run line is written only after the publish, when
    /// the live file is final, so opening it from here on cannot perturb a write.
    fn published_by_daemon(&self, checkout: &Path) -> Option<Value> {
        let root = text(checkout);
        let published = self
            .daemon()
            .records()
            .iter()
            .any(|record| is_record(record, "worker.published", Some(&root)));
        if !published {
            return None;
        }
        self.fresh_checkout(checkout)
    }

    /// The generation a fresh read answers, which is the file's `meta.generation` rather than a
    /// timestamp this test could mistake for progress.
    fn fresh_generation(&self, checkout: &Path) -> String {
        let run = self.status_json(checkout);
        run.exited_zero("sangkar status --json on a checkout the fixture published");
        let envelope = run.envelope("sangkar status --json");
        assert_eq!(
            envelope["read_status"]["stale"],
            Value::Bool(false),
            "the checkout is not fresh before the daemon starts: {}",
            run.stdout.trim_end()
        );
        generation_of(&envelope)
    }

    fn search_finds(&self, checkout: &Path, query: &str) -> bool {
        let run = self.search_json(checkout, query);
        if run.code != 0 {
            return false;
        }
        let Ok(envelope) = serde_json::from_str::<Value>(&run.stdout) else {
            return false;
        };
        envelope["status"] == "ok"
            && envelope["payload"]["results"]
                .as_array()
                .is_some_and(|rows| !rows.is_empty())
    }

    /// A tree with `sources` written into it, and no Git repository yet.
    fn tree(&self, name: &str, sources: &[(&str, &str)]) -> PathBuf {
        let tree = self.root.path().join(name);
        fs::create_dir_all(&tree).expect("create the fixture tree");
        write_sources(&tree, sources);
        tree
    }

    /// A tree with `sources` as its committed content: one commit, so a linked checkout of it can be
    /// created and its identity read.
    fn git_tree(&self, name: &str, sources: &[(&str, &str)]) -> PathBuf {
        let tree = self.tree(name, sources);
        git(&tree, &["init", "-q"]);
        commit_all(&tree);
        tree
    }

    /// The publish the daemon's baseline starts from, made by the CLI before the daemon exists.
    fn index(&self, tree: &Path) {
        let run = self.run(&[
            "index",
            "--repo-root",
            &text(tree),
            "--no-register",
            "--yes",
        ]);
        run.exited_zero("sangkar index on the fixture's primary checkout");
    }

    /// The shortest poll the contract allows, so the daemon sees an edit in about a second.
    fn fast_config(&self, checkout: &Path, watch_interval_ms: u64) {
        let config = RepoConfig {
            repo_root: checkout.to_path_buf(),
            data_dir: checkout.join(".sangkar"),
            watch: true,
            watch_interval_ms,
            telemetry: false,
            source: RepoConfigSource::Project,
        };
        write_repo_config(&config).unwrap_or_else(|error| {
            panic!(
                "write {}: {}",
                checkout.join(".sangkar").join("config.json").display(),
                error.message
            )
        });
    }

    /// Registers exactly one repository and answers the bytes a later pass must not have changed.
    fn register(&self, repo: &Path) -> Vec<u8> {
        let registry = Registry {
            version: REGISTRY_VERSION,
            repos: vec![repo.to_path_buf()],
        };
        let path = self.home.join("sangkar.json");
        write_registry(&path, &registry)
            .unwrap_or_else(|error| panic!("write {}: {}", path.display(), error.message));
        fs::read(&path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()))
    }

    fn registry_bytes(&self) -> Vec<u8> {
        fs::read(self.home.join("sangkar.json")).expect("read the registry")
    }

    fn start_daemon(&mut self) {
        assert!(self.daemon.is_none(), "one daemon per fixture");
        let daemon = Daemon::start(
            self.root.path(),
            &self.home,
            &self.work(),
            &self.path,
            Arc::clone(&self.reaped),
        );
        self.daemon = Some(daemon);
    }

    /// Waits until the daemon has bound its report and one pass has opened the primary's watcher.
    /// `daemon.tick`'s `watched` count is read after the pass applied its policies, so a nonzero
    /// count is the composition's own statement that the registered root is being watched now.
    fn wait_ready(&self) -> Value {
        poll_until(
            "the daemon to report ready with the primary watched",
            PATIENCE,
            &|| {
                let run = self.daemon_status_json();
                format!(
                    "{}\nlast `daemon status` exited {} with: {}",
                    self.daemon().tail(),
                    run.code,
                    run.stdout.trim_end()
                )
            },
            || {
                let records = self.daemon().records();
                let ready = records
                    .iter()
                    .any(|record| record["msg"].as_str() == Some("daemon.ready"));
                if !ready {
                    return None;
                }
                records
                    .iter()
                    .find(|record| {
                        record["msg"].as_str() == Some("daemon.tick")
                            && record["watched"].as_u64().unwrap_or(0) >= 1
                    })
                    .cloned()
            },
        )
    }

    /// Failure evidence for a wait on a checkout's graph: the daemon's tail and one more answer,
    /// so a timeout says whether the graph is absent, stale, rooted elsewhere, or published without
    /// the declaration the wait wanted.
    fn status_evidence(&self, checkout: &Path) -> String {
        let run = self.status_json(checkout);
        format!(
            "{}\nlast `status` exited {} with: {}",
            self.daemon().tail(),
            run.code,
            run.stdout.trim_end()
        )
    }

    /// Failure evidence for a wait on a declaration: the daemon's tail and the answer the search
    /// just gave.
    fn search_evidence(&self, checkout: &Path, query: &str) -> String {
        let run = self.search_json(checkout, query);
        format!(
            "{}\nlast `search {query}` exited {} with: {}",
            self.daemon().tail(),
            run.code,
            run.stdout.trim_end()
        )
    }

    /// The four facts `daemon status --json` owes once the daemon is up: it is this child, it knows
    /// the registered root, that root is watched, and `--port 0` was read back as a real port.
    ///
    /// `lastRun` is waited for rather than asserted on the first answer: the loop logs
    /// `daemon.tick` from inside the pass and writes `daemon.state.json` right after it, so the
    /// file can still be one write behind the line this suite waited on.
    fn assert_daemon_answer(&self, primary: &Path) {
        let primary_text = text(primary);
        let (run, status) = poll_until(
            "daemon status --json to record the first pass for the primary",
            Duration::from_secs(10),
            &|| self.daemon().tail(),
            || {
                let run = self.daemon_status_json();
                if run.code != 0 {
                    return None;
                }
                let status: Value = serde_json::from_str(&run.stdout).ok()?;
                let recorded = status["repositories"][0]["lastRun"].is_string()
                    && status["repositories"][0]["root"].as_str() == Some(primary_text.as_str());
                recorded.then_some((run, status))
            },
        );
        assert_eq!(
            status["pid"].as_u64(),
            Some(u64::from(self.daemon().pid)),
            "daemon status names another process: {}",
            run.stdout.trim_end()
        );
        assert_eq!(
            status["repositories"][0]["root"].as_str(),
            Some(primary_text.as_str()),
            "daemon status does not know the registered root: {}",
            run.stdout.trim_end()
        );
        assert_eq!(
            status["repositories"][0]["watch"],
            Value::Bool(true),
            "daemon status says the primary is not watched: {}",
            run.stdout.trim_end()
        );
        assert!(
            status["report"]["port"]
                .as_u64()
                .is_some_and(|port| port > 0),
            "`--port 0` was not read back as a bound port: {}",
            run.stdout.trim_end()
        );
    }

    fn stop_daemon(&mut self) -> Stop {
        self.daemon
            .as_mut()
            .expect("the case started no daemon")
            .stop(STOP_PATIENCE)
    }

    /// The teardown a passing case performs explicitly: a graceful stop, the child reaped, and three
    /// audits — no pid file, no registration the fixture did not write, and no graph or stage file
    /// outside the checkouts this case declared.
    fn stop_and_audit(&mut self, expected_data_dirs: &[PathBuf], registry_before: &[u8]) {
        let stop = self.stop_daemon();
        assert!(
            stop.graceful,
            "the daemon did not exit within {STOP_PATIENCE:?} of `daemon stop`; {};\n{}",
            stop.answer,
            self.daemon().tail()
        );
        assert_eq!(
            stop.code,
            Some(0),
            "the daemon exited with {:?} after a clean stop (0 expected); {}",
            stop.code,
            stop.answer
        );
        let pid_file = self.home().join(PID_FILE);
        assert!(
            !pid_file.exists(),
            "the stopped daemon left its pid file behind at {}",
            pid_file.display()
        );
        let registry_after = self.registry_bytes();
        assert!(
            registry_after == registry_before,
            "the registry changed while the daemon ran; before {:?}, after {:?}",
            String::from_utf8_lossy(registry_before),
            String::from_utf8_lossy(&registry_after)
        );
        let graphs = files_named(self.root.path(), "graph.db");
        for graph in &graphs {
            assert!(
                expected_data_dirs
                    .iter()
                    .any(|data_dir| graph.starts_with(data_dir)),
                "a graph was written outside this case's checkouts: {}\nexpected under {expected_data_dirs:?}",
                graph.display()
            );
        }
        let staged = files_containing(self.root.path(), ".stage.");
        assert!(
            staged.is_empty(),
            "a publish left a stage file behind: {staged:?}"
        );
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(daemon) = self.daemon.as_mut() {
            // Graceful first: the loop joins every watcher and awaits the worker it spawned, so a
            // kill here would leave that child unreaped and its database open, which is exactly the
            // state a Windows host cannot delete.
            let _ = daemon.stop(STOP_PATIENCE);
            daemon.kill_and_reap();
        }
    }
}

/// The environment every child of the fixture shares. `HOME` and `USERPROFILE` are restated so a
/// tilde, Git's own global config and the platform's home lookup all land inside the fixture; the
/// three `GIT_*` overrides are removed because an inherited one would point `git` at another
/// repository than the checkout a run was given.
fn child_command(home: &Path, cwd: &Path, path: &Option<OsString>) -> Command {
    let mut command = Command::new(SANGGAR);
    command
        .current_dir(cwd)
        .env("SANGKAR_HOME", home)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("SANGKAR_TELEMETRY", "off")
        .env_remove("SANGKAR_WORKER_CMD")
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE");
    if let Some(path) = path {
        command.env("PATH", path);
    }
    command
}

// -------------------------------------------------------------------------------------------
// The daemon under test: one foreground child, its stderr, and its reaped code
// -------------------------------------------------------------------------------------------

struct Daemon {
    child: Child,
    pid: u32,
    stderr: PathBuf,
    home: PathBuf,
    work: PathBuf,
    path: Option<OsString>,
    reaped: Arc<Mutex<Option<i32>>>,
    exited: bool,
}

impl Daemon {
    fn start(
        root: &Path,
        home: &Path,
        work: &Path,
        path: &Option<OsString>,
        reaped: Arc<Mutex<Option<i32>>>,
    ) -> Self {
        let stderr = root.join("daemon.stderr.log");
        let log = fs::File::create(&stderr)
            .unwrap_or_else(|error| panic!("create {}: {error}", stderr.display()));
        let child = child_command(home, work, path)
            .args(["daemon", "run", "--port", "0"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // The daemon's stderr is the file a watcher's worker child inherits, so one line per run
            // lands here with that run's `repoRoot`: the run count this suite asserts against.
            .stderr(Stdio::from(log))
            .spawn()
            .unwrap_or_else(|error| panic!("cannot start {SANGGAR} daemon run: {error}"));
        let pid = child.id();
        Self {
            child,
            pid,
            stderr,
            home: home.to_path_buf(),
            work: work.to_path_buf(),
            path: path.clone(),
            reaped,
            exited: false,
        }
    }

    fn log(&self) -> String {
        fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    fn records(&self) -> Vec<Value> {
        records_of(&self.log())
    }

    fn tail(&self) -> String {
        let log = self.log();
        let lines: Vec<&str> = log.lines().collect();
        let first = lines.len().saturating_sub(TAIL_LINES);
        format!(
            "daemon stderr: {} line(s), last {}:\n{}",
            lines.len(),
            lines.len() - first,
            lines[first..].join("\n")
        )
    }

    fn shared_code(&self) -> Option<i32> {
        *self
            .reaped
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn record(&mut self, code: Option<i32>) {
        self.exited = true;
        *self
            .reaped
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = code;
    }

    /// Asks the pid file's owner to stop and waits for this child to be reaped. A daemon that does
    /// not exit within the bound is killed, so the answer says which happened.
    fn stop(&mut self, limit: Duration) -> Stop {
        if self.exited {
            return Stop {
                graceful: true,
                code: self.shared_code(),
                answer: "already stopped and reaped".to_owned(),
            };
        }
        let answer = child_command(&self.home, &self.work, &self.path)
            .args(["daemon", "stop"])
            .stdin(Stdio::null())
            .output()
            .map_or_else(
                |error| format!("`daemon stop` could not run: {error}"),
                |output| {
                    format!(
                        "`daemon stop` exited {:?}; stdout {:?}; stderr {:?}",
                        output.status.code(),
                        String::from_utf8_lossy(&output.stdout).trim_end(),
                        String::from_utf8_lossy(&output.stderr).trim_end()
                    )
                },
            );
        let deadline = Instant::now() + limit;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.record(status.code());
                    return Stop {
                        graceful: true,
                        code: status.code(),
                        answer,
                    };
                }
                Ok(None) => {}
                Err(error) => {
                    let answer = format!("{answer}; waiting for the child failed: {error}");
                    self.kill_and_reap();
                    return Stop {
                        graceful: false,
                        code: self.shared_code(),
                        answer,
                    };
                }
            }
            if Instant::now() >= deadline {
                let answer =
                    format!("{answer}; still alive {limit:?} after the stop was asked for");
                self.kill_and_reap();
                return Stop {
                    graceful: false,
                    code: self.shared_code(),
                    answer,
                };
            }
            thread::sleep(POLL);
        }
    }

    fn kill_and_reap(&mut self) {
        if self.exited {
            return;
        }
        let _ = self.child.kill();
        let code = self.child.wait().ok().and_then(|status| status.code());
        self.record(code);
    }
}

/// What one stop did. `graceful` is the difference between the loop's own shutdown and this
/// suite's kill, and `answer` is the CLI's output, kept for the failure that needs it.
struct Stop {
    graceful: bool,
    code: Option<i32>,
    answer: String,
}

// -------------------------------------------------------------------------------------------
// Runs, envelopes and bounded waits
// -------------------------------------------------------------------------------------------

struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Run {
    fn exited_zero(&self, what: &str) {
        assert_eq!(
            self.code,
            0,
            "{what} exited {} (0 expected); stderr was:\n{}",
            self.code,
            self.stderr.trim_end()
        );
    }

    fn envelope(&self, what: &str) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|error| {
            panic!(
                "{what} wrote no JSON envelope ({error}); stdout was {:?}; stderr was:\n{}",
                self.stdout,
                self.stderr.trim_end()
            )
        })
    }
}

/// Polls `probe` until it answers, or crashes the case with what was waited for, the bound, and the
/// evidence closure's current text. The sleep between two probes is a pause, never the proof.
fn poll_until<T>(
    what: &str,
    limit: Duration,
    evidence: &dyn Fn() -> String,
    mut probe: impl FnMut() -> Option<T>,
) -> T {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(answer) = probe() {
            return answer;
        }
        assert!(
            Instant::now() < deadline,
            "{what} did not happen within {limit:?}\n{}",
            evidence()
        );
        thread::sleep(POLL);
    }
}

/// The JSON records one daemon stderr file holds, in order. A line that is not a record — a panic a
/// child printed instead of its own answer — is not evidence about what a run did, so it is skipped
/// rather than guessed at.
fn records_of(log: &str) -> Vec<Value> {
    log.lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

/// Whether one record is `msg`, and (when asked) whether it names `root`.
fn is_record(record: &Value, msg: &str, root: Option<&str>) -> bool {
    record["msg"].as_str() == Some(msg)
        && root.is_none_or(|root| record["repoRoot"].as_str() == Some(root))
}

/// How many worker runs named `root`. This is the actual spawn count: `daemon status`'s `lastRun`
/// is a reconcile-pass time and would answer a different question.
fn worker_runs(records: &[Value], root: &str) -> usize {
    records
        .iter()
        .filter(|record| {
            WORKER_RUNS
                .iter()
                .any(|msg| is_record(record, msg, Some(root)))
        })
        .count()
}

fn generation_of(envelope: &Value) -> String {
    envelope["read_status"]["generation"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// The filesystem spelling a fixture path is compared and passed by.
fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

// -------------------------------------------------------------------------------------------
// Git fixtures: a checkout and its linked worktrees, with no shell and no developer config
// -------------------------------------------------------------------------------------------

/// Whether this host can make the fixtures at all, stated when it cannot: a suite that cannot prove
/// its claim must say so rather than pass on a machine where it proved nothing.
fn requires_git(case: &str) -> bool {
    let available = Command::new("git")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if available {
        return true;
    }
    println!(
        "worktree_daemon: SKIP {case}: the daemon's linked-checkout fixtures need git on PATH, \
         and this host has none"
    );
    false
}

/// Runs `git` in `cwd` with a fixed identity and no conversion of line endings, so the fixtures need
/// no developer configuration and a Windows host checks out the same bytes this file wrote.
fn git(cwd: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args([
            "-c",
            "user.name=sangkar",
            "-c",
            "user.email=sangkar@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?} failed in {}", cwd.display());
}

/// Writes one source per `(relative path, content)` pair under `tree`.
fn write_sources(tree: &Path, files: &[(&str, &str)]) {
    for (relative, content) in files {
        let absolute = tree.join(relative);
        fs::create_dir_all(absolute.parent().expect("a source file has a directory"))
            .expect("create the source's directory");
        fs::write(&absolute, content).expect("write the source file");
    }
}

/// Commits everything in `root`, so the checkout is clean and a linked worktree of it carries the
/// same bytes.
fn commit_all(root: &Path) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-q", "-m", "sources"]);
}

/// Detaches a linked worktree of `primary` at `worktree`, the second checkout of one Git family.
fn add_worktree(primary: &Path, worktree: &Path) {
    let spelled = text(worktree);
    git(
        primary,
        &["worktree", "add", "-q", "--detach", spelled.as_str()],
    );
}

/// Copies a published graph into `checkout`'s data dir, the way a copied-in graph arrives.
fn copy_graph(from: &Path, checkout: &Path) -> PathBuf {
    let data_dir = checkout.join(".sangkar");
    fs::create_dir_all(&data_dir).expect("create the copy's data directory");
    let to = data_dir.join("graph.db");
    fs::copy(from.join(".sangkar").join("graph.db"), &to).expect("copy the graph");
    to
}

/// The graph's bytes and each SQLite sidecar's, `None` where the file is absent. A sealed publish
/// leaves no sidecar, so an unchanged list says neither the file nor its journal was touched.
fn snapshot(graph: &Path) -> Vec<Option<Vec<u8>>> {
    ["", "-wal", "-shm", "-journal"]
        .iter()
        .map(|suffix| {
            let mut name = graph.as_os_str().to_owned();
            name.push(suffix);
            fs::read(PathBuf::from(name)).ok()
        })
        .collect()
}

/// Writes the burst: three full, parseable revisions of the same file within the watcher's debounce
/// window, so a correct watcher coalesces them into one publish of the last one.
fn burst_edit(file: &Path) {
    let base = format!("{SHARED_SOURCE}\n{BURST_DECL}");
    for revision in ["// burst one\n", "// burst two\n", "// burst three\n"] {
        fs::write(file, format!("{base}{revision}")).expect("write the burst revision");
        thread::sleep(BURST_GAP);
    }
}

// -------------------------------------------------------------------------------------------
// The audit's own walk
// -------------------------------------------------------------------------------------------

fn walk(dir: &Path, visit: &mut dyn FnMut(&Path)) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, visit);
        } else {
            visit(&path);
        }
    }
}

fn files_named(root: &Path, name: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(root, &mut |path| {
        if path.file_name().and_then(|file| file.to_str()) == Some(name) {
            found.push(path.to_path_buf());
        }
    });
    found
}

fn files_containing(root: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    walk(root, &mut |path| {
        if path
            .file_name()
            .and_then(|file| file.to_str())
            .is_some_and(|name| name.contains(needle))
        {
            found.push(path.to_path_buf());
        }
    });
    found
}

// -------------------------------------------------------------------------------------------
// The cases
// -------------------------------------------------------------------------------------------

/// A registered primary is watched; a linked worktree added *after* the daemon was ready is adopted,
/// published with no edit and no manual run, and a burst edit confined to it publishes a second
/// generation while the primary's generation and spawn count stay still.
#[test]
fn a_worktree_added_after_the_daemon_is_ready_is_published_and_isolated() {
    if !requires_git("the cold-publication and burst-edit case") {
        return;
    }
    let _live = live_case();
    let mut fixture = Fixture::new("cold-publish");

    // The primary is published by the CLI *before* the daemon exists. That baseline is what the
    // worktree's own publication must leave untouched; it is never used for the worktree itself.
    let primary = fixture.git_tree(
        "primary",
        &[(SHARED_FILE, SHARED_SOURCE), (PRIMARY_FILE, PRIMARY_SOURCE)],
    );
    fixture.index(&primary);
    fixture.fast_config(&primary, WATCH_INTERVAL_MIN_MS);
    let registry_before = fixture.register(&primary);
    let primary_graph = primary.join(".sangkar").join("graph.db");
    let primary_before = snapshot(&primary_graph);
    let primary_generation = fixture.fresh_generation(&primary);

    fixture.start_daemon();
    fixture.wait_ready();
    fixture.assert_daemon_answer(&primary);

    // Only now is the second checkout made: the daemon was already watching the primary, so nothing
    // but its derived half can have attached this tree.
    let worktree = fixture.root.path().join("worktree");
    add_worktree(&primary, &worktree);
    let data_dir = worktree.join(".sangkar");

    let cold = poll_until(
        "the added worktree to be published by the daemon without an edit",
        PATIENCE,
        &|| fixture.status_evidence(&worktree),
        || fixture.published_by_daemon(&worktree),
    );
    let cold_generation = generation_of(&cold);
    assert!(
        !cold_generation.is_empty(),
        "the daemon's publication recorded no generation: {cold}"
    );
    assert!(
        fixture.search_finds(&worktree, "anchorshared"),
        "the worktree's own graph does not answer its shared declaration"
    );
    assert!(
        snapshot(&primary_graph) == primary_before,
        "the automatically published worktree changed the primary's graph bytes"
    );
    assert!(
        fixture.registry_bytes() == registry_before,
        "the derived checkout was registered: {:?}",
        String::from_utf8_lossy(&fixture.registry_bytes())
    );
    let primary_runs_before = worker_runs(&fixture.daemon().records(), &text(&primary));

    // A burst inside the debounce window: each write is a complete revision, so whichever one the
    // watcher's quiet window ends on is parseable.
    burst_edit(&worktree.join(SHARED_FILE));
    let edited = poll_until(
        "the worktree's burst edit to publish a declaration and a new generation",
        PATIENCE,
        &|| fixture.search_evidence(&worktree, "burstanchor"),
        || {
            let run = fixture.search_json(&worktree, "burstanchor");
            if run.code != 0 {
                return None;
            }
            let envelope: Value = serde_json::from_str(&run.stdout).ok()?;
            let found = envelope["status"] == "ok"
                && envelope["payload"]["results"]
                    .as_array()
                    .is_some_and(|rows| !rows.is_empty());
            let generation = generation_of(&envelope);
            (found && !generation.is_empty() && generation != cold_generation).then_some(envelope)
        },
    );
    let edited_generation = generation_of(&edited);
    assert_ne!(
        edited_generation, cold_generation,
        "the burst edit was published under the cold build's generation"
    );
    assert!(
        fixture.search_finds(&worktree, "anchorshared"),
        "the worktree's second publish dropped a declaration the tree still carries"
    );

    let primary_after = fixture.status_json(&primary);
    primary_after.exited_zero("sangkar status --json on the primary after the worktree edit");
    let primary_envelope = primary_after.envelope("sangkar status --json");
    assert_eq!(
        generation_of(&primary_envelope),
        primary_generation,
        "the worktree's edit republished the primary; {}",
        primary_after.stdout.trim_end()
    );
    let primary_runs_after = worker_runs(&fixture.daemon().records(), &text(&primary));
    assert_eq!(
        primary_runs_after,
        primary_runs_before,
        "the primary's worker run count moved across an edit confined to the worktree \
         (before {primary_runs_before}, after {primary_runs_after});\n{}",
        fixture.daemon().tail()
    );
    println!(
        "worktree_daemon: cold {cold_generation}, edited {edited_generation}, \
         primary runs {primary_runs_before}/{primary_runs_after}"
    );
    assert!(
        snapshot(&primary_graph) == primary_before,
        "the worktree's burst edit changed the primary's graph bytes"
    );

    fixture.stop_and_audit(&[primary.join(".sangkar"), data_dir], &registry_before);
}

/// A copy of the primary's published graph is planted in a second checkout *before* the daemon
/// starts, so the repair is a decision of the daemon's first pass rather than a race. The repaired
/// graph describes the checkout: its own declaration is found, the copy's other row is not.
#[test]
fn the_daemon_repairs_a_copied_graph_into_the_checkouts_own_identity() {
    if !requires_git("the same-family repair case") {
        return;
    }
    let _live = live_case();
    let mut fixture = Fixture::new("repair-copy");

    let primary = fixture.git_tree(
        "primary",
        &[(SHARED_FILE, SHARED_SOURCE), (PRIMARY_FILE, PRIMARY_SOURCE)],
    );
    fixture.index(&primary);
    fixture.fast_config(&primary, WATCH_INTERVAL_MIN_MS);
    let registry_before = fixture.register(&primary);
    let primary_graph = primary.join(".sangkar").join("graph.db");
    let primary_before = snapshot(&primary_graph);
    let primary_generation = fixture.fresh_generation(&primary);

    // The second checkout exists before the daemon does, with the copy already in place: the first
    // pass sees a same-family copy and must repair it, not adopt it.
    let copy = fixture.root.path().join("copy");
    add_worktree(&primary, &copy);
    fs::remove_file(copy.join(PRIMARY_FILE)).expect("remove the primary's own file from the copy");
    fs::write(copy.join(COPY_FILE), COPY_SOURCE).expect("write the copy's own source");
    copy_graph(&primary, &copy);

    // The copy really is the primary's: the identity guard refuses it under the copy, which is why
    // an automatic rebuild is the only way this checkout can become fresh.
    let refused = fixture.status_json(&copy);
    assert_eq!(
        refused.code,
        1,
        "a copied graph read under the other checkout was not refused; stderr was:\n{}",
        refused.stderr.trim_end()
    );
    assert!(
        refused.stderr.contains("belongs to"),
        "the refusal does not name the owning checkout; stderr was:\n{}",
        refused.stderr.trim_end()
    );

    fixture.start_daemon();
    fixture.wait_ready();
    fixture.assert_daemon_answer(&primary);
    let primary_runs_before = worker_runs(&fixture.daemon().records(), &text(&primary));

    let repaired = poll_until(
        "the daemon to repair the copied graph into the checkout's identity",
        PATIENCE,
        &|| fixture.status_evidence(&copy),
        || fixture.published_by_daemon(&copy),
    );
    assert!(
        !generation_of(&repaired).is_empty(),
        "the repaired graph recorded no generation: {repaired}"
    );
    assert!(
        fixture.search_finds(&copy, "copyanchor"),
        "the repaired graph does not answer the checkout's own declaration"
    );
    let miss = fixture.search_json(&copy, "primaryanchor");
    miss.exited_zero("a search miss is an answer, not a failure");
    let miss_envelope = miss.envelope("sangkar search --json");
    assert_eq!(
        miss_envelope["status"],
        "not_found",
        "the copy's rows still answer a declaration its tree does not carry: {}",
        miss.stdout.trim_end()
    );

    assert!(
        snapshot(&primary_graph) == primary_before,
        "the repair wrote the primary's graph"
    );
    let primary_after = fixture.status_json(&primary);
    primary_after.exited_zero("sangkar status --json on the primary after the repair");
    assert_eq!(
        generation_of(&primary_after.envelope("sangkar status --json")),
        primary_generation,
        "the repair republished the primary; {}",
        primary_after.stdout.trim_end()
    );
    let primary_runs_after = worker_runs(&fixture.daemon().records(), &text(&primary));
    assert_eq!(
        primary_runs_after,
        primary_runs_before,
        "the repair was charged to the primary's spawn count (before {primary_runs_before}, \
         after {primary_runs_after});\n{}",
        fixture.daemon().tail()
    );
    println!(
        "worktree_daemon: repaired generation {}, primary runs {primary_runs_before}/{primary_runs_after}",
        generation_of(&repaired)
    );

    fixture.stop_and_audit(
        &[primary.join(".sangkar"), copy.join(".sangkar")],
        &registry_before,
    );
}

/// Removing a watched checkout ends its watcher in the next pass and issues no run for it again.
/// The queue-cancellation semantics themselves — a job admitted after its watcher stopped is
/// declined and its permit released — are unit-tested in `sangkar-daemon`; what can only be proved
/// here is the end-to-end removal: the derived watcher stops, nothing runs for the missing tree, and
/// the daemon keeps serving the primary.
#[test]
fn removing_a_watched_checkout_stops_its_watcher_and_leaves_the_daemon_serving() {
    if !requires_git("the removal case") {
        return;
    }
    let _live = live_case();
    let mut fixture = Fixture::new("removal");

    let primary = fixture.git_tree(
        "primary",
        &[(SHARED_FILE, SHARED_SOURCE), (PRIMARY_FILE, PRIMARY_SOURCE)],
    );
    fixture.index(&primary);
    fixture.fast_config(&primary, WATCH_INTERVAL_MIN_MS);
    let registry_before = fixture.register(&primary);
    let primary_graph = primary.join(".sangkar").join("graph.db");
    let primary_before = snapshot(&primary_graph);
    let primary_generation = fixture.fresh_generation(&primary);

    let worktree = fixture.root.path().join("worktree");
    add_worktree(&primary, &worktree);
    let worktree_text = text(&worktree);

    fixture.start_daemon();
    fixture.wait_ready();
    fixture.assert_daemon_answer(&primary);
    let adopted = poll_until(
        "the pre-existing worktree to be adopted and published",
        PATIENCE,
        &|| fixture.status_evidence(&worktree),
        || fixture.published_by_daemon(&worktree),
    );
    assert!(
        !generation_of(&adopted).is_empty(),
        "the adopted worktree recorded no generation: {adopted}"
    );
    assert!(
        fixture.daemon().records().iter().any(|record| is_record(
            record,
            "reconcile.derived_started",
            Some(&worktree_text)
        )),
        "no reconcile.derived_started names the worktree, so no watcher was adopted;\n{}",
        fixture.daemon().tail()
    );

    // `--force` is git's own safety check for a dirty tree and a data dir; the case is about the
    // daemon noticing the checkout left the listing, not about git refusing the removal.
    git(&primary, &["worktree", "remove", "--force", &worktree_text]);
    assert!(
        !worktree.exists(),
        "git left the removed checkout at {}",
        worktree.display()
    );

    let stopped_at = poll_until(
        "the daemon to stop the removed checkout's watcher",
        PATIENCE,
        &|| fixture.daemon().tail(),
        || {
            let records = fixture.daemon().records();
            records.iter().position(|record| {
                is_record(record, "reconcile.derived_stopped", Some(&worktree_text))
            })
        },
    );
    let records = fixture.daemon().records();
    assert_eq!(
        records[stopped_at]["reason"].as_str(),
        Some("missing"),
        "the watcher was stopped for another reason than the checkout being gone: {}",
        records[stopped_at]
    );

    // The pass that stopped the watcher logs its own `daemon.tick` right after the stop. One more
    // tick is therefore one whole pass that began with the checkout already absent and re-asked the
    // listing: the observable that separates "removed" from "not yet noticed".
    poll_until(
        "one full reconcile pass after the checkout was dropped",
        PATIENCE,
        &|| fixture.daemon().tail(),
        || {
            let ticks = fixture
                .daemon()
                .records()
                .iter()
                .skip(stopped_at + 1)
                .filter(|record| record["msg"].as_str() == Some("daemon.tick"))
                .count();
            (ticks >= 2).then_some(ticks)
        },
    );

    let after = fixture.daemon().records();
    let later: Vec<&Value> = after.iter().skip(stopped_at + 1).collect();
    let runs_later = later
        .iter()
        .filter(|record| {
            WORKER_RUNS
                .iter()
                .any(|msg| is_record(record, msg, Some(&worktree_text)))
        })
        .count();
    assert_eq!(
        runs_later,
        0,
        "a worker ran for a checkout that no longer exists;\n{}",
        fixture.daemon().tail()
    );
    let restarted = later
        .iter()
        .filter(|record| is_record(record, "reconcile.derived_started", Some(&worktree_text)))
        .count();
    assert_eq!(
        restarted,
        0,
        "the removed checkout was adopted again;\n{}",
        fixture.daemon().tail()
    );
    println!(
        "worktree_daemon: watcher stopped at record {stopped_at}, later worker runs {runs_later}"
    );

    // The daemon did not die with the checkout, and the primary it serves is the same generation.
    fixture.assert_daemon_answer(&primary);
    let served = fixture.status_json(&primary);
    served.exited_zero("sangkar status --json on the primary after the removal");
    assert_eq!(
        generation_of(&served.envelope("sangkar status --json")),
        primary_generation,
        "the removal republished the primary; {}",
        served.stdout.trim_end()
    );
    assert!(
        snapshot(&primary_graph) == primary_before,
        "the removal changed the primary's graph bytes"
    );
    let gone = fixture.status_json(&worktree);
    assert_ne!(
        gone.code,
        0,
        "the removed checkout still answers with a graph it no longer has: {}",
        gone.stdout.trim_end()
    );

    fixture.stop_and_audit(&[primary.join(".sangkar")], &registry_before);
}

/// The teardown contract proved deliberately: an assertion that panics mid-case still takes the
/// fixture's `Drop` path — the daemon is asked to stop, reaped with a clean code, and the whole
/// temporary root removed, which is only possible once no process holds a file in it.
#[test]
fn the_fixtures_drop_reaps_the_daemon_when_an_assertion_fails() {
    let _live = live_case();
    let mut fixture = Fixture::new("teardown");
    // No Git is needed: the registered root opens a watcher whether or not it is a checkout, and the
    // case only needs a daemon that is really running when the panic happens.
    let primary = fixture.tree("primary", &[(SHARED_FILE, SHARED_SOURCE)]);
    fixture.fast_config(&primary, WATCH_INTERVAL_MIN_MS);
    fixture.register(&primary);
    fixture.start_daemon();
    fixture.wait_ready();

    let root = fixture.root.path().to_path_buf();
    let reaped = Arc::clone(&fixture.reaped);
    let pid = fixture.daemon().pid;
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _fixture = fixture;
        panic!("a deliberate assertion failure inside a live-daemon case");
    }));

    assert!(
        outcome.is_err(),
        "the deliberate panic did not unwind, so nothing was torn down"
    );
    assert_eq!(
        *reaped
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()),
        Some(0),
        "the fixture's Drop did not stop and reap the daemon it started (pid {pid})"
    );
    assert!(
        !root.exists(),
        "the fixture's Drop left {} behind",
        root.display()
    );
}
