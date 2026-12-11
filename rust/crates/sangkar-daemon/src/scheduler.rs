//! The daemon's worker gate: one worker at a time, and the job that keeps a registered graph current
//! goes first.
//!
//! `sangkar_index::watch` decides *whether* a tree needs indexing, one loop, one child and one graph
//! per tree, and nothing in it can see the other trees. Left to itself the daemon would start one
//! worker per registered checkout at once — one parser pool per tree — so a first run over a large
//! tree would compete with the small refresh that keeps a graph someone is querying current.
//! [`Scheduler`] is the one gate they share, handed to every watcher as
//! [`AcquireWorker`](sangkar_index::watch::AcquireWorker) and held for as long as the child it
//! admitted lives. There is exactly one slot per scheduler, so one worker, wherever it runs.
//!
//! # Why this order
//!
//! A refresh of a registered tree is one debounced change set against a graph that already exists:
//! the cheapest job in the queue, and the one whose result is queryable the moment it lands. A
//! bootstrap is a full parse of a tree the graph has never covered, and an unregistered job is a
//! tree nobody asked to keep fresh. Registered refreshes go first because they are the claim on the
//! budget the daemon exists to honour; everything else keeps arrival order, so no job is ever
//! reordered against its peers, only deferred by the class above it.
//!
//! # What this module deliberately is not
//!
//! No thread, no timer, no `static`: the gate is a value the composition root builds once and clones
//! into each watcher, so dropping the daemon drops the queue with it, and a scheduler nobody shared
//! is garbage-collected with the handle. Nothing here preempts: a permit that was handed out is good
//! until the caller drops it, which is why the slot cannot be taken back from a child mid-write and
//! why the manual `sangkar index` command — a separate process with its own data-dir lock — is not
//! affected by any of this.
//!
//! # The cancellation contract
//!
//! A gate may wait as long as a child takes, so the watcher passes its own stop predicate and this
//! module asks it repeatedly, never sleeping through it. A waiter that leaves because the predicate
//! turned true is dropped by its caller unspent, and a permit granted in the same instant the stop
//! became visible is discarded here rather than handed to a watcher that already gave up: the watcher
//! re-reads its flag before it spawns (see `admit` in `sangkar_index::watch`) and drops an unspent
//! permit, so a late permit is never spent either way.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sangkar_core::log;
use sangkar_core::registry::canonical_root;
use sangkar_index::watch::{JobKind, SpawnTarget, WorkerPermit};
use serde_json::Value;

/// How long a waiter looks at the caller's predicate before it looks again.
///
/// A stop sets a flag in the watcher and notifies nothing here: the watcher that is stopping holds no
/// handle on this scheduler, and giving it one would mean the gate outlives its user. A wait that
/// only ended on a notification would therefore keep a stopped watcher parked until the slot freed.
/// 25 ms is short enough that a stop is not noticeable and long enough that a parked daemon is not a
/// spin — and a parked queue is bounded by the number of checkouts, not by anything that grows.
const WAIT_TICK: Duration = Duration::from_millis(25);

/// The daemon's one worker slot, shared with every watcher in the process.
///
/// Cloning is how it is shared: every clone points at the same slot and the same queue, so a watcher
/// built with one clone is gated against the watcher built with another. [`Default`] is the idle
/// scheduler — an empty queue and a free slot, allocated with the handle and never started behind the
/// caller's back — so the composition root builds exactly one and every other gate is a clone of it.
/// Two `default()` calls are two gates, which is why the daemon must not make a second one.
#[derive(Clone, Debug, Default)]
pub struct Scheduler {
    shared: Arc<Shared>,
}

/// Everything the clones and the waiters share: the slot, the queue, and the wake-up.
///
/// One `Mutex` for both, so "is the slot free" and "who is the head of the queue" are decided in one
/// critical section: a grant cannot be computed against a queue that moved between two reads.
#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    wake: Condvar,
}

#[derive(Debug, Default)]
struct State {
    /// The slot: `true` while a [`SlotPermit`] exists, and for exactly that long.
    busy: bool,
    /// The next ticket number. Monotonic, so within one class the queue is arrival order.
    next_seq: u64,
    /// The waiting jobs, sorted by `(class, seq)`: the front is the job that runs next.
    ///
    /// A `Vec` rather than a map plus a heap: at most one ticket per checkout, so this is a handful of
    /// entries and a linear scan of them is both cheaper and impossible to put out of step with the
    /// order the grants follow.
    pending: Vec<Pending>,
}

