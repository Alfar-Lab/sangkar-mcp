//! The watcher's contract is timing and process behaviour, so every test drives the real loop with
//! short intervals and a stubbed spawn: [`start_watch`] decides *when*, and a stub is the only way
//! to assert "exactly one spawn" without paying for an index run. No test may sleep for seconds, so
//! every wait is a bounded poll — [`until`] fails loudly instead of hanging — and the loop's own
//! windows are milliseconds.
//!
//! The fixtures are temp directories made by [`TempDir`], because `tempfile` is not a dependency of
//! this crate. Most are deliberately not git checkouts: that is the degraded mtime detector, which
//! is also the cheapest way to produce a change (write a file). One test builds a real checkout with
//! one `git init`, and skips itself with a printed note when git is not installed.
//!
//! The cold-job tests need a *linked* checkout, because that is the shape the destination classifier
//! has rules for, and a linked checkout needs real git: `git worktree add` writes the `gitdir`
//! backlink `inspect_destination` accepts, so a copied `.git` file would not be one. Their graph is a
//! sealed header recording a `project_root` — the same bytes `inspect_destination` reads from a real
//! publish — so a fixture can be owned, a same-family copy or a foreign graph without running an
//! indexer. Each of them skips itself, out loud, when git is not on `PATH`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use sangkar_index::watch::{
    AcquireWorker, Clock, DEFAULT_DEBOUNCE_MS, DEFAULT_INTERVAL_MS, Detector, JobKind,
    MAX_BACKOFF_MS, OnNote, SpawnNotice, SpawnTarget, SpawnWorker, WatchChild, WatchHandle,
    WatchOptions, WorkerPermit, backoff_ms, start_watch,
};
use sangkar_index::worker::{Destination, inspect_destination};
use sangkar_store::db::open_writer;
use sangkar_store::migrate::migrate;
use sangkar_store::params;
use sangkar_store::publish::seal;

/// A temp directory that removes itself, so a failing assertion leaves nothing behind.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let unique = format!(
            "sangkar-index-watch-{label}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir_all(&path).expect("create the temp directory");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// The data dir the product would use: inside the tree, as `AppConfig` resolves it by default.
    fn data_dir(&self) -> PathBuf {
        self.0.join(".sangkar")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A working tree with one parseable file, which is all the watcher needs to see.
const ORIGINAL: &str = "def run():\n    return 1\n";

fn fixture(label: &str) -> TempDir {
    let dir = TempDir::new(label);
    fs::write(dir.file("app.py"), ORIGINAL).expect("write the fixture source");
    dir
}

/// One spawn attempt as the stub recorded it.
#[derive(Clone, Debug)]
struct Recorded {
    target: SpawnTarget,
    /// `Date.now()` at the attempt, so a test can measure the debounce and the backoff.
    at: i64,
}

type Log = Arc<Mutex<Vec<Recorded>>>;

fn log() -> Log {
    Arc::new(Mutex::new(Vec::new()))
}

fn calls(log: &Log) -> MutexGuard<'_, Vec<Recorded>> {
    log.lock().unwrap_or_else(PoisonError::into_inner)
}

fn count(log: &Log) -> usize {
    calls(log).len()
}

/// A child that reports `code` the first time it is asked: a run that already ended.
struct ExitedChild {
    code: i32,
}

impl WatchChild for ExitedChild {
    fn try_wait(&mut self) -> Option<i32> {
        Some(self.code)
    }

    fn kill(&mut self) {}
}

/// A child that never exits on its own, so the only way out is `stop()` killing it.
struct PendingChild {
    killed: Arc<AtomicBool>,
    code: i32,
}

impl WatchChild for PendingChild {
    fn try_wait(&mut self) -> Option<i32> {
        self.killed.load(Ordering::SeqCst).then_some(self.code)
    }

    fn kill(&mut self) {
        self.killed.store(true, Ordering::SeqCst);
    }
}

/// A spawn stub that reports `code_for(attempt)` and records every call, in order.
fn stub_spawn(code_for: impl Fn(usize) -> i32 + Send + Sync + 'static) -> (SpawnWorker, Log) {
    let log = log();
    let recorded = Arc::clone(&log);
    let spawn: SpawnWorker = Arc::new(move |target: &SpawnTarget| {
        let at = now_ms();
        let attempt = {
            let mut entries = recorded.lock().unwrap_or_else(PoisonError::into_inner);
            entries.push(Recorded {
                target: target.clone(),
                at,
            });
            entries.len()
        };
        Ok(Box::new(ExitedChild {
            code: code_for(attempt),
        }) as Box<dyn WatchChild>)
    });
    (spawn, log)
}

/// Starts a watcher on `dir` with millisecond windows and drops it at the end of the test.
fn watch(dir: &TempDir, spawn: SpawnWorker, interval_ms: u64, debounce_ms: u64) -> WatchHandle {
    start_watch(&WatchOptions {
        repo_root: dir.path().to_path_buf(),
        data_dir: dir.data_dir(),
        interval_ms: Some(interval_ms),
        debounce_ms: Some(debounce_ms),
        spawn: Some(spawn),
        ..WatchOptions::default()
    })
}

/// The same watcher with a dispatch gate installed: the only difference the gate is allowed to make
/// is whether a run happens at all.
fn watch_gated(dir: &TempDir, spawn: SpawnWorker, acquire: AcquireWorker) -> WatchHandle {
    start_watch(&WatchOptions {
        repo_root: dir.path().to_path_buf(),
        data_dir: dir.data_dir(),
        interval_ms: Some(20),
        debounce_ms: Some(10),
        spawn: Some(spawn),
        acquire: Some(acquire),
        ..WatchOptions::default()
    })
}

/// What a gate stub was asked for and what it handed out, so a test can tell a declined job from one
/// that ran and a permit that was kept from one that was released.
#[derive(Default)]
struct GateLog {
    requests: Mutex<Vec<JobKind>>,
    granted: AtomicU64,
    released: AtomicU64,
}

