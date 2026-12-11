//! The reconciler: one pass over the registry that makes the live watchers match it.
//!
//! Ported from `src/daemon/reconcile.ts`. Why passive: [`crate::lifecycle`] already has one loop for
//! the whole process, so a second timer here would double the poll rate and give a stop two things to
//! race against. [`Reconciler::tick`] is one full reconciliation and [`Reconciler::stop`] ends every
//! watcher; [`RECONCILE_INTERVAL_MS`] is the period the daemon's own loop consumes, exported so the
//! two cannot drift apart.
//!
//! Why the watchers are keyed by root: the identity of a watcher is the tree it watches, so a second
//! entry for one root would mean two children indexing one graph. Keeping the interval beside the
//! handle is what makes a retune a comparison instead of a re-read: a registered repository nobody
//! touched keeps the handle it already has, so its baseline and its failure streak survive the tick.
//!
//! The decision ladder, per registered root, in order:
//! - the directory is gone: report it `missing`, stop any watcher, log one line per transition — a
//!   tree that stays deleted must not write a warning every five seconds;
//! - `watch: false`: report it `skipped`, stop any watcher, same one-line-per-transition rule;
//! - `watch: true`: exactly one watcher, started for a new root or retuned (stop, then start) when
//!   the interval changed, and left alone otherwise;
//! - no longer in `sangkar.json`: stopped and forgotten, because an unregistered tree is not ours.
//!
//! What this module never does: spawn a worker or read a repository's graph. The child, the backoff
//! and the exit-code ladder live in [`sangkar_index::watch`], and the data dir is
//! `<root>/.sangkar` so the watcher and the worker always name the same graph.
//!
//! # Derived checkouts, and why they are not registrations
//!
//! One repository can have several checkouts (`git worktree add`), and the daemon cannot watch a
//! tree nobody told it about. A pass therefore asks Git once per repository — once per common
//! directory, at the first *watched* registered anchor in registry order, whose interval becomes the
//! family's default — and adopts the verified linked checkouts the answer names. Adoption is
//! policy, not membership: a derived checkout is opened with `registered: false`, its own
//! `<checkout>/.sangkar/config.json` still decides its interval and can opt it out entirely, and
//! nothing derived ever enters [`Reconciler::records`], the registry or the daemon's state file.
//! Dropping the daemon drops the whole set, so a checkout that was never written down cannot outlive
//! the memory that adopted it.
//!
//! Why a registered root is decided before any listing: the registry is the explicit statement, so a
//! registered opt-out wins over a listing that proposes the same tree, and a checkout that is both
//! registered and linked is opened once, as registered, still carrying the bootstrap. Why a failed
//! listing is not an empty one: `Err` says the question could not be answered, so the checkouts the
//! last good answer justified stay watched for as long as each is still there and still says
//! `watch: true`; `Ok(vec![])` is an answer, and it removes that family's derived watchers.
//!
//! # What differs from the TypeScript, and why
//!
//! The watcher is `sangkar-index`'s [`WatchHandle`], driven through [`Watcher`] so a test can stand in
//! a recorder and count opens, stops and stats without a thread or a child. The factory that builds
//! the real one is [`worker_watchers`], which wraps `sangkar-index`'s own spawn seam and hands every
//! watcher it opens the one [`Scheduler`] it owns — so production and the daemon's integration test
//! go through the same worker entry point, and no two children of one daemon run at the same time.
//!
//! `tick` is synchronous and takes `&mut self`: the loop that owns it is one thread, so the
//! TypeScript's promise queue (two overlapping passes would both see "no watcher for root" and open
//! two) has nothing to serialise. A stop is likewise a `&mut self` call, and a later `tick` reports
//! nothing and creates nothing.
//!
//! [`Watcher::stop`] cannot fail in this port, so the TypeScript's `watcher.stop_failed` line has no
//! counterpart: `WatchHandle::stop` already swallows the polling thread's panic and only promises to
//! end.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use sangkar_core::config::{DATA_DIR_NAME, RepoDefaults};
use sangkar_core::log;
use sangkar_core::paths::same_path;
use sangkar_core::registry::{git_common_dir, linked_common_dir, read_registry};
use sangkar_core::repo_config::{
    RepoConfig, WATCH_INTERVAL_MAX_MS, WATCH_INTERVAL_MIN_MS, read_repo_config,
};
use sangkar_index::watch::{
    AcquireWorker, SpawnWorker, WatchHandle, WatchOptions, WatchStats, start_watch, worker_spawn,
};
use serde_json::Value;

use crate::scheduler::Scheduler;
use crate::types::RepoRecord;

// The verified linked checkouts of one repository, for the passes that adopt them. Public rather
// than crate-private for the reason the rest of this module is: nothing consumes it yet, and a
// dormant crate-private item is dead code to `-D warnings`, which would only buy a suppression.
pub mod worktrees;

/// The daemon's reconciliation period, consumed by the daemon's loop. This module has no timer.
pub const RECONCILE_INTERVAL_MS: u64 = 5_000;

/// The registry `sangkar.json` beside the pid file, spelled as `sangkar_core` spells it.
const REGISTRY_FILE: &str = "sangkar.json";

/// What one [`Reconciler::tick`] changed. Every list is in registry order, so two passes compare by
/// equality; a derived checkout is watched but is never a row, so its starts and stops are log lines
/// and not entries here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Roots with a live watcher after this pass, which is the invariant the daemon relies on.
    pub watched: Vec<String>,
    /// Watchers created by this pass, including the second half of a retune.
    pub started: Vec<String>,
    /// Watchers ended by this pass: retunes, opt-outs, vanished roots and de-registrations.
    pub stopped: Vec<String>,
    /// Registered roots whose directory is gone, so `status` can report them instead of watching.
    pub missing: Vec<String>,
    /// Registered roots deliberately not watched: `watch: false`, or a watcher that would not open.
    pub skipped: Vec<String>,
}

/// The subset of a running watcher this module drives, so a test can substitute a recorder.
///
/// `sangkar-index`'s [`WatchHandle`] is the only production implementation; both calls take `&self`
/// because a handle is shared state, not a value.
pub trait Watcher: Send {
    /// Ends the loop, kills a running child and joins the thread. Idempotent.
    fn stop(&self);

    /// The watcher's own counters as of this call, never the live object.
    fn stats(&self) -> WatchStats;
}

impl Watcher for WatchHandle {
    fn stop(&self) {
        WatchHandle::stop(self);
    }

    fn stats(&self) -> WatchStats {
        WatchHandle::stats(self)
    }
}

/// What the factory needs to open one watcher: the two roots, the resolved poll period, and the two
/// facts that separate a registration from an adoption.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatcherOptions {
    /// The working tree to watch, in the registry's spelling.
    pub repo_root: PathBuf,
    /// `<repo_root>/.sangkar`, so the watcher and the worker target one graph.
    pub data_dir: PathBuf,
    /// The interval this repository resolved to, already clamped to the contract's range.
    pub interval_ms: u64,
    /// Whether the registry names this checkout. Only a registered checkout has a row in the
    /// daemon's state file, so anything that records a run has to be able to tell the two apart and
    /// leave a derived checkout's facts in memory.
    pub registered: bool,
    /// Whether this checkout is a verified linked worktree — registered or derived, because a
    /// registered linked checkout wants the same bootstrap. A derived one is linked by construction:
    /// only a verified linked checkout is ever adopted.
    pub bootstrap_linked: bool,
}

/// The watcher factory seam: `sangkar-index`'s watcher in production ([`worker_watchers`]), a
/// recorder in a test. `Err` is a watcher that could not open, which the pass reports as `skipped`
/// and does not let abort the other repositories.
pub type OpenWatcher =
    Arc<dyn Fn(&WatcherOptions) -> Result<Box<dyn Watcher>, String> + Send + Sync>;