/// A job waiting for the slot, and everything the queue orders it by.
#[derive(Clone, Debug)]
struct Pending {
    seq: u64,
    key: PathBuf,
    kind: JobKind,
    registered: bool,
}

impl Pending {
    /// The queue class: `0` for a refresh of a registered tree, `1` for every other job.
    fn class(&self) -> u8 {
        class_of(self.registered, self.kind)
    }
}

impl Scheduler {
    /// Waits for the daemon's one worker slot and answers the permit that claims it, or `None` when
    /// this job must not run.
    ///
    /// `registered` says whether the checkout is in the registry and `kind` is what the job is for;
    /// together they are the queue class (see the module docs). Nothing is preempted: a permit already
    /// handed out is valid until it is dropped, so this call may wait for as long as one child takes.
    /// A job is declined, not queued, in two cases:
    ///
    /// - the `canceled` predicate turned true — the watcher that asked is stopping, and a permit it
    ///   would not spend must not take a turn in the queue;
    /// - a job for the same checkout is already queued. Two spellings of one tree are one key, so a
    ///   bootstrap and a refresh of one checkout cannot both be waiting: the second would index a tree
    ///   the first is about to index, and parking it there would let it run a second full pass the
    ///   moment the first finished. Declining is the contract's own answer for "not now" — the
    ///   watcher advances no baseline on it and offers the change again on its next tick, so nothing
    ///   is silently left uncovered.
    ///
    /// `canceled` is called under this scheduler's lock, repeatedly, while the call waits: it must be
    /// cheap and must not call a scheduler. The watcher's own stop flag is the intended argument.
    pub fn acquire(
        &self,
        target: &SpawnTarget,
        registered: bool,
        kind: JobKind,
        canceled: &dyn Fn() -> bool,
    ) -> Option<Box<dyn WorkerPermit>> {
        if canceled() {
            return None;
        }
        let key = checkout_key(&target.repo_root);
        // Declared before the guard, so a panic in the caller's predicate drops the guard first and
        // then removes the ticket: the reverse order would try to re-lock a lock this frame still
        // holds. See [`Ticket`].
        let mut ticket = Ticket {
            shared: &self.shared,
            seq: None,
        };
        let mut state = lock(&self.shared.state);

        if state.pending.iter().any(|pending| pending.key == key) {
            drop(state);
            log::debug(
                "scheduler.duplicate_declined",
                &[
                    ("repoRoot", Value::String(key.display().to_string())),
                    ("kind", Value::String(kind_str(kind).to_owned())),
                ],
            );
            return None;
        }

        let class = class_of(registered, kind);
        let seq = state.next_seq;
        state.next_seq += 1;
        let at = state
            .pending
            .iter()
            .position(|pending| pending.class() > class)
            .unwrap_or(state.pending.len());
        state.pending.insert(
            at,
            Pending {
                seq,
                key: key.clone(),
                kind,
                registered,
            },
        );
        ticket.seq = Some(seq);

        // Announced at the first look that has to wait, not at the insert: an idle scheduler grants
        // inside this call and a line per job would bury the one event worth reading — a job that
        // queued because another worker held the slot.
        let mut waiting = false;
        loop {
            // Asked under the lock the slot is handed out under, so the answer cannot be older than
            // the grant: a stop stored before the permit was released is a stop this loop has seen
            // before it claims. The caller re-reads its own flag once more before it spawns.
            if canceled() {
                // The guard goes first so the ticket's drop can take the lock to remove itself, and
                // that removal is what wakes the job behind this one.
                drop(state);
                return None;
            }
            if state.pending.first().map(|pending| pending.seq) != Some(seq) || state.busy {
                if !waiting {
                    waiting = true;
                    log::debug(
                        "scheduler.queued",
                        &[
                            ("repoRoot", Value::String(key.display().to_string())),
                            ("kind", Value::String(kind_str(kind).to_owned())),
                            ("registered", Value::Bool(registered)),
                            ("waiting", Value::from(state.pending.len())),
                        ],
                    );
                }
                state = wait(&self.shared, state);
                continue;
            }
            state.pending.remove(0);
            state.busy = true;
            // The claim removed the ticket, so the guard has nothing left to remove: disarming it
            // keeps the grant from waking the waiters for a queue that did not move for them.
            ticket.seq = None;
            drop(state);
            return Some(Box::new(SlotPermit {
                shared: Arc::clone(&self.shared),
            }));
        }
    }