impl GateLog {
    fn requests(&self) -> Vec<JobKind> {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn granted(&self) -> u64 {
        self.granted.load(Ordering::SeqCst)
    }

    fn released(&self) -> u64 {
        self.released.load(Ordering::SeqCst)
    }

    fn record_request(&self, kind: JobKind) {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(kind);
    }

    fn record_permit(self: &Arc<Self>) -> Box<dyn WorkerPermit> {
        self.granted.fetch_add(1, Ordering::SeqCst);
        Box::new(TrackedPermit {
            log: Arc::clone(self),
        })
    }
}

/// A permit that records its own release: dropping it is the loop's only way to give the slot back.
struct TrackedPermit {
    log: Arc<GateLog>,
}

impl WorkerPermit for TrackedPermit {}

impl Drop for TrackedPermit {
    fn drop(&mut self) {
        self.log.released.fetch_add(1, Ordering::SeqCst);
    }
}

/// A gate that answers `decide(stop)`: `true` hands out a permit, `false` declines. The predicate is
/// the watcher's own, so a gate that waits for a slot can leave as soon as the watcher stops.
fn gate_with(
    decide: impl Fn(&dyn Fn() -> bool) -> bool + Send + Sync + 'static,
) -> (AcquireWorker, Arc<GateLog>) {
    let log = Arc::new(GateLog::default());
    let recorded = Arc::clone(&log);
    let acquire: AcquireWorker = Arc::new(
        move |_target: &SpawnTarget, kind: JobKind, stop: &dyn Fn() -> bool| {
            recorded.record_request(kind);
            decide(stop).then(|| recorded.record_permit())
        },
    );
    (acquire, log)
}

/// Waits for `flag` for at most five seconds, and reports whether it arrived. A gate runs on the
/// watcher's thread, where a panic would be swallowed by `stop()`'s join — so a gate waits to a
/// deadline and says so instead of turning a failed expectation into a hang.
fn wait_for(flag: &AtomicBool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !flag.load(Ordering::SeqCst) {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
    true
}

/// The same bounded wait for the watcher's stop predicate, which is all a waiting gate needs to
/// leave: it is the answer to "is this watcher still worth running for".
fn wait_until_stopped(stop: &dyn Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !stop() {
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
    true
}

/// A child that is still running for one poll, and records whether its permit was still held when it
/// first asked: the slot must not be free while a worker can still write the graph.
struct PermitCheckingChild {
    log: Arc<GateLog>,
    held: Arc<AtomicBool>,
    polls: u32,
    code: i32,
}

impl WatchChild for PermitCheckingChild {
    fn try_wait(&mut self) -> Option<i32> {
        self.polls += 1;
        if self.polls == 1 {
            self.held.store(self.log.released() == 0, Ordering::SeqCst);
            return None;
        }
        Some(self.code)
    }

    fn kill(&mut self) {}
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// Polls `condition` every couple of milliseconds, and fails the test rather than hanging.
fn until(condition: impl Fn() -> bool, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(
            Instant::now() < deadline,
            "timed out after 5 s waiting for {label}"
        );
        thread::sleep(Duration::from_millis(2));
    }
}

fn pause(ms: u64) {
    thread::sleep(Duration::from_millis(ms));
}

/// Waits until the loop has taken its first observation, which is the baseline.
fn baseline_captured(handle: &WatchHandle) {
    until(|| handle.stats().polls >= 1, "the first poll (baseline)");
    assert_eq!(handle.stats().spawns, 0, "the baseline spawns nothing");
}

/// Waits for `more` polls after this call, so an assertion about "nothing happened" counts the
/// decisions the loop made instead of how fast the host let it make them: a 20 ms interval stretches
/// under load, and a wall-clock pause would then measure the machine rather than the watcher.
fn wait_polls(handle: &WatchHandle, more: u64) {
    let from = handle.stats().polls;
    let want = from + more;
    until(
        || handle.stats().polls >= want,
        &format!("{more} polls after the first {from}"),
    );
}

/// `git` as a program the test may run: found on `PATH` without executing anything outside a temp
/// directory, which is why the check is a file lookup rather than `git --version`.
fn git_available() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path)
        .any(|dir| fs::metadata(dir.join("git")).is_ok_and(|metadata| metadata.is_file()))
}

/// One `git` call inside the fixture. A refusal fails the test instead of being walked past.
fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .arg("--no-pager")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("run git in the fixture");
    assert!(
        output.status.success(),
        "git {} failed: {}",
        args.join(" "),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// A commit with an identity the developer's config cannot change, so no fixture depends on it.
fn commit(root: &Path, message: &str) {
    git(
        root,
        &[
            "-c",
            "user.name=watch fixture",
            "-c",
            "user.email=watch@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            message,
        ],
    );
}

/// A git checkout with one committed file: the base `git worktree add` needs, and a tree whose edits
/// the git detector reports.
fn primary_checkout(dir: &TempDir, name: &str) -> PathBuf {
    let root = dir.file(name);
    fs::create_dir_all(&root).expect("create the checkout");
    fs::write(root.join("app.py"), ORIGINAL).expect("write the fixture source");
    git(&root, &["init", "-q"]);
    git(&root, &["add", "-A"]);
    commit(&root, "fixture");
    root
}

/// A linked worktree of `main`, detached so no branch name is needed. It has to be a real
/// `git worktree add`: `inspect_destination` accepts a linked checkout only through the `gitdir`
/// backlink git writes into it.
fn linked_checkout(main: &Path, dir: &TempDir, name: &str) -> PathBuf {
    let root = dir.file(name);
    git(
        main,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            root.to_str().expect("utf-8 temp path"),
        ],
    );
    root
}

/// The data dir's own `.gitignore`, which is what keeps a graph written there out of `git status`
/// and therefore out of the signature. The worker writes the same file before it publishes.
fn ignore_data_dir(data_dir: &Path) {
    fs::create_dir_all(data_dir).expect("create the data dir");
    fs::write(data_dir.join(".gitignore"), "*\n").expect("write the data dir's .gitignore");
}

/// A sealed graph in `data_dir` recording `owner` as its `project_root`: a completed index run,
/// without the index. `inspect_destination` reads this header, so the fixture classifies exactly as
/// a real publish would.
fn sealed_graph(data_dir: &Path, owner: &Path) {
    let graph = data_dir.join("graph.db");
    let mut writer = open_writer(&graph).expect("create the graph");
    migrate(writer.connection_mut()).expect("migrate the graph");
    writer
        .connection()
        .execute(
            "INSERT INTO meta (key, value) VALUES ('project_root', ?1)",
            params![owner.to_str().expect("utf-8 temp path")],
        )
        .expect("record the project root");
    writer.close().expect("close the writer");
    seal(&graph).expect("seal the graph");
}

/// A data dir as a completed run leaves it — its own `.gitignore` and a sealed graph for `owner` —
/// built beside the checkout and renamed into place. The rename is what keeps a live watcher from
/// observing a data dir git still reports as untracked: that is a change to the signature, not to the
/// tree, and this fixture would then be measuring its own staging rather than the loop.
fn published_data_dir(staging: &Path, data_dir: &Path, owner: &Path) {
    ignore_data_dir(staging);
    sealed_graph(staging, owner);
    fs::rename(staging, data_dir).expect("place the data dir");
}

/// A watcher on one checkout of a linked family: its own `.sangkar` as the data dir, millisecond
/// windows, and the two knobs the cold-job tests vary — whether the caller asked for a first build,
/// and the gate. The data dir has to be inside the checkout; that is the only place the classifier
/// accepts for a linked target.
fn watch_cold(
    root: &Path,
    spawn: SpawnWorker,
    acquire: Option<AcquireWorker>,
    bootstrap_linked: bool,
) -> WatchHandle {
    start_watch(&WatchOptions {
        repo_root: root.to_path_buf(),
        data_dir: root.join(".sangkar"),
        interval_ms: Some(20),
        debounce_ms: Some(10),
        spawn: Some(spawn),
        acquire,
        bootstrap_linked,
        ..WatchOptions::default()
    })
}

/// The loop's notes as the caller saw them, so "one line, not one per tick" is an assertion instead
/// of a claim about stderr.
type Notes = Arc<Mutex<Vec<&'static str>>>;

fn note_log() -> (OnNote, Notes) {
    let seen: Notes = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&seen);
    let on_note: OnNote = Arc::new(move |msg: &'static str| {
        recorded
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(msg);
    });
    (on_note, seen)
}