/// The production factory: `sangkar-index`'s poll loop, spawning `worker_cmd` for an index run.
///
/// `worker_cmd` is the command line the CLI resolves as `AppConfig::worker_cmd` (the `sangkar`
/// executable by default), and `worker_spawn` appends `worker --repo-root … --data-dir …` — so the
/// daemon and the `index` tool drive the same worker entry point, and a test can substitute a
/// script for it.
///
/// One [`Scheduler`] per factory, built here and cloned into every watcher's gate: two checkouts one
/// daemon opens — two registrations, or a registration and a checkout derived from it — queue against
/// the same slot, which is what keeps two children from writing two graphs at once. A second
/// `worker_watchers` call gets a second gate, so two daemons in one process (the integration suite
/// runs one per case) never serialise behind each other.
///
/// Each gate carries the role of the checkout it was opened for, because the queue's priority is a
/// fact of the checkout and not of the job: a refresh of a registered tree goes first, and a bootstrap
/// — or any job for a derived checkout — keeps arrival order behind it. `registered` and
/// `bootstrap_linked` are the policy decisions made per checkout in [`Reconciler::tick`]; both change
/// what the watcher does, so both are forwarded rather than re-derived in `sangkar-index`.
#[must_use]
pub fn worker_watchers(worker_cmd: Vec<OsString>) -> OpenWatcher {
    let scheduler = Scheduler::default();
    let spawn: SpawnWorker = worker_spawn(worker_cmd);
    Arc::new(move |options: &WatcherOptions| {
        // Cloned per open, so the gate outlives this closure call and is still the factory's own.
        let scheduler = scheduler.clone();
        let registered = options.registered;
        let acquire: AcquireWorker = Arc::new(move |target, kind, canceled| {
            scheduler.acquire(target, registered, kind, canceled)
        });
        Ok(Box::new(start_watch(&WatchOptions {
            repo_root: options.repo_root.clone(),
            data_dir: options.data_dir.clone(),
            interval_ms: Some(options.interval_ms),
            spawn: Some(Arc::clone(&spawn)),
            acquire: Some(acquire),
            bootstrap_linked: options.bootstrap_linked,
            ..WatchOptions::default()
        })) as Box<dyn Watcher>)
    })
}

/// How one checkout relates to the Git repository whose metadata it shares.
#[derive(Clone, Debug)]
struct Checkout {
    /// The repository's common directory: the family key, so two checkouts of one repository are one
    /// family and one listing.
    common: PathBuf,
    /// `true` for a verified linked worktree, `false` for the primary checkout. Not a proxy for
    /// "derived": a registered linked checkout wants the same bootstrap.
    linked: bool,
}

/// The Git facts one pass needs, behind a seam for the reason [`OpenWatcher`] is behind one: a test
/// must be able to present a family, a duplicate anchor and a listing failure without a `git` that
/// can be made to fail on cue, and no case may depend on the machine's Git.
trait Checkouts: Send + Sync {
    /// The repository `root` belongs to, or `None` when it is not a checkout.
    fn checkout(&self, root: &Path) -> Option<Checkout>;

    /// The verified linked checkouts of `common`, asked at `anchor`: [`worktrees::list_linked`]'s
    /// answer, whose `Err` is "the question could not be answered" — never "there are none".
    fn linked(&self, anchor: &Path, common: &Path) -> Result<Vec<PathBuf>, String>;
}

/// Production's [`Checkouts`]: Git, through the identity helpers [`sangkar_core::registry`] owns.
struct GitCheckouts;

impl Checkouts for GitCheckouts {
    fn checkout(&self, root: &Path) -> Option<Checkout> {
        // The linked question is asked first, because its answer is already the common directory and
        // a linked checkout would otherwise be asked twice. Both helpers test for `.git` before they
        // run `git`, so a tree that is not a repository costs one `stat` and no child process.
        if let Some(common) = linked_common_dir(root) {
            return Some(Checkout {
                common,
                linked: true,
            });
        }
        Some(Checkout {
            common: git_common_dir(root)?,
            linked: false,
        })
    }

    fn linked(&self, anchor: &Path, common: &Path) -> Result<Vec<PathBuf>, String> {
        worktrees::list_linked(anchor, common)
    }
}

/// What one pass decided one checkout should be watched with: the decision [`Reconciler::apply`]
/// copies into a watcher.
#[derive(Clone, Debug)]
struct Policy {
    /// The checkout root, canonical.
    root: PathBuf,
    /// The interval its own file resolved to, already clamped to the contract's range.
    interval_ms: u64,
    /// Whether the registry named it — the flag that keeps a derived checkout out of every row.
    registered: bool,
    /// Whether it is a verified linked worktree, and so wants the bootstrap.
    bootstrap_linked: bool,
    /// The repository it belongs to; `None` for a tree that is not a checkout, which anchors no
    /// family.
    family: Option<PathBuf>,
}

/// What a pass refused, one key per steady state: a root that is missing or opted out, or a family
/// whose listing could not be read.
#[derive(Debug, PartialEq, Eq, Hash)]
enum Refusal {
    Root(PathBuf),
    Family(PathBuf),
}

/// One live watcher and the policy it was opened under: the values a later pass compares, so
/// "nothing changed" is one comparison and every change is one stop followed by one start.
struct Entry {
    root: PathBuf,
    handle: Box<dyn Watcher>,
    interval_ms: u64,
    registered: bool,
    bootstrap_linked: bool,
    family: Option<PathBuf>,
}

impl Entry {
    /// Whether this watcher already runs `policy`, which is what keeps a steady state silent: a kept
    /// handle keeps its baseline and its failure streak.
    fn matches(&self, policy: &Policy) -> bool {
        let same_family = match (&self.family, &policy.family) {
            (None, None) => true,
            (Some(left), Some(right)) => same_path(left, right),
            _ => false,
        };
        self.interval_ms == policy.interval_ms
            && self.registered == policy.registered
            && self.bootstrap_linked == policy.bootstrap_linked
            && same_family
    }
}

/// The reconciler's whole memory. Built once per daemon start: the machine-level settings describe
/// the installation, so a change to them is a restart's business, while each repository's own file
/// is re-read on every pass.
pub struct Reconciler {
    /// `<home>/sangkar.json`, read once per pass.
    registry_path: PathBuf,
    /// What a repository inherits before its own `<dataDir>/config.json` speaks.
    repo_defaults: RepoDefaults,
    open: OpenWatcher,
    /// The Git facts a pass consults: production's [`GitCheckouts`], a recorder in a test.
    checkouts: Arc<dyn Checkouts>,
    /// Every live watcher — registered and derived — in the order it was opened, so a stop list is
    /// that order and a derived checkout is never mistaken for a row.
    live: Vec<Entry>,
    /// The refusals the *previous* pass logged, replaced by each pass's own set, so a steady state
    /// is one line per refusal and a recovery can warn again.
    refused: HashSet<Refusal>,
    /// Every registered root the last pass covered, in registry order: the rows a later `status`
    /// reads, and never a derived checkout.
    seen: Vec<String>,
    /// ISO-8601 of the last completed pass, stamped on every row [`Self::records`] answers.
    last_pass: Option<String>,
    /// `true` once [`Self::stop`] ran; a later pass reports nothing and creates nothing.
    stopped: bool,
}

impl Reconciler {
    /// A reconciler that has opened nothing. `home` is the installation's home, and `defaults` the
    /// machine values a repository inherits.
    #[must_use]
    pub fn new(home: &Path, repo_defaults: RepoDefaults, open: OpenWatcher) -> Self {
        Self {
            registry_path: home.join(REGISTRY_FILE),
            repo_defaults,
            open,
            checkouts: Arc::new(GitCheckouts),
            live: Vec::new(),
            refused: HashSet::new(),
            seen: Vec::new(),
            last_pass: None,
            stopped: false,
        }
    }