    /// The queue as the tests read it: which checkouts are waiting, in the order they will be granted.
    #[cfg(test)]
    fn pending_keys(&self) -> Vec<PathBuf> {
        lock(&self.shared.state)
            .pending
            .iter()
            .map(|pending| pending.key.clone())
            .collect()
    }

    /// Whether a permit exists right now.
    #[cfg(test)]
    fn is_busy(&self) -> bool {
        lock(&self.shared.state).busy
    }
}

/// The claim on the daemon's worker slot, alive for exactly as long as the worker it admitted.
///
/// Dropping it is the release, and there is no other way to give the slot back — so a spawn that could
/// not start a process, a child that exited and a run the watcher cut short all release it through the
/// same line. That is why the caller holds it across the child's exit and the reap that follows, and
/// why this module never needs to know which of those ended the job.
struct SlotPermit {
    shared: Arc<Shared>,
}

impl WorkerPermit for SlotPermit {}

impl Drop for SlotPermit {
    fn drop(&mut self) {
        let mut state = lock(&self.shared.state);
        state.busy = false;
        drop(state);
        self.shared.wake.notify_all();
    }
}

/// The queue entry, removed on every way out of [`Scheduler::acquire`]: the grant, the decline and the
/// panic.
///
/// The panic case is why this exists. A ticket left behind by a waiter that died would sit at the head
/// of the queue with nobody behind it, and since only the head may claim the slot, every later job —
/// including every job for that checkout, which would then be declined as a duplicate — would wait
/// forever. Removing it in `Drop` makes the caller's predicate the only thing that can fail without
/// taking the gate down with it.
struct Ticket<'a> {
    shared: &'a Shared,
    seq: Option<u64>,
}

impl Drop for Ticket<'_> {
    fn drop(&mut self) {
        let Some(seq) = self.seq else {
            return;
        };
        let mut state = lock(&self.shared.state);
        state.pending.retain(|pending| pending.seq != seq);
        drop(state);
        self.shared.wake.notify_all();
    }
}

/// The queue class: `0` for a refresh of a registered tree, `1` for every other job.
///
/// A number rather than a comparison over the whole ticket, so the insert and the head are the same
/// expression and the front of [`State::pending`] is always the job to run next.
const fn class_of(registered: bool, kind: JobKind) -> u8 {
    if registered && matches!(kind, JobKind::Refresh) {
        0
    } else {
        1
    }
}

/// [`JobKind`] as a log field spells it, so a queue that reordered itself is diagnosable from stderr.
const fn kind_str(kind: JobKind) -> &'static str {
    match kind {
        JobKind::Bootstrap => "bootstrap",
        JobKind::Refresh => "refresh",
    }
}

/// The one name a checkout has in the queue.
///
/// Two spellings of one tree must be one ticket, or a bootstrap and a refresh of the same checkout
/// would queue as two jobs and index it twice. [`canonical_root`] is the registry's own answer to
/// "which tree is this" — `~` expanded, relative forms resolved, `..` collapsed, symlinks followed,
/// the verbatim marker stripped — so the scheduler and the registry cannot name one checkout two
/// ways. A tree that is gone keeps its resolved form, exactly as the registry keeps it, so a checkout
/// deleted while its job waited still releases the ticket it queued.
fn checkout_key(repo_root: &Path) -> PathBuf {
    canonical_root(repo_root, None)
}