fn note_count(seen: &Notes, msg: &'static str) -> usize {
    seen.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .filter(|entry| **entry == msg)
        .count()
}

/// A clock the test owns, so a spawn's reported time is asserted instead of measured.
struct FixedClock(i64);

impl Clock for FixedClock {
    fn now_ms(&self) -> i64 {
        self.0
    }
}

/// `TECH-SPEC.md` §8's defaults: a 2 s poll and a 500 ms debounce.
#[test]
fn the_defaults_are_the_documented_poll_and_debounce() {
    assert_eq!(DEFAULT_INTERVAL_MS, 2_000);
    assert_eq!(DEFAULT_DEBOUNCE_MS, 500);
    assert_eq!(MAX_BACKOFF_MS, 300_000);
}

/// The retry delay after 0..6 failures, and the two ends of the cap. The Done-when asks for the two
/// values printed here: `backoff_ms(2000, 6) == 128000` and `backoff_ms(2000, 20) == 300000`.
#[test]
fn backoff_doubles_from_the_interval_to_the_cap() {
    let table: [(u32, u64); 7] = [
        (0, 0),
        (1, 4_000),
        (2, 8_000),
        (3, 16_000),
        (4, 32_000),
        (5, 64_000),
        (6, 128_000),
    ];
    for (failures, expected) in table {
        let actual = backoff_ms(2_000, failures);
        println!("backoff_ms(2000, {failures}) = {actual}");
        assert_eq!(actual, expected, "backoff after {failures} failures");
    }
    let capped = backoff_ms(2_000, 20);
    println!("backoff_ms(2000, 20) = {capped}");
    assert_eq!(capped, 300_000);
    // An interval already at the cap cannot be pushed past it, and a huge streak stays finite.
    assert_eq!(backoff_ms(MAX_BACKOFF_MS, 1), MAX_BACKOFF_MS);
    assert_eq!(backoff_ms(1, u32::MAX), MAX_BACKOFF_MS);
}

/// The watcher reports *changes*: the first poll records the baseline and spawns nothing, so a graph
/// that is stale at startup is the caller's run to make rather than a spawn storm here.
#[test]
fn the_first_poll_only_records_the_baseline() {
    let dir = fixture("baseline");
    let (spawn, log) = stub_spawn(|_| 0);
    let handle = watch(&dir, spawn, 20, 20);

    baseline_captured(&handle);
    pause(120);
    assert_eq!(count(&log), 0, "nothing changed, so nothing was spawned");
    assert!(handle.stats().polls > 1, "the loop kept polling");
    assert_eq!(handle.stats().detector, Some(Detector::Mtime));
}

/// One write spawns exactly one run, and only after the quiet window: the debounce, not the poll
/// interval, is what the spawn waits for.
#[test]
fn one_file_change_spawns_the_worker_exactly_once() {
    let dir = fixture("one-change");
    let (spawn, log) = stub_spawn(|_| 0);
    let handle = watch(&dir, spawn, 20, 60);

    baseline_captured(&handle);
    let changed_at = now_ms();
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");

    until(|| count(&log) == 1, "the spawn caused by the change");
    let first = calls(&log)[0].clone();
    let waited = first.at - changed_at;
    assert!(
        waited >= 60,
        "the quiet window elapsed before the spawn: {waited} ms"
    );
    assert_eq!(
        first.target,
        SpawnTarget {
            repo_root: dir.path().to_path_buf(),
            data_dir: dir.data_dir(),
        }
    );
    // The change was read through mtimes, because a plain temp directory is not a checkout.
    assert_eq!(handle.stats().detector, Some(Detector::Mtime));

    // The successful run adopts the observed state as the baseline, so nothing repeats.
    pause(140);
    assert_eq!(count(&log), 1);
    assert_eq!(handle.stats().last_exit_code, Some(0));
    assert_eq!(handle.stats().failures, 0);
}

/// A save often writes the file more than once. The re-check after the quiet window sees the second
/// write, so one spawn covers both — the Done-when's burst assertion.
#[test]
fn a_burst_of_writes_inside_the_debounce_window_spawns_once() {
    let dir = fixture("burst");
    let (spawn, log) = stub_spawn(|_| 0);
    let handle = watch(&dir, spawn, 20, 120);

    baseline_captured(&handle);
    let polls_before = handle.stats().polls;

    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("first write");
    // The change is detected on the next poll, which puts the loop inside the quiet window.
    until(
        || handle.stats().polls > polls_before,
        "detection of the first write",
    );
    pause(5);
    fs::write(dir.file("app.py"), "def run():\n    return 3\n").expect("second write");

    until(|| count(&log) >= 1, "the single spawn");
    pause(200);
    let spawns = count(&log);
    println!("a two-write burst inside the debounce window spawned {spawns} worker(s)");
    assert_eq!(spawns, 1);
}

/// A worker that exits 1 is a failure: the streak grows, the delay doubles, and the change is
/// retried because the baseline was not advanced.
#[test]
fn a_worker_exit_of_one_raises_the_backoff() {
    let dir = fixture("failing");
    let (spawn, log) = stub_spawn(|_| 1);
    let handle = watch(&dir, spawn, 20, 10);

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");

    until(|| handle.stats().failures == 2, "two failed runs");
    assert_eq!(handle.stats().backoff_ms, 80, "backoff_ms(20, 2)");
    let attempts = calls(&log).clone();
    assert!(attempts.len() >= 2, "expected two attempts");
    let gap = attempts[1].at - attempts[0].at;
    assert!(
        gap >= 30,
        "the second attempt waited for the doubled delay: {gap} ms"
    );
    until(|| count(&log) >= 3, "a third attempt after the backoff");
}

/// 75 is `EX_TEMPFAIL`, "another indexer holds the lock": normal, logged, and not a failure, so a
/// contended repo does not slow its own polling down.
#[test]
fn a_worker_exit_of_seventy_five_is_not_a_failure() {
    let dir = fixture("locked");
    let (spawn, log) = stub_spawn(|_| 75);
    let handle = watch(&dir, spawn, 20, 10);

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");

    until(
        || count(&log) >= 2,
        "a second attempt after the locked exit",
    );
    let stats = handle.stats();
    assert_eq!(stats.failures, 0);
    assert_eq!(stats.backoff_ms, 0);
    assert_eq!(stats.last_exit_code, Some(75));
}