    /// One reconciliation: the registry and its repositories' listings against the live watchers.
    ///
    /// Registered roots are decided first, because the registry is the explicit statement; the
    /// derived half then asks each watched anchor's repository once and adopts what it verifies. A
    /// pass is atomic with respect to [`Self::stop`]: both take `&mut self`, and the daemon's loop is
    /// one thread, so a stop cannot land between a decision and the open that follows it — the reason
    /// the TypeScript needs a queue and a mid-tick flag, and this port needs neither.
    pub fn tick(&mut self) -> ReconcileReport {
        let mut report = ReconcileReport::default();
        if self.stopped {
            return report;
        }
        let at = iso8601_millis(now_millis());
        let registry = read_registry(&self.registry_path);
        let registered = canonical_roots(&registry.repos);
        let mut refused: HashSet<Refusal> = HashSet::new();

        let mut wanted = self.decide_registered(&registered, &at, &mut report, &mut refused);
        let registered_count = wanted.len();
        // Registered watchers first: the derived half builds only on anchors that are watching now,
        // so a root that would not open anchors nothing and a family without a live anchor has no
        // derived watchers either.
        self.apply(&wanted[..registered_count], &at, &mut report);
        let derived = self.decide_derived(&registered, &wanted[..registered_count], &mut refused);
        wanted.extend(derived);
        self.apply(&wanted[registered_count..], &at, &mut report);
        self.remove_unwanted(&wanted, &registered, &at, &mut report);

        // Registered rows only: a derived checkout is watched but it is not a registration, so it is
        // never a row — not in this report, not in `records()`, not in the state file.
        report.watched = registered
            .iter()
            .filter(|root| self.index_of(root).is_some())
            .map(|root| root.display().to_string())
            .collect();
        self.seen = registered
            .iter()
            .map(|root| root.display().to_string())
            .collect();
        self.refused = refused;
        self.last_pass = Some(at);
        report
    }

    /// The registered half: one policy per root the registry names, and the two refusals a registered
    /// root can earn without a watcher.
    fn decide_registered(
        &self,
        registered: &[PathBuf],
        at: &str,
        report: &mut ReconcileReport,
        refused: &mut HashSet<Refusal>,
    ) -> Vec<Policy> {
        let mut wanted = Vec::with_capacity(registered.len());
        for root in registered {
            let key = root.display().to_string();
            if !root.is_dir() {
                report.missing.push(key);
                self.note_refusal(
                    refused,
                    Refusal::Root(root.clone()),
                    "reconcile.repo_missing",
                    &[
                        ("repoRoot", text(&root.display().to_string())),
                        ("at", text(at)),
                    ],
                );
                continue;
            }

            // The repository's own file is re-read every pass, which is what makes a `watch: false`
            // or a retune visible without a restart.
            let data_dir = root.join(DATA_DIR_NAME);
            let config = read_repo_config(root, Some(&data_dir), self.repo_defaults);
            if !config.watch {
                report.skipped.push(key);
                self.note_refusal(
                    refused,
                    Refusal::Root(root.clone()),
                    "reconcile.watch_off",
                    &[
                        ("repoRoot", text(&root.display().to_string())),
                        ("at", text(at)),
                        ("watchIntervalMs", Value::from(config.watch_interval_ms)),
                    ],
                );
                continue;
            }

            let checkout = self.checkouts.checkout(root);
            wanted.push(Policy {
                root: root.clone(),
                interval_ms: config
                    .watch_interval_ms
                    .clamp(WATCH_INTERVAL_MIN_MS, WATCH_INTERVAL_MAX_MS),
                registered: true,
                bootstrap_linked: checkout.as_ref().is_some_and(|checkout| checkout.linked),
                family: checkout.map(|checkout| checkout.common),
            });
        }
        wanted
    }

    /// The derived half: one listing per repository that has a watched registered anchor, and one
    /// policy per verified checkout that listing names.
    ///
    /// `registered` is every root the registry names — including the ones the pass refused, because a
    /// registered checkout that would not open is skipped and never quietly re-adopted as derived —
    /// and `anchors` is the registered policies that opened.
    fn decide_derived(
        &self,
        registered: &[PathBuf],
        anchors: &[Policy],
        refused: &mut HashSet<Refusal>,
    ) -> Vec<Policy> {
        let mut derived: Vec<Policy> = Vec::new();
        // One scan per family, asked at the first watched registered anchor in registry order, whose
        // interval is the family's default: a derived checkout inherits the policy the operator gave
        // the checkout they registered, not the machine default.
        let mut families: Vec<(PathBuf, PathBuf, u64)> = Vec::new();
        for policy in anchors {
            let Some(index) = self.index_of(&policy.root) else {
                continue;
            };
            let Some(family) = &policy.family else {
                continue;
            };
            let entry = &self.live[index];
            if !entry.registered {
                continue;
            }
            if !families.iter().any(|(known, ..)| same_path(known, family)) {
                families.push((family.clone(), policy.root.clone(), entry.interval_ms));
            }
        }

        for (family, anchor, default_ms) in families {
            // The family's default is the anchor's resolved interval: a derived checkout that says
            // nothing inherits the policy of the checkout the operator registered, not the machine
            // value a repository outside any family would get.
            let defaults = RepoDefaults {
                watch_interval_ms: default_ms,
                ..self.repo_defaults
            };
            match self.checkouts.linked(&anchor, &family) {
                Ok(candidates) => {
                    for candidate in candidates {
                        // A registered checkout is already decided, and a spelling of one already
                        // accepted is the same tree: one watcher, never two.
                        if registered_root(registered, &candidate)
                            || wanted_root(&derived, &candidate)
                        {
                            continue;
                        }
                        // `list_linked` canonicalises, which is also its existence test, so a
                        // candidate whose directory left between the scan and this line is a tree
                        // that cannot be watched now.
                        if !candidate.is_dir() {
                            self.note_refusal(
                                refused,
                                Refusal::Root(candidate.clone()),
                                "reconcile.derived_refused",
                                &[
                                    ("repoRoot", text(&candidate.display().to_string())),
                                    ("reason", text("missing")),
                                ],
                            );
                            continue;
                        }
                        let config = self.checkout_config(&candidate, defaults);
                        if !config.watch {
                            self.note_refusal(
                                refused,
                                Refusal::Root(candidate.clone()),
                                "reconcile.derived_refused",
                                &[
                                    ("repoRoot", text(&candidate.display().to_string())),
                                    ("reason", text("watch_off")),
                                ],
                            );
                            continue;
                        }
                        derived.push(Policy {
                            root: candidate,
                            interval_ms: config
                                .watch_interval_ms
                                .clamp(WATCH_INTERVAL_MIN_MS, WATCH_INTERVAL_MAX_MS),
                            registered: false,
                            bootstrap_linked: true,
                            family: Some(family.clone()),
                        });
                    }
                }
                Err(message) => {
                    self.note_refusal(
                        refused,
                        Refusal::Family(family.clone()),
                        "reconcile.derived_listing_failed",
                        &[
                            ("family", text(&family.display().to_string())),
                            ("anchor", text(&anchor.display().to_string())),
                            ("message", text(&message)),
                        ],
                    );
                    // A listing that could not be read says nothing about which checkouts exist. It
                    // must not tear down what the last good listing justified, and it must not
                    // invent a candidate either: each target of this family is re-asked its own
                    // questions — is it still there, does it still say `watch` — and kept only when
                    // both answers are yes.
                    let retained: Vec<PathBuf> = self
                        .live
                        .iter()
                        .filter(|entry| !entry.registered)
                        .filter(|entry| {
                            entry
                                .family
                                .as_ref()
                                .is_some_and(|known| same_path(known, &family))
                        })
                        .map(|entry| entry.root.clone())
                        .collect();
                    for root in retained {
                        if registered_root(registered, &root) || wanted_root(&derived, &root) {
                            continue;
                        }
                        if !root.is_dir() {
                            continue;
                        }
                        let config = self.checkout_config(&root, defaults);
                        if !config.watch {
                            continue;
                        }
                        derived.push(Policy {
                            root,
                            interval_ms: config
                                .watch_interval_ms
                                .clamp(WATCH_INTERVAL_MIN_MS, WATCH_INTERVAL_MAX_MS),
                            registered: false,
                            bootstrap_linked: true,
                            family: Some(family.clone()),
                        });
                    }
                }
            }
        }
        derived
    }