/// The state guard, poison notwithstanding.
///
/// The only code that can panic while holding it is a caller's `canceled` predicate, and the frame
/// that panics drops its ticket guard on the way out, so the queue is left coherent rather than
/// holding an entry no thread is behind. Recovering the poison keeps one watcher's bug from wedging
/// every other job in the daemon — the same choice `sangkar_index::watch` makes for its own locks.
fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One bounded wait on the queue, then the same guard back.
///
/// Bounded rather than plain `wait` on purpose: the cancellation that matters most is a stop, and a
/// stop notifies nothing here. See [`WAIT_TICK`].
fn wait<'a>(shared: &'a Shared, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
    shared
        .wake
        .wait_timeout(state, WAIT_TICK)
        .unwrap_or_else(PoisonError::into_inner)
        .0
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::sync::{Arc, Mutex};
    use std::thread::{self, JoinHandle};
    use std::time::{Duration, Instant};

    use sangkar_index::watch::{AcquireWorker, JobKind, SpawnTarget, WorkerPermit};

    use super::{Scheduler, checkout_key};

    /// Every wait in this module is bounded by this: a scheduler that wedges fails a test with a
    /// message instead of hanging the suite, where nothing would say which test it was.
    const DEADLINE: Duration = Duration::from_secs(5);

    /// How long a granted job holds its permit. Long enough that two grants would both be inside the
    /// hold at the same moment — the overlap [`Recorder`] counts — and short enough that no test
    /// notices. A window to look into, never the proof of an ordering: the order asserted below is
    /// read from the queue under the scheduler's own lock.
    const JOB_MS: Duration = Duration::from_millis(25);

    /// A checkout path with no filesystem behind it: the queue compares keys, and a fabricated tree
    /// keeps these tests off the disk. `~`, relative forms, `.` and `..` are all resolved lexically,
    /// so a spelling with any of them still names the same ticket.
    fn root(name: &str) -> PathBuf {
        Path::new("/sangkar-scheduler").join(name)
    }

    fn spawn_target(repo_root: &Path) -> SpawnTarget {
        SpawnTarget {
            repo_root: repo_root.to_path_buf(),
            data_dir: repo_root.join(".sangkar"),
        }
    }

    fn key_of(repo_root: &Path) -> PathBuf {
        checkout_key(repo_root)
    }

    fn cancel() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    /// What the granted jobs did, in the order they were allowed to do it, and how many holds were
    /// live at once.
    #[derive(Debug, Default)]
    struct Recorder {
        held: AtomicUsize,
        peak: AtomicUsize,
        events: Mutex<Vec<&'static str>>,
    }

    impl Recorder {
        fn grant(&self, id: &'static str) {
            let held = self.held.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(held, Ordering::SeqCst);
            self.events.lock().expect("the recorder lock").push(id);
        }

        fn release(&self) {
            self.held.fetch_sub(1, Ordering::SeqCst);
        }

        fn peak(&self) -> usize {
            self.peak.load(Ordering::SeqCst)
        }

        fn events(&self) -> Vec<&'static str> {
            self.events.lock().expect("the recorder lock").clone()
        }
    }

    /// One job on its own thread, the way a watcher's would be: ask, hold the permit while it works,
    /// then let the drop release it.
    struct Job {
        result: Receiver<Option<&'static str>>,
        thread: JoinHandle<()>,
    }

    impl Job {
        /// The job's answer, bounded: a job that never finishes fails here with a message.
        fn wait(self) -> Option<&'static str> {
            let answer = self
                .result
                .recv_timeout(DEADLINE)
                .expect("the job finished within the deadline");
            self.thread.join().expect("the job thread did not panic");
            answer
        }

        /// Asserts that no answer arrives while the caller still holds the slot. A grant that must not
        /// happen can only be observed as a window it did not happen in.
        fn assert_silent(&self) {
            assert!(
                matches!(
                    self.result.recv_timeout(JOB_MS),
                    Err(RecvTimeoutError::Timeout)
                ),
                "the job was granted while another permit was alive"
            );
        }
    }

    fn start_job(
        scheduler: &Scheduler,
        repo_root: &Path,
        registered: bool,
        kind: JobKind,
        id: &'static str,
        canceled: Arc<AtomicBool>,
        recorder: Arc<Recorder>,
    ) -> Job {
        let scheduler = scheduler.clone();
        let target = spawn_target(repo_root);
        let (results, result) = mpsc::channel();
        let thread = thread::spawn(move || {
            let stop = || canceled.load(Ordering::SeqCst);
            let permit = scheduler.acquire(&target, registered, kind, &stop);
            let answer = permit.map(|permit| {
                recorder.grant(id);
                // The permit is alive for the whole hold, so a second grant that overlapped this one
                // would be counted rather than hidden between two adjacent lines.
                thread::sleep(JOB_MS);
                recorder.release();
                drop(permit);
                id
            });
            // A failed send means the test stopped listening; nothing is left to report to it.
            let _ = results.send(answer);
        });
        Job { result, thread }
    }

    /// Runs a call on another thread and answers within [`DEADLINE`], so an acquire that waits on an
    /// idle slot — the one way a broken gate could hang a test — fails instead.
    fn bounded<T: Send + 'static>(call: impl FnOnce() -> T + Send + 'static) -> T {
        let (results, result) = mpsc::channel();
        thread::spawn(move || {
            let _ = results.send(call());
        });
        result
            .recv_timeout(DEADLINE)
            .expect("the call answered within the deadline")
    }

    /// The test's own permit: held while a job queues, then dropped to hand the slot over.
    fn hold(
        scheduler: &Scheduler,
        repo_root: &Path,
        registered: bool,
        kind: JobKind,
    ) -> Box<dyn WorkerPermit> {
        let scheduler = scheduler.clone();
        let target = spawn_target(repo_root);
        bounded(move || scheduler.acquire(&target, registered, kind, &|| false))
            .expect("an idle slot grants at once")
    }

    /// Blocks until the queue names `repo_root`, which is what proves an arrival happened before the
    /// next thread is started or the held permit is dropped. Bounded, so a job that never queues fails
    /// the test that started it.
    fn await_pending(scheduler: &Scheduler, repo_root: &Path) {
        let key = key_of(repo_root);
        let deadline = Instant::now() + DEADLINE;
        loop {
            if scheduler.pending_keys().contains(&key) {
                return;
            }
            let queued = scheduler.pending_keys();
            assert!(
                Instant::now() < deadline,
                "{key:?} never queued; the queue holds {queued:?}"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn one_slot_so_two_waiting_jobs_never_hold_a_permit_at_once() {
        let scheduler = Scheduler::default();
        let recorder = Arc::new(Recorder::default());
        let held = hold(&scheduler, &root("slot/held"), true, JobKind::Refresh);

        let first = start_job(
            &scheduler,
            &root("slot/first"),
            true,
            JobKind::Refresh,
            "first",
            cancel(),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("slot/first"));
        let second = start_job(
            &scheduler,
            &root("slot/second"),
            true,
            JobKind::Refresh,
            "second",
            cancel(),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("slot/second"));
        assert_eq!(
            scheduler.pending_keys(),
            vec![key_of(&root("slot/first")), key_of(&root("slot/second"))],
            "two distinct checkouts are two tickets, in arrival order"
        );

        drop(held);
        assert_eq!(first.wait(), Some("first"));
        assert_eq!(second.wait(), Some("second"));
        assert_eq!(
            recorder.peak(),
            1,
            "two permits were alive at the same time"
        );
        assert_eq!(recorder.events(), ["first", "second"]);
        assert!(scheduler.pending_keys().is_empty());
        assert!(!scheduler.is_busy());
    }

    #[test]
    fn a_registered_refresh_goes_first_and_the_rest_keep_arrival_order() {
        let scheduler = Scheduler::default();
        let recorder = Arc::new(Recorder::default());
        let held = hold(&scheduler, &root("priority/held"), true, JobKind::Refresh);

        // Started one at a time, each waited for before the next: the arrival order is established by
        // the queue itself, not by how the threads happened to be scheduled.
        let unregistered = start_job(
            &scheduler,
            &root("priority/unregistered"),
            false,
            JobKind::Refresh,
            "unregistered",
            cancel(),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("priority/unregistered"));
        let bootstrap = start_job(
            &scheduler,
            &root("priority/registered-bootstrap"),
            true,
            JobKind::Bootstrap,
            "registered-bootstrap",
            cancel(),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("priority/registered-bootstrap"));
        let refresh = start_job(
            &scheduler,
            &root("priority/registered-refresh"),
            true,
            JobKind::Refresh,
            "registered-refresh",
            cancel(),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("priority/registered-refresh"));
        let late = start_job(
            &scheduler,
            &root("priority/unregistered-late"),
            false,
            JobKind::Refresh,
            "unregistered-late",
            cancel(),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("priority/unregistered-late"));

        // The queue, read before anything is released: the registered refresh is ahead of a bootstrap
        // and of two unregistered refreshes that all arrived earlier, and those three keep the order
        // they arrived in.
        assert_eq!(
            scheduler.pending_keys(),
            vec![
                key_of(&root("priority/registered-refresh")),
                key_of(&root("priority/unregistered")),
                key_of(&root("priority/registered-bootstrap")),
                key_of(&root("priority/unregistered-late")),
            ]
        );

        drop(held);
        assert_eq!(refresh.wait(), Some("registered-refresh"));
        assert_eq!(unregistered.wait(), Some("unregistered"));
        assert_eq!(bootstrap.wait(), Some("registered-bootstrap"));
        assert_eq!(late.wait(), Some("unregistered-late"));
        assert_eq!(
            recorder.events(),
            [
                "registered-refresh",
                "unregistered",
                "registered-bootstrap",
                "unregistered-late",
            ]
        );
        assert_eq!(recorder.peak(), 1);
        assert!(scheduler.pending_keys().is_empty());
        assert!(!scheduler.is_busy());
    }

    #[test]
    fn two_spellings_of_one_checkout_queue_one_ticket_and_the_duplicate_is_declined() {
        let scheduler = Scheduler::default();
        let recorder = Arc::new(Recorder::default());
        let held = hold(&scheduler, &root("dedup/held"), true, JobKind::Refresh);

        let plain = root("dedup/repo");
        let nested = plain.join("nested").join("..");
        assert_ne!(plain, nested, "the two spellings differ as paths");
        assert_eq!(key_of(&plain), key_of(&nested), "and resolve to one key");

        let first = start_job(
            &scheduler,
            &plain,
            true,
            JobKind::Refresh,
            "first",
            cancel(),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &plain);

        // The same checkout under another spelling, while the first job is still queued. It must not
        // become a second ticket, and it must not park behind the first either: a job for a checkout
        // that is already queued has nothing to do that the queued job will not do, so the watcher is
        // told "not now" and offers the change again rather than holding a queue slot for a run it
        // would then cancel.
        let duplicate = start_job(
            &scheduler,
            &nested,
            true,
            JobKind::Refresh,
            "duplicate",
            cancel(),
            Arc::clone(&recorder),
        );
        assert_eq!(
            duplicate.wait(),
            None,
            "a duplicate is declined, neither queued nor granted"
        );
        assert_eq!(
            scheduler.pending_keys(),
            vec![key_of(&plain)],
            "still exactly one ticket for the checkout"
        );

        drop(held);
        assert_eq!(first.wait(), Some("first"));
        assert_eq!(recorder.events(), ["first"], "the duplicate never ran");
        assert_eq!(recorder.peak(), 1);
        assert!(scheduler.pending_keys().is_empty());
        assert!(!scheduler.is_busy());
    }

    #[test]
    fn a_canceled_waiter_leaves_without_a_permit_and_frees_its_ticket() {
        let scheduler = Scheduler::default();
        let recorder = Arc::new(Recorder::default());
        let held = hold(&scheduler, &root("cancel/held"), true, JobKind::Refresh);

        let stop = cancel();
        let abandoned = start_job(
            &scheduler,
            &root("cancel/repo"),
            true,
            JobKind::Refresh,
            "abandoned",
            Arc::clone(&stop),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("cancel/repo"));

        // The watcher stops while its job waits. Nothing notifies this scheduler, so the waiter has to
        // notice on its own bounded wake-up.
        stop.store(true, Ordering::SeqCst);
        assert_eq!(
            abandoned.wait(),
            None,
            "a canceled waiter returns without a permit"
        );
        assert!(
            scheduler.pending_keys().is_empty(),
            "and its ticket left with it"
        );

        // Not being a duplicate any more, the next job for that checkout queues normally.
        let retry = start_job(
            &scheduler,
            &root("cancel/repo"),
            true,
            JobKind::Refresh,
            "retry",
            cancel(),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("cancel/repo"));
        drop(held);
        assert_eq!(retry.wait(), Some("retry"));
        assert_eq!(recorder.events(), ["retry"]);
        assert!(scheduler.pending_keys().is_empty());
        assert!(!scheduler.is_busy());
    }

    #[test]
    fn a_cancel_visible_at_the_grant_declines_instead_of_handing_out_a_permit() {
        let scheduler = Scheduler::default();
        let recorder = Arc::new(Recorder::default());
        let held = hold(&scheduler, &root("late/held"), true, JobKind::Refresh);

        let stop = cancel();
        let late = start_job(
            &scheduler,
            &root("late/repo"),
            true,
            JobKind::Refresh,
            "late",
            Arc::clone(&stop),
            Arc::clone(&recorder),
        );
        await_pending(&scheduler, &root("late/repo"));

        // The slot frees and the stop becomes visible in the same instant: the flag is stored before
        // the permit is dropped, so the waiter cannot claim between the two — it wakes on the release
        // and asks the predicate again, which is the check that decides. A permit handed to a watcher
        // that already gave up would be dropped unspent by the watcher itself; declining here is the
        // same answer one prompt earlier, and it leaves the ticket gone rather than orphaned.
        stop.store(true, Ordering::SeqCst);
        drop(held);
        assert_eq!(late.wait(), None, "the permit is not handed out");
        assert!(recorder.events().is_empty(), "no grant was recorded");
        assert!(scheduler.pending_keys().is_empty());
        assert!(!scheduler.is_busy());

        // The slot is free, not consumed by the discarded grant.
        let next = hold(&scheduler, &root("late/next"), true, JobKind::Refresh);
        drop(next);
        assert!(!scheduler.is_busy());
    }

    #[test]
    fn dropping_the_permit_hands_the_slot_to_the_waiter() {
        let scheduler = Scheduler::default();
        let recorder = Arc::new(Recorder::default());
        {
            // Acquired and dropped with no child in between: the spawn-error path. The release is the
            // drop's, so there is no second call that a failed spawn could skip.
            let permit = hold(&scheduler, &root("release/held"), true, JobKind::Refresh);
            let waiter = start_job(
                &scheduler,
                &root("release/waiter"),
                true,
                JobKind::Refresh,
                "waiter",
                cancel(),
                Arc::clone(&recorder),
            );
            await_pending(&scheduler, &root("release/waiter"));
            // No preemption and no early grant: while this permit is alive the waiter gets nothing,
            // even though its turn in the queue is the front.
            waiter.assert_silent();

            drop(permit);
            assert_eq!(waiter.wait(), Some("waiter"));
        }
        assert_eq!(recorder.events(), ["waiter"]);
        assert!(!scheduler.is_busy(), "the slot came back");
        assert!(scheduler.pending_keys().is_empty());
    }

    #[test]
    fn an_idle_scheduler_grants_at_once_and_the_handle_fits_a_watch_gate() {
        // What the composition root needs: a cloneable handle that a watcher's gate closure can own,
        // with exactly the signature `AcquireWorker` declares.
        let scheduler = Scheduler::default();
        let gate: AcquireWorker = {
            let scheduler = scheduler.clone();
            Arc::new(move |target, kind, canceled| scheduler.acquire(target, true, kind, canceled))
        };

        // Nothing is spawned and nothing is timed: the idle scheduler has no queue and no holder, and
        // a second ask is as immediate as the first, so the first permit's drop left nothing behind.
        // (Thread creation is not observable from here; the absence of a thread is the `Default` impl
        // having no body to spawn one in.)
        assert!(scheduler.pending_keys().is_empty());
        assert!(!scheduler.is_busy());
        for (name, kind) in [
            ("gate/first", JobKind::Refresh),
            ("gate/second", JobKind::Bootstrap),
        ] {
            let target = spawn_target(&root(name));
            let gate = Arc::clone(&gate);
            let granted = bounded(move || gate(&target, kind, &|| false).is_some());
            assert!(granted, "an idle slot grants {name} at once");
            assert!(!scheduler.is_busy(), "{name} released the slot on drop");
            assert!(scheduler.pending_keys().is_empty());
        }
    }
}