/// A directory that is not a checkout is watched through mtimes, and a write there is still a
/// change: the fallback is slower to describe, not blind.
#[test]
fn the_mtime_detector_answers_outside_a_git_checkout() {
    let dir = fixture("no-git");
    assert!(
        !dir.file(".git").exists(),
        "the fixture must not be a git checkout"
    );
    let (spawn, log) = stub_spawn(|_| 0);
    let handle = watch(&dir, spawn, 20, 10);

    baseline_captured(&handle);
    assert_eq!(handle.stats().detector, Some(Detector::Mtime));
    fs::write(dir.file("app.py"), "def run():\n    return 7\n").expect("change the fixture source");
    until(|| count(&log) == 1, "the spawn caused by the write");
    assert_eq!(handle.stats().detector, Some(Detector::Mtime));
}

/// A data dir spelled with a different case is one directory where names fold and a different one
/// where they do not. Pruning follows the filesystem: the worker's own writes inside its data dir
/// are never a source change, and a sibling whose name merely differs in case is watched like any
/// other directory. Both arms assert a spawn count, so neither passes by accident.
#[test]
fn a_differently_cased_data_dir_is_pruned_only_where_names_fold() {
    let dir = fixture("case");
    let data = dir.file("Data");
    fs::create_dir_all(&data).expect("create the data dir");
    fs::write(data.join("scratch.py"), ORIGINAL).expect("write a parseable file in the data dir");

    let (spawn, log) = stub_spawn(|_| 0);
    let handle = start_watch(&WatchOptions {
        repo_root: dir.path().to_path_buf(),
        data_dir: dir.file("data"),
        interval_ms: Some(20),
        debounce_ms: Some(20),
        spawn: Some(spawn),
        ..WatchOptions::default()
    });

    baseline_captured(&handle);
    fs::write(data.join("scratch.py"), "def run():\n    return 2\n")
        .expect("write inside the data dir");

    #[cfg(windows)]
    {
        // `data` and `Data` name one directory, so the write is the worker's own file and pruning
        // it is what keeps a run from being respawned forever.
        until(|| handle.stats().polls > 1, "the poll after the write");
        pause(120);
        assert_eq!(
            count(&log),
            0,
            "the data dir must be pruned through its other case"
        );
    }
    #[cfg(not(windows))]
    {
        // A unix name is case-sensitive, so `data` names a sibling and `Data` is an ordinary
        // directory of the tree: the write is a change like any other.
        until(
            || count(&log) == 1,
            "the spawn caused by a write under `Data`",
        );
        pause(120);
        assert_eq!(count(&log), 1, "exactly one spawn");
    }
}

/// `stop()` ends a running child and joins the thread, so no worker outlives the watcher and no
/// zombie is left behind. A killed child is not a failure: the repository said nothing about itself.
#[test]
fn stop_kills_a_running_child_and_joins_the_loop() {
    let dir = fixture("stop");
    let killed = Arc::new(AtomicBool::new(false));
    let log = log();
    let recorded = Arc::clone(&log);
    let flag = Arc::clone(&killed);
    let spawn: SpawnWorker = Arc::new(move |target: &SpawnTarget| {
        calls(&recorded).push(Recorded {
            target: target.clone(),
            at: now_ms(),
        });
        Ok(Box::new(PendingChild {
            killed: Arc::clone(&flag),
            code: 143,
        }) as Box<dyn WatchChild>)
    });
    let handle = watch(&dir, spawn, 20, 10);

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");
    until(|| count(&log) == 1, "the spawn whose child never exits");

    let stopping = Instant::now();
    handle.stop();
    let elapsed = stopping.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "stop() joined in {elapsed:?}"
    );
    assert!(killed.load(Ordering::SeqCst), "the child was killed");
    // The exit code of the child we killed was read, so the slot was drained.
    assert_eq!(handle.stats().last_exit_code, Some(143));
    assert_eq!(handle.stats().failures, 0);

    let spawns_after_stop = handle.stats().spawns;
    pause(120);
    assert_eq!(handle.stats().spawns, spawns_after_stop);
    // `stop()` is idempotent, so a second signal handler cannot double-kill.
    handle.stop();
}

/// The caller's clock is the one a spawn reports, so a caller can log an age without reading a
/// second clock — the seam these tests would otherwise have to measure.
#[test]
fn the_injected_clock_is_what_a_spawn_reports() {
    let dir = fixture("clock");
    let (spawn, log) = stub_spawn(|_| 0);
    let notices: Arc<Mutex<Vec<SpawnNotice>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&notices);
    let handle = start_watch(&WatchOptions {
        repo_root: dir.path().to_path_buf(),
        data_dir: dir.data_dir(),
        interval_ms: Some(20),
        debounce_ms: Some(10),
        spawn: Some(spawn),
        on_spawn: Some(Arc::new(move |notice: SpawnNotice| {
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(notice);
        })),
        // No gate: this test is about the clock a spawn reports, and every field here is spelled
        // out so the literal fails to compile if `WatchOptions` grows one the loop must honour.
        acquire: None,
        bootstrap_linked: false,
        on_note: None,
        clock: Some(Arc::new(FixedClock(42_000))),
    });

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");
    until(|| count(&log) == 1, "the spawn caused by the change");

    assert_eq!(handle.stats().last_spawn_at, Some(42_000));
    let recorded = notices
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].started_at, 42_000);
    assert_eq!(recorded[0].failures, 0);
}

/// A checkout is watched through HEAD and porcelain: a `touch` of a clean file is not a change, a
/// real edit is, and a commit moves the signature without touching a working-tree byte.
#[test]
fn a_git_checkout_is_watched_through_head_and_porcelain() {
    if !git_available() {
        eprintln!("skipping the git detector test: `git` is not on PATH");
        return;
    }
    let dir = fixture("git");
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["add", "-A"]);
    commit(dir.path(), "fixture");

    let (spawn, log) = stub_spawn(|_| 0);
    let handle = watch(&dir, spawn, 20, 20);

    baseline_captured(&handle);
    assert_eq!(handle.stats().detector, Some(Detector::Git));

    // Same bytes, new mtime: porcelain stays clean, so the graph already covers this state.
    fs::write(dir.file("app.py"), ORIGINAL).expect("touch the fixture source");
    until(|| handle.stats().polls >= 3, "three polls after the touch");
    assert_eq!(count(&log), 0, "a touch of a clean file is not a change");

    // A real edit does change the status, and is spawned once.
    fs::write(dir.file("app.py"), "def run():\n    return 42\n").expect("edit the fixture source");
    until(|| count(&log) == 1, "the spawn caused by the dirty status");
    pause(150);
    assert_eq!(count(&log), 1);

    // Committing moves HEAD, which changes the signature without touching a working-tree byte.
    git(dir.path(), &["add", "-A"]);
    commit(dir.path(), "change");
    until(|| count(&log) == 2, "the spawn caused by the new HEAD");
    pause(150);
    assert_eq!(count(&log), 2);
}