    /// A checkout's own settings, from exactly `<checkout>/.sangkar`: the watcher and the worker name
    /// one graph, and no other file may retune a tree the registry never named.
    fn checkout_config(&self, root: &Path, defaults: RepoDefaults) -> RepoConfig {
        read_repo_config(root, Some(&root.join(DATA_DIR_NAME)), defaults)
    }

    /// Makes the live watchers match the policies of one half of the pass: keeps a watcher that
    /// already runs its policy, otherwise stops the old one before opening exactly one new one.
    fn apply(&mut self, wanted: &[Policy], at: &str, report: &mut ReconcileReport) {
        for policy in wanted {
            let key = policy.root.display().to_string();
            if let Some(index) = self.index_of(&policy.root) {
                if self.live[index].matches(policy) {
                    // Unchanged: the running watcher keeps its baseline and its failure streak.
                    continue;
                }
                if policy.registered {
                    let opened_with = self.live[index].interval_ms;
                    let reason = if opened_with == policy.interval_ms {
                        "membership"
                    } else {
                        "interval"
                    };
                    log::info(
                        "reconcile.watcher_retuned",
                        &[
                            ("repoRoot", text(&key)),
                            ("fromMs", Value::from(opened_with)),
                            ("toMs", Value::from(policy.interval_ms)),
                            ("reason", text(reason)),
                        ],
                    );
                }
                // Stop before start: two watchers must never target one graph, and a failed open
                // must not leave the old one running either.
                self.end(&policy.root);
                if policy.registered {
                    report.stopped.push(key.clone());
                } else {
                    log::info(
                        "reconcile.derived_stopped",
                        &[
                            ("repoRoot", text(&key)),
                            ("reason", text("policy")),
                            ("at", text(at)),
                        ],
                    );
                }
            }
            // Cloned out of `self` so the open borrows no field while the entry list grows.
            let open = Arc::clone(&self.open);
            match open(&WatcherOptions {
                repo_root: policy.root.clone(),
                data_dir: policy.root.join(DATA_DIR_NAME),
                interval_ms: policy.interval_ms,
                registered: policy.registered,
                bootstrap_linked: policy.bootstrap_linked,
            }) {
                Ok(handle) => {
                    self.live.push(Entry {
                        root: policy.root.clone(),
                        handle,
                        interval_ms: policy.interval_ms,
                        registered: policy.registered,
                        bootstrap_linked: policy.bootstrap_linked,
                        family: policy.family.clone(),
                    });
                    if policy.registered {
                        report.started.push(key);
                    } else {
                        log::info(
                            "reconcile.derived_started",
                            &[
                                ("repoRoot", text(&policy.root.display().to_string())),
                                ("intervalMs", Value::from(policy.interval_ms)),
                                ("at", text(at)),
                            ],
                        );
                    }
                }
                Err(message) => {
                    // One tree that cannot be watched is not a reason to stop serving the others.
                    if policy.registered {
                        report.skipped.push(key.clone());
                    }
                    log::error(
                        if policy.registered {
                            "reconcile.open_failed"
                        } else {
                            "reconcile.derived_open_failed"
                        },
                        &[("repoRoot", text(&key)), ("message", text(&message))],
                    );
                }
            }
        }
    }

    /// Ends every watcher this pass no longer wants, last, so a checkout that left one wanted set has
    /// already had its chance to enter another: a tree is never stopped and immediately reopened.
    fn remove_unwanted(
        &mut self,
        wanted: &[Policy],
        registered: &[PathBuf],
        at: &str,
        report: &mut ReconcileReport,
    ) {
        let unwanted: Vec<(PathBuf, bool)> = self
            .live
            .iter()
            .filter(|entry| !wanted_root(wanted, &entry.root))
            .map(|entry| (entry.root.clone(), entry.registered))
            .collect();
        for (root, was_registered) in unwanted {
            self.end(&root);
            let key = root.display().to_string();
            if was_registered {
                // A root the registry dropped and a root the registry keeps but the policy refused
                // are different events: the second already said `repo_missing` or `watch_off` in
                // this pass, and calling it "unregistered" would be a lie.
                if !registered_root(registered, &root) {
                    log::info(
                        "reconcile.unregistered",
                        &[("repoRoot", text(&key)), ("at", text(at))],
                    );
                }
                report.stopped.push(key);
            } else {
                let reason = self.departure(&root);
                log::info(
                    "reconcile.derived_stopped",
                    &[
                        ("repoRoot", text(&key)),
                        ("reason", text(reason)),
                        ("at", text(at)),
                    ],
                );
            }
        }
    }

    /// Why a derived watcher the pass did not want ended, in the words of its one log line: the
    /// reason is what tells a retune apart from a checkout that left the listing.
    fn departure(&self, root: &Path) -> &'static str {
        if !root.is_dir() {
            return "missing";
        }
        if !self.checkout_config(root, self.repo_defaults).watch {
            return "watch_off";
        }
        "unlisted"
    }

    /// Ends every watcher and clears the refusal memory. A later [`Self::tick`] answers an empty
    /// report and opens nothing.
    pub fn stop(&mut self) {
        self.stopped = true;
        let live = std::mem::take(&mut self.live);
        self.refused.clear();
        self.seen.clear();
        for entry in live {
            entry.handle.stop();
        }
    }

    /// The rows a `status` reads after this pass: one per root the pass covered, in registry order.
    ///
    /// `last_run` is the pass's own timestamp — that is what the field means — and `last_exit` is the
    /// last index run the watcher reported, absent for a root with no live watcher (`watch: false`, a
    /// vanished tree, one that would not open). `generation` is left absent on purpose: it lives in
    /// the published graph's `meta`, and the daemon does not open `graph.db` — the process split keeps
    /// the writer in one process, and a per-pass read of every registered graph would contend with it.
    #[must_use]
    pub fn records(&self) -> Vec<RepoRecord> {
        let Some(at) = self.last_pass.clone() else {
            return Vec::new();
        };
        self.seen
            .iter()
            .map(|root| RepoRecord {
                root: root.clone(),
                last_run: Some(at.clone()),
                last_exit: self
                    .index_of(Path::new(root))
                    .and_then(|index| self.live[index].handle.stats().last_exit_code),
                generation: None,
            })
            .collect()
    }

    /// The position of `root`'s watcher, or `None` when it has none. Compared the way the filesystem
    /// compares, so a second spelling of one tree is one watcher.
    fn index_of(&self, root: &Path) -> Option<usize> {
        self.live
            .iter()
            .position(|entry| same_path(&entry.root, root))
    }

    /// Ends `root`'s watcher, if it has one. The caller records what the stop means, because a stop
    /// is a row for a registered root and a log line for a derived one.
    fn end(&mut self, root: &Path) {
        let Some(index) = self.index_of(root) else {
            return;
        };
        let entry = self.live.remove(index);
        entry.handle.stop();
    }

    /// Logs a refusal once per steady state: `next` becomes the next pass's `refused`, so a root or
    /// family that stays refused is one line and one that recovers can warn again when it refuses
    /// anew.
    fn note_refusal(
        &self,
        next: &mut HashSet<Refusal>,
        refusal: Refusal,
        msg: &str,
        fields: &[(&str, Value)],
    ) {
        if !self.refused.contains(&refusal) {
            log::warn(msg, fields);
        }
        next.insert(refusal);
    }
}

/// The registry's roots, canonical and deduplicated: one tree is one watcher, whichever spelling the
/// file used. [`read_registry`] already canonicalises and deduplicates by bytes; this second pass
/// compares the way the filesystem does, which is what folds `C:\Repo` and `c:\repo` into one entry.
fn canonical_roots(repos: &[PathBuf]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::with_capacity(repos.len());
    for root in repos {
        if !roots.iter().any(|known| same_path(known, root)) {
            roots.push(root.clone());
        }
    }
    roots
}

/// Whether the registry names `root`, comparing spellings rather than bytes: a candidate that is
/// registered already has a policy, and one that refused keeps that refusal instead of becoming a
/// derived watcher behind the operator's back.
fn registered_root(registered: &[PathBuf], root: &Path) -> bool {
    registered.iter().any(|known| same_path(known, root))
}

/// Whether `wanted` already names `root`, comparing spellings rather than bytes: a candidate listed
/// twice, or listed under another spelling of a registered root, is one watcher.
fn wanted_root(wanted: &[Policy], root: &Path) -> bool {
    wanted.iter().any(|policy| same_path(&policy.root, root))
}

/// A JSON string field, spelled once so every log line in this module builds it the same way.
fn text(value: &str) -> Value {
    Value::String(value.to_owned())
}

/// Milliseconds since the UNIX epoch — the unit a JavaScript date is an integer count of.
fn now_millis() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(elapsed) => i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX),
        // A host clock set before 1970 is not a state this tool supports; the epoch keeps the
        // arithmetic well defined instead of wrapping around it.
        Err(_) => 0,
    }
}

/// `new Date(millis).toISOString()`: UTC, `YYYY-MM-DDTHH:MM:SS.sssZ`, milliseconds always present.
///
/// The same bytes `sangkar_core::log` writes for a line's `ts` and `pidlock` writes for
/// `startedAt`; both keep their formatter private, so this module states the one format it needs
/// rather than reaching into another module's internals.
fn iso8601_millis(millis: i64) -> String {
    let seconds = millis.div_euclid(1_000);
    let subsecond = millis.rem_euclid(1_000);
    let (year, month, day) = civil_from_days(seconds.div_euclid(86_400));
    let second_of_day = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (
        second_of_day / 3_600,
        second_of_day % 3_600 / 60,
        second_of_day % 60,
    );
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{subsecond:03}Z")
}