/// A declined admission is not a failure: the job never looked at the tree, so nothing spawns, no
/// notice is fired and no counter moves — and because the baseline cannot advance, the very same
/// change is offered to the gate again until it grants.
#[test]
fn a_declined_admission_spawns_nothing_and_keeps_the_change_pending() {
    let dir = fixture("declined");
    let (spawn, log) = stub_spawn(|_| 0);
    let open = Arc::new(AtomicBool::new(false));
    let answer = Arc::clone(&open);
    let (acquire, gate) = gate_with(move |_stop| answer.load(Ordering::SeqCst));
    let notices: Arc<Mutex<Vec<SpawnNotice>>> = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&notices);
    let handle = start_watch(&WatchOptions {
        repo_root: dir.path().to_path_buf(),
        data_dir: dir.data_dir(),
        interval_ms: Some(20),
        debounce_ms: Some(10),
        spawn: Some(spawn),
        acquire: Some(acquire),
        on_spawn: Some(Arc::new(move |notice: SpawnNotice| {
            seen.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(notice);
        })),
        ..WatchOptions::default()
    });

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");

    // Two offers of the same change: a declined job covers nothing, so the next tick must ask again.
    until(|| gate.requests().len() >= 2, "two declined admissions");
    assert_eq!(count(&log), 0, "a declined admission spawns nothing");
    let stats = handle.stats();
    assert_eq!(stats.spawns, 0, "a declined admission is not a spawn");
    assert_eq!(stats.failures, 0, "a declined admission is not a failure");
    assert_eq!(stats.last_spawn_at, None);
    assert!(
        notices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty(),
        "no on_spawn notice without a spawn"
    );
    assert!(
        gate.requests().iter().all(|kind| *kind == JobKind::Refresh),
        "an observed change asks for a refresh"
    );

    // The gate opens and the pending change runs, unchanged and exactly once.
    open.store(true, Ordering::SeqCst);
    until(|| count(&log) == 1, "the spawn once the gate opened");
    pause(120);
    assert_eq!(count(&log), 1, "the retried change spawned exactly once");
    assert_eq!(handle.stats().spawns, 1);
    let fired = notices.lock().unwrap_or_else(PoisonError::into_inner).len();
    assert_eq!(fired, 1, "one notice for the one spawn");
    assert_eq!(gate.granted(), 1);
    assert_eq!(
        gate.released(),
        1,
        "the permit was released once the run ended"
    );
}

/// A gate may wait minutes for its slot, so the wait has to be able to see the stop from inside:
/// the predicate is the loop's own, and `stop()` still joins in milliseconds with nothing spawned.
#[test]
fn stop_reaches_a_gate_that_is_waiting_for_its_slot() {
    let dir = fixture("gate-stop");
    let (spawn, log) = stub_spawn(|_| 0);
    let entered = Arc::new(AtomicBool::new(false));
    let saw_stop = Arc::new(AtomicBool::new(false));
    let waiting = Arc::clone(&entered);
    let noticed = Arc::clone(&saw_stop);
    let (acquire, gate) = gate_with(move |stop| {
        waiting.store(true, Ordering::SeqCst);
        noticed.store(wait_until_stopped(stop), Ordering::SeqCst);
        // The watcher is stopping, so there is no slot to hand out.
        false
    });
    let handle = watch_gated(&dir, spawn, acquire);

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");
    until(|| entered.load(Ordering::SeqCst), "the gate to be waiting");

    let stopping = Instant::now();
    handle.stop();
    let elapsed = stopping.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "stop() joined a waiting gate in {elapsed:?}"
    );
    assert!(
        saw_stop.load(Ordering::SeqCst),
        "the gate saw the stop predicate turn true"
    );
    assert_eq!(count(&log), 0, "nothing is spawned while the gate waits");
    assert_eq!(handle.stats().spawns, 0);
    assert_eq!(gate.granted(), 0);
    assert_eq!(
        gate.released(),
        0,
        "a gate that never granted has nothing to release"
    );
    assert_eq!(
        gate.requests().len(),
        1,
        "a stopping watcher asks its gate nothing further"
    );
}

/// A permit that arrives after the stop began is released unspent: the graph must not be written by
/// a job whose watcher is already gone, and the slot must not stay claimed by one.
#[test]
fn a_permit_granted_after_the_stop_is_released_without_a_spawn() {
    let dir = fixture("grant-after-stop");
    let (spawn, log) = stub_spawn(|_| 0);
    let entered = Arc::new(AtomicBool::new(false));
    let waiting = Arc::clone(&entered);
    let (acquire, gate) = gate_with(move |stop| {
        waiting.store(true, Ordering::SeqCst);
        // Grants only once stopping is under way, which is the race the loop has to survive.
        wait_until_stopped(stop);
        true
    });
    let handle = watch_gated(&dir, spawn, acquire);

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");
    until(|| entered.load(Ordering::SeqCst), "the gate to be waiting");

    let stopping = Instant::now();
    handle.stop();
    let elapsed = stopping.elapsed();
    assert!(
        elapsed < Duration::from_secs(2),
        "stop() joined in {elapsed:?}"
    );
    assert_eq!(
        count(&log),
        0,
        "a permit granted after the stop spawns nothing"
    );
    assert_eq!(handle.stats().spawns, 0);
    assert_eq!(gate.granted(), 1);
    assert_eq!(gate.released(), 1, "the late permit was released unspent");
}

/// A change that reverts while the job waits is no longer a change: the read after the grant sees
/// the baseline again, so nothing spawns and the permit goes back with the run it never had.
#[test]
fn a_change_that_reverted_while_waiting_spawns_nothing() {
    let dir = fixture("reverted");
    let (spawn, log) = stub_spawn(|_| 0);
    let entered = Arc::new(AtomicBool::new(false));
    let may_run = Arc::new(AtomicBool::new(false));
    let waiting = Arc::clone(&entered);
    let opened = Arc::clone(&may_run);
    let (acquire, gate) = gate_with(move |_stop| {
        waiting.store(true, Ordering::SeqCst);
        wait_for(&opened);
        true
    });
    let handle = watch_gated(&dir, spawn, acquire);

    baseline_captured(&handle);
    // A new file is a change the mtime detector sees, and removing it restores the exact rows the
    // baseline was taken from: the revert this case is about, without depending on a checkout.
    fs::write(dir.file("extra.py"), ORIGINAL).expect("add a file the baseline does not have");
    until(|| entered.load(Ordering::SeqCst), "the gate to be waiting");
    fs::remove_file(dir.file("extra.py")).expect("take the change back");
    may_run.store(true, Ordering::SeqCst);

    until(|| gate.released() == 1, "the permit to be released");
    pause(120);
    assert_eq!(count(&log), 0, "a reverted change spawns nothing");
    let stats = handle.stats();
    assert_eq!(stats.spawns, 0);
    assert_eq!(stats.failures, 0);
    assert_eq!(gate.granted(), 1);
    assert_eq!(gate.released(), 1);
}

/// The permit is the slot, and the slot is only free once the worker is gone: a child that is still
/// running finds its permit held, and the release happens after the reap.
#[test]
fn the_permit_is_held_until_the_child_is_reaped() {
    let dir = fixture("held");
    let (acquire, gate) = gate_with(|_stop| true);
    let held = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&held);
    let permits = Arc::clone(&gate);
    let spawn: SpawnWorker = Arc::new(move |_target: &SpawnTarget| {
        Ok(Box::new(PermitCheckingChild {
            log: Arc::clone(&permits),
            held: Arc::clone(&flag),
            polls: 0,
            code: 0,
        }) as Box<dyn WatchChild>)
    });
    let handle = watch_gated(&dir, spawn, acquire);

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");
    until(
        || gate.released() == 1,
        "the run to end and release its permit",
    );

    assert!(
        held.load(Ordering::SeqCst),
        "the permit was still held while the child ran"
    );
    let stats = handle.stats();
    assert_eq!(stats.spawns, 1);
    assert_eq!(stats.last_exit_code, Some(0));
    assert_eq!(stats.failures, 0);
    assert_eq!(gate.granted(), 1);
    assert_eq!(
        gate.requests(),
        vec![JobKind::Refresh],
        "an observed change asks for a refresh"
    );
}

/// `stop()` kills the child, and the permit is released only once that child has been reaped: a
/// stopping watcher never hands the slot to the next job while the old worker could still write.
#[test]
fn stop_releases_the_permit_after_the_killed_child_is_reaped() {
    let dir = fixture("stop-permit");
    let (acquire, gate) = gate_with(|_stop| true);
    let killed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&killed);
    let spawn: SpawnWorker = Arc::new(move |_target: &SpawnTarget| {
        Ok(Box::new(PendingChild {
            killed: Arc::clone(&flag),
            code: 143,
        }) as Box<dyn WatchChild>)
    });
    let handle = watch_gated(&dir, spawn, acquire);

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");
    until(|| gate.granted() == 1, "the run to start");
    assert_eq!(
        gate.released(),
        0,
        "a child that has not ended still holds its slot"
    );

    handle.stop();
    assert!(killed.load(Ordering::SeqCst), "the child was killed");
    assert_eq!(handle.stats().last_exit_code, Some(143));
    assert_eq!(
        gate.released(),
        1,
        "the permit was released once the killed child was reaped"
    );
}

/// A spawn that cannot start a process is still an attempt — it is counted and it backs off — but it
/// ends the run where a publish does, so the slot it was given goes back and the change is retried.
#[test]
fn a_spawn_error_releases_the_permit_and_counts_the_attempt() {
    let dir = fixture("spawn-error");
    let offers = Arc::new(AtomicU64::new(0));
    let counted = Arc::clone(&offers);
    let (acquire, gate) = gate_with(move |_stop| counted.fetch_add(1, Ordering::SeqCst) == 0);
    let spawn: SpawnWorker = Arc::new(|_target: &SpawnTarget| Err("no worker binary".to_owned()));
    let handle = watch_gated(&dir, spawn, acquire);

    baseline_captured(&handle);
    fs::write(dir.file("app.py"), "def run():\n    return 2\n").expect("change the fixture source");

    until(|| handle.stats().failures >= 1, "the failed attempt");
    until(
        || gate.requests().len() >= 2,
        "the retry offered to the gate",
    );
    let stats = handle.stats();
    assert_eq!(stats.spawns, 1, "the one attempt was counted");
    assert_eq!(
        stats.failures, 1,
        "a spawn that could not start is a failure"
    );
    assert_eq!(stats.last_exit_code, None, "no child ever ran");
    assert_eq!(gate.granted(), 1);
    assert_eq!(
        gate.released(),
        1,
        "a spawn error releases the slot it was given"
    );
}