/// Howard Hinnant's `civil_from_days`: the proleptic Gregorian date for a day count since
/// 1970-01-01.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted / 146_097
    } else {
        (shifted - 146_096) / 146_097
    };
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use sangkar_core::config::{DEFAULT_REPO_DEFAULTS, RepoDefaults};
    use sangkar_core::paths::same_path;
    use sangkar_core::registry::{REGISTRY_VERSION, Registry, write_registry};
    use sangkar_index::watch::{Detector, WatchStats};

    use super::{
        Checkout, Checkouts, OpenWatcher, Reconciler, Watcher, WatcherOptions, iso8601_millis,
    };

    /// A watcher that records how often it was stopped, so "unchanged means untouched" is a count and
    /// not an inference from a log line.
    struct Stub {
        stops: Arc<AtomicUsize>,
        stats: WatchStats,
    }

    impl Watcher for Stub {
        fn stop(&self) {
            self.stops.fetch_add(1, Ordering::Relaxed);
        }

        fn stats(&self) -> WatchStats {
            self.stats
        }
    }

    /// The factory seam a test needs: what was asked for, and a handle per open.
    #[derive(Clone, Default)]
    struct Spy {
        opened: Arc<Mutex<Vec<WatcherOptions>>>,
        stops: Arc<Mutex<Vec<Arc<AtomicUsize>>>>,
    }

    impl Spy {
        fn factory(&self) -> OpenWatcher {
            let opened = Arc::clone(&self.opened);
            let stops = Arc::clone(&self.stops);
            Arc::new(move |options: &WatcherOptions| {
                let counter = Arc::new(AtomicUsize::new(0));
                opened.lock().expect("the open list").push(options.clone());
                stops
                    .lock()
                    .expect("the stop list")
                    .push(Arc::clone(&counter));
                Ok(Box::new(Stub {
                    stops: counter,
                    stats: WatchStats {
                        last_exit_code: Some(0),
                        detector: Some(Detector::Mtime),
                        ..WatchStats::default()
                    },
                }) as Box<dyn Watcher>)
            })
        }

        fn opened(&self) -> Vec<WatcherOptions> {
            self.opened.lock().expect("the open list").clone()
        }

        /// How often each opened watcher was stopped, in open order.
        fn stop_counts(&self) -> Vec<usize> {
            self.stops
                .lock()
                .expect("the stop list")
                .iter()
                .map(|counter| counter.load(Ordering::Relaxed))
                .collect()
        }
    }

    /// Complete repository files, so a read never warns about a key the fixture left out.
    const FULL_CONFIG_3000: &str = r#"{"watch":true,"watch_interval":3000,"telemetry":true}"#;
    const FULL_CONFIG_4000: &str = r#"{"watch":true,"watch_interval":4000,"telemetry":true}"#;
    const FULL_CONFIG_5000: &str = r#"{"watch":true,"watch_interval":5000,"telemetry":true}"#;
    const PAUSED_CONFIG: &str = r#"{"watch":false,"watch_interval":5000,"telemetry":false}"#;

    /// What a case says Git knows: one family per checkout and one answer per family's listing.
    ///
    /// The recorder for the checkout seam, beside [`Spy`] for the watcher seam. A case can present
    /// two checkouts of one repository, a listing that could not be read and a listing that was read
    /// and was empty — without a real `git` and without depending on the machine's Git.
    #[derive(Clone, Default)]
    struct CheckoutSpy {
        families: Arc<Mutex<Vec<(PathBuf, Checkout)>>>,
        listings: Arc<Mutex<Vec<(PathBuf, Listing)>>>,
        scans: Arc<Mutex<Vec<PathBuf>>>,
    }

    /// A family's listing as a case states it. `Unreadable` is the `Err` that must never collapse
    /// into "this repository has no linked checkouts".
    #[derive(Clone)]
    enum Listing {
        /// The verified checkouts Git answered with.
        Linked(Vec<PathBuf>),
        /// A listing that could not be read or could not be understood.
        Unreadable,
    }

    impl CheckoutSpy {
        /// `root` belongs to the family `common`, as a linked worktree when `linked`.
        fn family(self, root: &Path, common: &Path, linked: bool) -> Self {
            self.families.lock().expect("the family list").push((
                root.to_path_buf(),
                Checkout {
                    common: common.to_path_buf(),
                    linked,
                },
            ));
            self
        }

        /// The answer [`Checkouts::linked`] gives for `common`.
        fn listing(self, common: &Path, listing: Listing) -> Self {
            self.listings
                .lock()
                .expect("the listing list")
                .push((common.to_path_buf(), listing));
            self
        }

        /// The answer for `common` from the next pass on.
        fn set_listing(&self, common: &Path, listing: Listing) {
            let mut listings = self.listings.lock().expect("the listing list");
            match listings
                .iter_mut()
                .find(|(known, _)| same_path(known, common))
            {
                Some((_, slot)) => *slot = listing,
                None => listings.push((common.to_path_buf(), listing)),
            }
        }

        /// Every family scanned, in the order the pass asked.
        fn scans(&self) -> Vec<PathBuf> {
            self.scans.lock().expect("the scan list").clone()
        }
    }

    impl Checkouts for CheckoutSpy {
        fn checkout(&self, root: &Path) -> Option<Checkout> {
            self.families
                .lock()
                .expect("the family list")
                .iter()
                .find(|(known, _)| same_path(known, root))
                .map(|(_, checkout)| checkout.clone())
        }

        fn linked(&self, _anchor: &Path, common: &Path) -> Result<Vec<PathBuf>, String> {
            self.scans
                .lock()
                .expect("the scan list")
                .push(common.to_path_buf());
            match self
                .listings
                .lock()
                .expect("the listing list")
                .iter()
                .find(|(known, _)| same_path(known, common))
            {
                Some((_, Listing::Linked(paths))) => Ok(paths.clone()),
                Some((_, Listing::Unreadable)) => Err("the listing could not be read".to_owned()),
                None => Err("no listing was staged for this family".to_owned()),
            }
        }
    }

    /// A temp home removed on drop, named uniquely so cases and runs never share a registry.
    struct Home(PathBuf);

    impl Home {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "sangkar-reconcile-{label}-{}-{unique}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("a temp home");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }

        /// A repository directory with an optional on-disk config, in its absolute spelling.
        fn repo(&self, name: &str, config: Option<&str>) -> PathBuf {
            let root = self.0.join(name);
            fs::create_dir_all(&root).expect("a repo dir");
            if let Some(config) = config {
                let data_dir = root.join(".sangkar");
                fs::create_dir_all(&data_dir).expect("a data dir");
                fs::write(data_dir.join("config.json"), config).expect("a repo config");
            }
            root
        }

        fn registry(&self, roots: &[PathBuf]) {
            let registry = Registry {
                version: REGISTRY_VERSION,
                repos: roots.to_vec(),
            };
            write_registry(&self.0.join("sangkar.json"), &registry).expect("a registry");
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn reconciler(home: &Home, spy: &Spy) -> Reconciler {
        let defaults: RepoDefaults = DEFAULT_REPO_DEFAULTS;
        Reconciler::new(home.path(), defaults, spy.factory())
    }

    /// A reconciler whose checkout seam is the case's own, so no reconciliation case depends on the
    /// machine's Git.
    fn reconciler_with(home: &Home, spy: &Spy, checkouts: &CheckoutSpy) -> Reconciler {
        let mut reconciler = reconciler(home, spy);
        reconciler.checkouts = Arc::new(checkouts.clone());
        reconciler
    }

    /// The (root, intervalMs, registered, bootstrapLinked) shape of every open, so one assertion
    /// states the whole policy the factory was asked for.
    fn opened_shapes(spy: &Spy) -> Vec<(String, u64, bool, bool)> {
        spy.opened()
            .iter()
            .map(|options| {
                (
                    options.repo_root.display().to_string(),
                    options.interval_ms,
                    options.registered,
                    options.bootstrap_linked,
                )
            })
            .collect()
    }

    /// The same shape, written from fixture paths.
    fn shapes(expected: &[(&PathBuf, u64, bool, bool)]) -> Vec<(String, u64, bool, bool)> {
        expected
            .iter()
            .map(|(root, interval_ms, registered, bootstrap_linked)| {
                (
                    root.display().to_string(),
                    *interval_ms,
                    *registered,
                    *bootstrap_linked,
                )
            })
            .collect()
    }

    fn roots(paths: &[&PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|path| path.display().to_string())
            .collect()
    }

    /// One pass opens exactly one watcher per watched root at that repository's own interval, and a
    /// second pass leaves every handle alone — the no-restart rule, proven by a zero stop count.
    #[test]
    fn one_pass_opens_one_watcher_per_root_and_a_quiet_pass_touches_nothing() {
        let home = Home::new("open");
        let alpha = home.repo("alpha", None);
        let beta = home.repo("beta", Some(FULL_CONFIG_4000));
        home.registry(&[alpha.clone(), beta.clone()]);
        let spy = Spy::default();
        let mut reconciler = reconciler(&home, &spy);

        let first = reconciler.tick();

        assert_eq!(first.started, roots(&[&alpha, &beta]));
        assert_eq!(first.watched, roots(&[&alpha, &beta]));
        assert!(first.stopped.is_empty());
        assert_eq!(
            spy.opened()
                .iter()
                .map(|options| options.interval_ms)
                .collect::<Vec<u64>>(),
            vec![2_000, 4_000],
            "the machine default and the repository's own file, each as read"
        );
        assert_eq!(
            spy.opened()[0].data_dir,
            alpha.join(".sangkar"),
            "the watcher and the worker name one graph"
        );

        let second = reconciler.tick();
        assert!(second.started.is_empty(), "a quiet pass restarts nothing");
        assert!(second.stopped.is_empty());
        assert_eq!(second.watched, first.watched);
        assert_eq!(spy.opened().len(), 2, "two watchers, never a third");
        assert_eq!(spy.stop_counts(), vec![0, 0], "unchanged means untouched");
    }

    /// A raised interval restarts only that repository, and the pass reports it as both stopped and
    /// started because both happened.
    #[test]
    fn a_retuned_interval_restarts_only_that_root() {
        let home = Home::new("retune");
        let alpha = home.repo("alpha", None);
        let beta = home.repo("beta", Some(FULL_CONFIG_4000));
        home.registry(&[alpha.clone(), beta.clone()]);
        let spy = Spy::default();
        let mut reconciler = reconciler(&home, &spy);
        reconciler.tick();

        fs::write(beta.join(".sangkar").join("config.json"), FULL_CONFIG_5000)
            .expect("a retuned repo config");
        let retuned = reconciler.tick();

        assert_eq!(retuned.stopped, roots(&[&beta]));
        assert_eq!(retuned.started, roots(&[&beta]));
        assert_eq!(retuned.watched, roots(&[&alpha, &beta]));
        assert_eq!(
            spy.stop_counts(),
            vec![0, 1, 0],
            "only beta's first handle ended; the retuned one is its own"
        );
        assert_eq!(spy.opened().len(), 3);
        assert_eq!(spy.opened()[2].interval_ms, 5_000);
    }

    /// A root the operator turned off, one whose directory is gone and one dropped from the registry
    /// are each stopped and reported, and a steady refusal is logged once rather than every pass.
    #[test]
    fn watch_off_missing_and_unregistered_roots_are_reported_and_stopped() {
        let home = Home::new("ladder");
        let quiet = home.repo("quiet", Some(PAUSED_CONFIG));
        let gone = home.path().join("gone");
        let loud = home.repo("loud", None);
        home.registry(&[quiet.clone(), gone.clone(), loud.clone()]);
        let spy = Spy::default();
        let mut reconciler = reconciler(&home, &spy);

        let first = reconciler.tick();
        assert_eq!(first.skipped, roots(&[&quiet]));
        assert_eq!(first.missing, roots(&[&gone]));
        assert_eq!(first.started, roots(&[&loud]));
        assert_eq!(first.watched, roots(&[&loud]));
        assert_eq!(spy.opened().len(), 1, "an opt-out never opens a watcher");

        let second = reconciler.tick();
        assert_eq!(second.skipped, first.skipped);
        assert_eq!(second.missing, first.missing);
        assert!(second.started.is_empty());

        home.registry(&[quiet]);
        let dropped = reconciler.tick();
        assert_eq!(dropped.stopped, roots(&[&loud]));
        assert!(dropped.watched.is_empty());
        assert_eq!(spy.stop_counts(), vec![1]);
    }

    /// A watcher that will not open is skipped and logged, and the rest of the pass still runs.
    #[test]
    fn a_watcher_that_will_not_open_does_not_abort_the_pass() {
        let home = Home::new("refused-open");
        let broken = home.repo("broken", None);
        let fine = home.repo("fine", None);
        home.registry(&[broken.clone(), fine.clone()]);
        let open: OpenWatcher = Arc::new(move |options: &WatcherOptions| {
            if options.repo_root.ends_with("broken") {
                return Err("no thread".to_owned());
            }
            Ok(Box::new(Stub {
                stops: Arc::new(AtomicUsize::new(0)),
                stats: WatchStats::default(),
            }) as Box<dyn Watcher>)
        });
        let mut reconciler = Reconciler::new(home.path(), DEFAULT_REPO_DEFAULTS, open);

        let report = reconciler.tick();

        assert_eq!(report.skipped, roots(&[&broken]));
        assert_eq!(report.started, roots(&[&fine]));
        assert_eq!(report.watched, roots(&[&fine]));
    }

    /// What a stopped reconciler answers: nothing watched, nothing opened, nothing stamped.
    #[test]
    fn a_stopped_reconciler_opens_nothing_and_records_nothing() {
        let home = Home::new("stopped");
        let alpha = home.repo("alpha", None);
        home.registry(&[alpha]);
        let spy = Spy::default();
        let mut reconciler = reconciler(&home, &spy);
        reconciler.tick();

        reconciler.stop();
        let after = reconciler.tick();

        assert_eq!(after, super::ReconcileReport::default());
        assert_eq!(spy.opened().len(), 1, "stop opens nothing new");
        assert_eq!(spy.stop_counts(), vec![1], "stop ends the watcher once");
        assert!(reconciler.records().is_empty());
    }

    /// The rows a `status` reads: one per covered root, the pass timestamp, and the watcher's last
    /// exit code where one exists.
    #[test]
    fn the_records_carry_the_pass_time_and_the_last_exit_code() {
        let home = Home::new("records");
        let quiet = home.repo("quiet", Some(PAUSED_CONFIG));
        let loud = home.repo("loud", None);
        home.registry(&[quiet.clone(), loud.clone()]);
        let spy = Spy::default();
        let mut reconciler = reconciler(&home, &spy);
        reconciler.tick();

        let records = reconciler.records();

        assert_eq!(
            records
                .iter()
                .map(|record| record.root.clone())
                .collect::<Vec<String>>(),
            roots(&[&quiet, &loud])
        );
        assert!(
            records[0]
                .last_run
                .as_deref()
                .is_some_and(|at| at.ends_with('Z')),
            "the pass stamps an ISO-8601 instant: {:?}",
            records[0].last_run
        );
        assert_eq!(records[0].last_exit, None, "an opt-out has no run");
        assert_eq!(records[1].last_exit, Some(0), "the watcher's last run");
        assert_eq!(records[1].generation, None, "the daemon reads no graph");
    }

    /// The formatter this module borrowed for `last_run`, checked against the values
    /// `sangkar_core::log` is tested with — the same `toISOString()` bytes.
    #[test]
    fn the_pass_timestamp_is_the_iso_string_the_pid_lock_writes() {
        let cases: [(i64, &str); 4] = [
            (0, "1970-01-01T00:00:00.000Z"),
            (-1, "1969-12-31T23:59:59.999Z"),
            (1_709_210_096_789, "2024-02-29T12:34:56.789Z"),
            (1_767_225_600_000, "2026-01-01T00:00:00.000Z"),
        ];
        for (millis, expected) in cases {
            assert_eq!(iso8601_millis(millis), expected, "millis {millis}");
        }
    }

    /// One tree is one watcher and one repository is one listing: a second spelling of a registered
    /// root adds nothing, and two registered checkouts of one repository are one family.
    #[test]
    fn duplicate_anchors_share_one_watcher_and_one_family_listing() {
        let home = Home::new("duplicate");
        let main = home.repo("main", None);
        let sibling = home.repo("sibling", None);
        let derived = home.repo("derived", None);
        let family = home.path().join("shared-git-dir");
        // The registry names `main` twice, in two spellings of one directory, and `sibling` is a
        // second checkout of the same repository.
        home.registry(&[main.clone(), main.join("."), sibling.clone()]);
        let checkouts = CheckoutSpy::default()
            .family(&main, &family, false)
            .family(&sibling, &family, false)
            .listing(&family, Listing::Linked(vec![derived.clone()]));
        let spy = Spy::default();
        let mut reconciler = reconciler_with(&home, &spy, &checkouts);

        let report = reconciler.tick();

        assert_eq!(report.watched, roots(&[&main, &sibling]));
        assert_eq!(
            opened_shapes(&spy),
            shapes(&[
                (&main, 2_000, true, false),
                (&sibling, 2_000, true, false),
                (&derived, 2_000, false, true),
            ]),
            "one watcher per checkout, never two for one tree"
        );
        assert_eq!(
            checkouts.scans(),
            vec![family],
            "one repository, one listing"
        );
    }

    /// A registered checkout that turned watching off is watched neither as a registration nor as a
    /// derived checkout, even when a listing proposes it.
    #[test]
    fn a_registered_opt_out_wins_over_a_listing_that_names_it() {
        let home = Home::new("opt-out");
        let anchor = home.repo("anchor", None);
        let paused = home.repo("paused", Some(PAUSED_CONFIG));
        let derived = home.repo("derived", None);
        let family = home.path().join("shared-git-dir");
        home.registry(&[anchor.clone(), paused.clone()]);
        let checkouts = CheckoutSpy::default()
            .family(&anchor, &family, false)
            .family(&paused, &family, true)
            .listing(
                &family,
                Listing::Linked(vec![paused.clone(), derived.clone()]),
            );
        let spy = Spy::default();
        let mut reconciler = reconciler_with(&home, &spy, &checkouts);

        let report = reconciler.tick();

        assert_eq!(report.skipped, roots(&[&paused]));
        assert_eq!(
            opened_shapes(&spy),
            shapes(&[
                (&anchor, 2_000, true, false),
                (&derived, 2_000, false, true),
            ]),
            "the registered opt-out is never opened, and the listing does not reopen it as derived"
        );
    }

    /// A registered checkout whose watcher will not open is skipped, and a listing that names it does
    /// not quietly adopt it as derived: one tree has one policy, and the registry's is it.
    #[test]
    fn a_registered_root_that_will_not_open_is_not_adopted_as_derived() {
        let home = Home::new("refused-anchor");
        let anchor = home.repo("anchor", None);
        let broken = home.repo("broken", None);
        let family = home.path().join("shared-git-dir");
        home.registry(&[anchor.clone(), broken.clone()]);
        // One family, so the anchor's listing still runs while the sibling's registered open fails.
        let checkouts = CheckoutSpy::default()
            .family(&anchor, &family, false)
            .family(&broken, &family, true)
            .listing(
                &family,
                Listing::Linked(vec![anchor.clone(), broken.clone()]),
            );
        let spy = Spy::default();
        let recording = spy.factory();
        let open: OpenWatcher = Arc::new(move |options: &WatcherOptions| {
            // Only the registered open of `broken` fails: a derived one for the same tree would
            // succeed, which is what makes "never re-opened as derived" observable.
            if options.registered && options.repo_root.ends_with("broken") {
                return Err("no thread".to_owned());
            }
            recording(options)
        });
        let mut reconciler = Reconciler::new(home.path(), DEFAULT_REPO_DEFAULTS, open);
        reconciler.checkouts = Arc::new(checkouts.clone());

        let report = reconciler.tick();

        assert_eq!(report.skipped, roots(&[&broken]));
        assert_eq!(
            opened_shapes(&spy),
            shapes(&[(&anchor, 2_000, true, false)]),
            "a refused registration is not re-opened as a derived watcher"
        );
    }

    /// A derived checkout's own file sets its interval over the anchor's default and can opt it out
    /// entirely; changing the interval later replaces exactly that watcher.
    #[test]
    fn a_derived_checkout_sets_its_own_interval_and_a_change_restarts_only_it() {
        let home = Home::new("derived-retune");
        let anchor = home.repo("anchor", Some(FULL_CONFIG_5000));
        let tuned = home.repo("tuned", Some(FULL_CONFIG_4000));
        let inherits = home.repo("inherits", None);
        let paused = home.repo("paused", Some(PAUSED_CONFIG));
        let family = home.path().join("shared-git-dir");
        home.registry(std::slice::from_ref(&anchor));
        let checkouts = CheckoutSpy::default()
            .family(&anchor, &family, false)
            .listing(
                &family,
                Listing::Linked(vec![tuned.clone(), inherits.clone(), paused.clone()]),
            );
        let spy = Spy::default();
        let mut reconciler = reconciler_with(&home, &spy, &checkouts);

        reconciler.tick();

        assert_eq!(
            opened_shapes(&spy),
            shapes(&[
                (&anchor, 5_000, true, false),
                (&tuned, 4_000, false, true),
                (&inherits, 5_000, false, true),
            ]),
            "the anchor's interval is the family default, the checkout's own file overrides it, and an opted-out checkout is never opened"
        );
        assert_eq!(checkouts.scans(), vec![family]);

        fs::write(tuned.join(".sangkar").join("config.json"), FULL_CONFIG_3000)
            .expect("a retuned derived config");
        let retuned = reconciler.tick();

        assert!(
            retuned.started.is_empty() && retuned.stopped.is_empty(),
            "no registered row changed: {retuned:?}"
        );
        assert_eq!(
            spy.stop_counts(),
            vec![0, 1, 0, 0],
            "only the retuned derived watcher's first handle ended; the anchor, the untouched derived one and the replacement did not"
        );
        assert_eq!(spy.opened().len(), 4);
        assert_eq!(spy.opened()[3].interval_ms, 3_000);
        assert!(!spy.opened()[3].registered && spy.opened()[3].bootstrap_linked);
    }

    /// A listing that could not be read is not an empty one: one family's derived watchers survive
    /// while they are still there and still watch, the other family's are removed by a listing that
    /// answered with nothing, and no watcher is invented from a question nobody answered.
    #[test]
    fn a_failed_listing_retains_its_family_and_a_successful_empty_one_removes_it() {
        let home = Home::new("partial");
        let first = home.repo("first", None);
        let second = home.repo("second", None);
        let kept = home.repo("kept", None);
        let removed = home.repo("removed", None);
        let first_family = home.path().join("first-git-dir");
        let second_family = home.path().join("second-git-dir");
        home.registry(&[first.clone(), second.clone()]);
        let checkouts = CheckoutSpy::default()
            .family(&first, &first_family, false)
            .family(&second, &second_family, false)
            .listing(&first_family, Listing::Linked(vec![kept.clone()]))
            .listing(&second_family, Listing::Linked(vec![removed.clone()]));
        let spy = Spy::default();
        let mut reconciler = reconciler_with(&home, &spy, &checkouts);
        reconciler.tick();

        checkouts.set_listing(&first_family, Listing::Unreadable);
        checkouts.set_listing(&second_family, Listing::Linked(Vec::new()));
        let after = reconciler.tick();

        assert_eq!(
            spy.stop_counts(),
            vec![0, 0, 0, 1],
            "the retained checkout survived the failed listing, and the other family's empty answer ended its own"
        );
        assert_eq!(
            spy.opened().len(),
            4,
            "a question nobody answered invents no candidate"
        );
        assert!(after.started.is_empty() && after.stopped.is_empty());

        // Still failing, and now the derived tree itself is gone: a failed listing retains only what
        // is independently still valid.
        fs::remove_dir_all(&kept).expect("remove the retained checkout");
        reconciler.tick();

        assert_eq!(spy.stop_counts(), vec![0, 0, 1, 1]);
        assert_eq!(
            spy.opened().len(),
            4,
            "no candidate was invented, then or now"
        );
    }

    /// A candidate a successful listing stops naming — or whose directory is gone — ends its
    /// watcher, and the rest of the family keeps running.
    #[test]
    fn a_candidate_that_leaves_a_successful_listing_stops_its_watcher() {
        let home = Home::new("unlisted");
        let anchor = home.repo("anchor", None);
        let stays = home.repo("stays", None);
        let leaves = home.repo("leaves", None);
        let family = home.path().join("shared-git-dir");
        home.registry(std::slice::from_ref(&anchor));
        let checkouts = CheckoutSpy::default()
            .family(&anchor, &family, false)
            .listing(
                &family,
                Listing::Linked(vec![stays.clone(), leaves.clone()]),
            );
        let spy = Spy::default();
        let mut reconciler = reconciler_with(&home, &spy, &checkouts);
        reconciler.tick();

        checkouts.set_listing(&family, Listing::Linked(vec![stays.clone()]));
        reconciler.tick();

        assert_eq!(
            spy.stop_counts(),
            vec![0, 0, 1],
            "the checkout the listing dropped ended; the one it kept did not"
        );
        assert_eq!(
            spy.opened().len(),
            3,
            "a checkout the listing still names is not restarted"
        );

        fs::remove_dir_all(&stays).expect("remove the kept checkout");
        reconciler.tick();

        assert_eq!(spy.stop_counts(), vec![0, 1, 1]);
        assert_eq!(spy.opened().len(), 3);
    }

    /// A checkout that is both registered and linked is watched once, as registered, and still
    /// carries the bootstrap: registering a linked checkout does not hide that it is one.
    #[test]
    fn a_registered_linked_checkout_is_watched_once_and_still_bootstraps() {
        let home = Home::new("registered-linked");
        let main = home.repo("main", None);
        let linked = home.repo("linked", None);
        let derived = home.repo("derived", None);
        let family = home.path().join("shared-git-dir");
        home.registry(&[main.clone(), linked.clone()]);
        let checkouts = CheckoutSpy::default()
            .family(&main, &family, false)
            .family(&linked, &family, true)
            .listing(
                &family,
                Listing::Linked(vec![linked.clone(), derived.clone()]),
            );
        let spy = Spy::default();
        let mut reconciler = reconciler_with(&home, &spy, &checkouts);

        reconciler.tick();

        assert_eq!(
            opened_shapes(&spy),
            shapes(&[
                (&main, 2_000, true, false),
                (&linked, 2_000, true, true),
                (&derived, 2_000, false, true),
            ]),
            "one open for the registered linked checkout, flagged registered and linked"
        );
        assert_eq!(checkouts.scans(), vec![family], "one family, one listing");
    }

    /// Derived membership is memory only: a pass that adopted two watchers still answers rows for the
    /// registered roots alone, so nothing derived can reach the daemon's state file.
    #[test]
    fn derived_watchers_never_become_rows() {
        let home = Home::new("derived-rows");
        let anchor = home.repo("anchor", None);
        let first = home.repo("first", None);
        let second = home.repo("second", None);
        let family = home.path().join("shared-git-dir");
        home.registry(std::slice::from_ref(&anchor));
        let checkouts = CheckoutSpy::default()
            .family(&anchor, &family, false)
            .listing(
                &family,
                Listing::Linked(vec![first.clone(), second.clone()]),
            );
        let spy = Spy::default();
        let mut reconciler = reconciler_with(&home, &spy, &checkouts);

        let report = reconciler.tick();

        assert_eq!(
            report.watched,
            roots(&[&anchor]),
            "a derived checkout is not a watched row"
        );
        assert_eq!(report.started, roots(&[&anchor]));
        assert_eq!(
            reconciler
                .records()
                .iter()
                .map(|record| record.root.clone())
                .collect::<Vec<String>>(),
            roots(&[&anchor]),
            "the rows a status reads name registered roots only"
        );
        assert_eq!(
            reconciler.seen,
            roots(&[&anchor]),
            "and the pass memory names registered roots only"
        );
        assert_eq!(spy.opened().len(), 3, "while the adopted watchers are live");
    }

    /// A family whose registered checkout is not watched contributes nothing: the watched anchor is
    /// what makes a derived checkout belong to the daemon at all, and without one no listing is even
    /// asked for.
    #[test]
    fn a_family_without_a_watched_anchor_derives_nothing() {
        let home = Home::new("no-anchor");
        let paused = home.repo("paused", Some(PAUSED_CONFIG));
        let derived = home.repo("derived", None);
        let family = home.path().join("shared-git-dir");
        home.registry(std::slice::from_ref(&paused));
        let checkouts = CheckoutSpy::default()
            .family(&paused, &family, false)
            .listing(&family, Listing::Linked(vec![derived.clone()]));
        let spy = Spy::default();
        let mut reconciler = reconciler_with(&home, &spy, &checkouts);

        let report = reconciler.tick();

        assert_eq!(report.skipped, roots(&[&paused]));
        assert!(spy.opened().is_empty(), "no anchor, no derived watcher");
        assert!(checkouts.scans().is_empty(), "and no listing was asked for");
    }
}