/// A linked checkout attached before its first build has nothing to report as a change: the gap *is*
/// the work. The caller that verified the link asks for it, so the first observation requests exactly
/// one bootstrap — with no edit anywhere in this test — and the gate sees the kind a dispatcher needs
/// to tell a cold build from a refresh.
#[test]
fn a_cold_linked_checkout_requests_one_bootstrap() {
    if !git_available() {
        eprintln!("skipping the cold linked checkout test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("cold-linked");
    let main = primary_checkout(&dir, "main");
    let linked = linked_checkout(&main, &dir, "linked");
    let data_dir = linked.join(".sangkar");
    assert_eq!(
        inspect_destination(&linked, &data_dir).expect("classify the cold checkout"),
        Destination::Missing,
        "the fixture must have no graph before the watcher starts"
    );

    let (spawn, log) = stub_spawn(|_| 0);
    let (acquire, gate) = gate_with(|_stop| true);
    let handle = watch_cold(&linked, spawn, Some(acquire), true);

    until(|| count(&log) >= 1, "the bootstrap spawn");
    assert_eq!(
        gate.requests(),
        vec![JobKind::Bootstrap],
        "a cold checkout asks for a bootstrap, not a refresh"
    );
    // One run and no more: the baseline was already the tree the run started from.
    wait_polls(&handle, 4);
    assert_eq!(
        count(&log),
        1,
        "an unchanged tree asks for one bootstrap, not one per tick"
    );
    let stats = handle.stats();
    assert_eq!(stats.spawns, 1, "exactly one cold spawn without an edit");
    assert_eq!(stats.failures, 0);
    assert_eq!(stats.detector, Some(Detector::Git));
    assert_eq!(gate.granted(), 1);
    assert_eq!(
        gate.released(),
        1,
        "the permit was released when the run ended"
    );
}

/// A same-family copy is the second state a cold job exists for: the worker repairs it whole instead
/// of diffing a graph a sibling wrote, and that repair is the request the watcher has to make.
#[test]
fn a_copied_graph_in_a_linked_checkout_requests_a_repair() {
    if !git_available() {
        eprintln!("skipping the copied graph test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("repair-linked");
    let main = primary_checkout(&dir, "main");
    let sibling = linked_checkout(&main, &dir, "sibling");
    let target = linked_checkout(&main, &dir, "target");

    let sibling_data = sibling.join(".sangkar");
    ignore_data_dir(&sibling_data);
    sealed_graph(&sibling_data, &sibling);

    let data_dir = target.join(".sangkar");
    ignore_data_dir(&data_dir);
    fs::copy(sibling_data.join("graph.db"), data_dir.join("graph.db"))
        .expect("copy the sibling graph");
    assert_eq!(
        inspect_destination(&target, &data_dir).expect("classify the copy"),
        Destination::RepairCopy,
        "the fixture must be a same-family copy before the watcher starts"
    );

    let (spawn, log) = stub_spawn(|_| 0);
    let (acquire, gate) = gate_with(|_stop| true);
    let handle = watch_cold(&target, spawn, Some(acquire), true);

    until(|| count(&log) >= 1, "the repair spawn");
    assert_eq!(
        gate.requests(),
        vec![JobKind::Bootstrap],
        "a copy to repair asks for the same cold job"
    );
    wait_polls(&handle, 4);
    assert_eq!(
        count(&log),
        1,
        "one repair, then the baseline covers the tree"
    );
    assert_eq!(handle.stats().failures, 0);
    assert_eq!(gate.released(), 1);
}

/// The graph is this checkout's: there is nothing cold left, so a caller that asked for a bootstrap
/// gets no spawn for it — and the first tick still only records the baseline, which is what makes the
/// first *change* the one spawn.
#[test]
fn an_owned_graph_requests_no_cold_job() {
    if !git_available() {
        eprintln!("skipping the owned graph test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("owned-linked");
    let main = primary_checkout(&dir, "main");
    let linked = linked_checkout(&main, &dir, "linked");
    let data_dir = linked.join(".sangkar");
    ignore_data_dir(&data_dir);
    sealed_graph(&data_dir, &linked);
    assert_eq!(
        inspect_destination(&linked, &data_dir).expect("classify the graph"),
        Destination::Owned,
        "the fixture must record this checkout as the owner"
    );

    let (spawn, log) = stub_spawn(|_| 0);
    let (acquire, gate) = gate_with(|_stop| true);
    let handle = watch_cold(&linked, spawn, Some(acquire), true);

    baseline_captured(&handle);
    wait_polls(&handle, 4);
    assert_eq!(count(&log), 0, "an owned graph has nothing cold to build");
    assert!(
        gate.requests().is_empty(),
        "the gate is not asked for a job nothing needs"
    );

    // The ordinary behaviour is untouched: the first change is the first spawn, as a refresh.
    fs::write(linked.join("app.py"), "def run():\n    return 2\n")
        .expect("edit the fixture source");
    until(|| count(&log) == 1, "the spawn caused by the change");
    assert_eq!(gate.requests(), vec![JobKind::Refresh]);
}

/// A graph this checkout must not write is never a spawn, and an edit does not turn it into one:
/// refreshing a foreign graph is the corruption the classifier exists to prevent. The refusal is
/// reported once for a state that repeats every tick, and the loop keeps probing — a data dir repaired
/// by hand is noticed without a restart.
#[test]
fn a_refused_graph_spawns_nothing_even_after_an_edit() {
    if !git_available() {
        eprintln!("skipping the refused graph test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("refused-linked");
    let main = primary_checkout(&dir, "main");
    let other = primary_checkout(&dir, "other");
    let linked = linked_checkout(&main, &dir, "linked");
    let data_dir = linked.join(".sangkar");
    ignore_data_dir(&data_dir);
    sealed_graph(&data_dir, &other);
    assert!(
        inspect_destination(&linked, &data_dir).is_err(),
        "the fixture must be a graph the classifier refuses"
    );

    let (spawn, log) = stub_spawn(|_| 0);
    let (acquire, gate) = gate_with(|_stop| true);
    let (on_note, seen) = note_log();
    let handle = start_watch(&WatchOptions {
        repo_root: linked.clone(),
        data_dir: data_dir.clone(),
        interval_ms: Some(20),
        debounce_ms: Some(10),
        spawn: Some(spawn),
        acquire: Some(acquire),
        bootstrap_linked: true,
        on_note: Some(on_note),
        ..WatchOptions::default()
    });

    until(
        || handle.stats().polls >= 6,
        "polls over a refused destination",
    );
    assert_eq!(count(&log), 0, "a refused destination is never written");
    assert!(
        gate.requests().is_empty(),
        "the gate is not asked for a job no writer may run"
    );
    assert_eq!(
        note_count(&seen, "watch.bootstrap_refused"),
        1,
        "the refusal repeats every tick but is reported once"
    );

    // The security-relevant half: an edit is not a reason to write a graph this checkout does not own.
    fs::write(linked.join("app.py"), "def run():\n    return 3\n")
        .expect("edit the refused checkout");
    until(|| handle.stats().polls >= 14, "polls after the edit");
    assert_eq!(
        count(&log),
        0,
        "a refused destination spawns nothing on a later edit"
    );
    assert_eq!(
        handle.stats().failures,
        0,
        "a refusal is not a failure of the loop"
    );
    assert_eq!(
        note_count(&seen, "watch.bootstrap_refused"),
        1,
        "still one note for a refusal that never changed"
    );

    // Repairing the data dir by hand is noticed on the next probe: the refusal is a state, not a latch.
    // The graph is built beside the data dir and renamed in, so no observation lands in a moment when
    // the data dir holds neither graph — the rename replaces the foreign file whole.
    let staged = dir.file("repaired");
    ignore_data_dir(&staged);
    sealed_graph(&staged, &linked);
    fs::rename(staged.join("graph.db"), data_dir.join("graph.db"))
        .expect("replace the foreign graph");
    assert_eq!(
        inspect_destination(&linked, &data_dir).expect("classify the repaired data dir"),
        Destination::Owned
    );
    fs::write(linked.join("app.py"), "def run():\n    return 4\n")
        .expect("edit the repaired checkout");
    until(
        || count(&log) == 1,
        "the refresh of the repaired, owned graph",
    );
    assert_eq!(gate.requests(), vec![JobKind::Refresh]);
}

/// A manual build that publishes while the bootstrap waits at the gate is the work, already done: the
/// destination is read again after the grant, the queued spawn is canceled, the permit goes back and
/// nothing is counted. A permit kept for a redundant spawn would be a slot spent on nothing.
#[test]
fn a_manual_build_cancels_a_queued_bootstrap() {
    if !git_available() {
        eprintln!("skipping the manual build test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("manual-build");
    let main = primary_checkout(&dir, "main");
    let linked = linked_checkout(&main, &dir, "linked");
    let data_dir = linked.join(".sangkar");
    assert_eq!(
        inspect_destination(&linked, &data_dir).expect("classify the cold checkout"),
        Destination::Missing
    );

    let (spawn, log) = stub_spawn(|_| 0);
    let parked = Arc::new(AtomicBool::new(false));
    let may_run = Arc::new(AtomicBool::new(false));
    let (acquire, gate) = {
        let parked = Arc::clone(&parked);
        let open = Arc::clone(&may_run);
        gate_with(move |_stop| {
            parked.store(true, Ordering::SeqCst);
            wait_for(&open);
            true
        })
    };
    let handle = watch_cold(&linked, spawn, Some(acquire), true);

    until(
        || parked.load(Ordering::SeqCst),
        "the bootstrap to wait at the gate",
    );
    assert_eq!(count(&log), 0, "a queued job has not spawned anything");

    // The manual run publishes beside the queued job, which is the race this case exists for.
    ignore_data_dir(&data_dir);
    sealed_graph(&data_dir, &linked);
    assert_eq!(
        inspect_destination(&linked, &data_dir).expect("classify the manual build"),
        Destination::Owned
    );

    may_run.store(true, Ordering::SeqCst);
    until(|| gate.released() == 1, "the permit to go back");
    wait_polls(&handle, 3);
    let stats = handle.stats();
    assert_eq!(count(&log), 0, "a completed manual build cancels the spawn");
    assert_eq!(stats.spawns, 0);
    assert_eq!(stats.failures, 0, "a cancellation is not a failure");
    assert_eq!(stats.last_spawn_at, None);
    assert_eq!(gate.granted(), 1);
    assert_eq!(
        gate.requests(),
        vec![JobKind::Bootstrap],
        "the canceled job is not offered again once the graph is owned"
    );

    // And the loop is on the ordinary path now: the next edit is a refresh.
    fs::write(linked.join("app.py"), "def run():\n    return 2\n")
        .expect("edit the fixture source");
    until(|| count(&log) == 1, "the refresh after the manual build");
    assert_eq!(gate.requests().len(), 2);
    assert_eq!(gate.requests()[1], JobKind::Refresh);
}

/// A first build that fails keeps its intent: the baseline cannot advance a cold job the way it
/// advances a change, so the retry has to come from the existing streak and backoff — and the next
/// attempt is still a bootstrap, never a refresh of a graph nobody owns.
#[test]
fn a_failed_bootstrap_retries_after_the_backoff() {
    if !git_available() {
        eprintln!("skipping the failed bootstrap test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("failed-bootstrap");
    let main = primary_checkout(&dir, "main");
    let linked = linked_checkout(&main, &dir, "linked");

    let (spawn, log) = stub_spawn(|_| 1);
    let (acquire, gate) = gate_with(|_stop| true);
    let handle = watch_cold(&linked, spawn, Some(acquire), true);

    until(|| handle.stats().failures >= 2, "two failed bootstrap runs");
    let attempts = calls(&log).clone();
    assert!(attempts.len() >= 2, "a failed bootstrap is retried");
    let gap = attempts[1].at - attempts[0].at;
    assert!(
        gap >= 30,
        "the retry waited for the doubled delay: {gap} ms"
    );
    let stats = handle.stats();
    assert_eq!(stats.last_exit_code, Some(1));
    assert_eq!(stats.backoff_ms, 80, "backoff_ms(20, 2)");
    assert!(
        gate.requests()
            .iter()
            .all(|kind| *kind == JobKind::Bootstrap),
        "every retry is still a bootstrap: {:?}",
        gate.requests()
    );
}

/// 75 is another indexer holding the lock, which says nothing about the graph: the intent stays, no
/// failure is counted, no backoff is added, and the next tick offers the same cold job again.
#[test]
fn a_locked_bootstrap_retries_without_a_failure() {
    if !git_available() {
        eprintln!("skipping the locked bootstrap test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("locked-bootstrap");
    let main = primary_checkout(&dir, "main");
    let linked = linked_checkout(&main, &dir, "linked");

    let (spawn, log) = stub_spawn(|_| 75);
    let (acquire, gate) = gate_with(|_stop| true);
    let handle = watch_cold(&linked, spawn, Some(acquire), true);

    until(
        || count(&log) >= 2,
        "a second attempt after the locked exit",
    );
    let stats = handle.stats();
    assert_eq!(stats.failures, 0, "lock contention is not a failure");
    assert_eq!(
        stats.backoff_ms, 0,
        "a locked repo does not slow its polling"
    );
    assert_eq!(stats.last_exit_code, Some(75));
    assert!(
        gate.requests()
            .iter()
            .all(|kind| *kind == JobKind::Bootstrap),
        "the intent survives the lock: {:?}",
        gate.requests()
    );
}

/// Once the graph is this checkout's, the loop is the ordinary change path again — and a change that
/// lands while a refresh waits at the gate is credited to the tree that refresh started from, not to
/// the older one it was admitted against, so it causes no second spawn.
#[test]
fn after_the_bootstrap_the_watcher_reports_changes_again() {
    if !git_available() {
        eprintln!("skipping the after-bootstrap test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("after-bootstrap");
    let main = primary_checkout(&dir, "main");
    let linked = linked_checkout(&main, &dir, "linked");
    let data_dir = linked.join(".sangkar");

    let (spawn, log) = stub_spawn(|_| 0);
    let asked = Arc::new(AtomicU64::new(0));
    let parked = Arc::new(AtomicBool::new(false));
    let may_run = Arc::new(AtomicBool::new(false));
    let (acquire, gate) = {
        let asked = Arc::clone(&asked);
        let parked = Arc::clone(&parked);
        let open = Arc::clone(&may_run);
        // The bootstrap runs at once; the refresh behind it waits, which is how the test gets a
        // deterministic window between the admission and the observation the run is credited with.
        gate_with(move |_stop| {
            if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                return true;
            }
            parked.store(true, Ordering::SeqCst);
            wait_for(&open);
            true
        })
    };
    let handle = watch_cold(&linked, spawn, Some(acquire), true);

    until(|| count(&log) == 1, "the bootstrap spawn");
    assert_eq!(
        gate.requests(),
        vec![JobKind::Bootstrap],
        "the cold job is asked for first"
    );

    // The worker published: the graph is this checkout's from here on, and the loop reads a change.
    published_data_dir(&dir.file("published"), &data_dir, &linked);
    assert_eq!(
        inspect_destination(&linked, &data_dir).expect("classify the published graph"),
        Destination::Owned
    );
    fs::write(linked.join("app.py"), "def run():\n    return 2\n").expect("first edit");
    until(
        || parked.load(Ordering::SeqCst),
        "the refresh to wait at the gate",
    );
    assert_eq!(
        gate.requests(),
        vec![JobKind::Bootstrap, JobKind::Refresh],
        "an owned graph refreshes on a change"
    );

    // A second edit lands while that refresh waits. The run reads the tree after the grant, so the
    // key it is credited with already contains this edit and it needs no run of its own.
    fs::write(linked.join("app.py"), "def run():\n    return 3\n").expect("second edit");
    may_run.store(true, Ordering::SeqCst);
    until(|| count(&log) == 2, "the refresh once the gate opened");
    wait_polls(&handle, 4);
    assert_eq!(
        count(&log),
        2,
        "the run was credited with the tree it started from, so the later edit caused no spawn"
    );
    let stats = handle.stats();
    assert_eq!(stats.spawns, 2);
    assert_eq!(stats.failures, 0);
    assert_eq!(stats.last_exit_code, Some(0));
}

/// The default is the un-gated behaviour every existing caller has: a cold checkout is the caller's
/// run to make, so the first observation records the baseline, the gate is never asked for a cold job,
/// and only a change spawns.
#[test]
fn a_cold_checkout_is_not_bootstrapped_by_default() {
    if !git_available() {
        eprintln!("skipping the default cold checkout test: `git` is not on PATH");
        return;
    }
    let dir = TempDir::new("default-cold");
    let main = primary_checkout(&dir, "main");
    let linked = linked_checkout(&main, &dir, "linked");

    let (spawn, log) = stub_spawn(|_| 0);
    let (acquire, gate) = gate_with(|_stop| true);
    let handle = watch_cold(&linked, spawn, Some(acquire), false);

    baseline_captured(&handle);
    wait_polls(&handle, 4);
    assert_eq!(count(&log), 0, "a cold graph is not a change");
    assert!(
        gate.requests().is_empty(),
        "the default asks for no cold job at all"
    );
    assert_eq!(handle.stats().spawns, 0);

    fs::write(linked.join("app.py"), "def run():\n    return 2\n")
        .expect("edit the fixture source");
    until(|| count(&log) == 1, "the spawn caused by the change");
    assert_eq!(gate.requests(), vec![JobKind::Refresh]);
}
