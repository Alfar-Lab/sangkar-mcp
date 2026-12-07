//! The shared liveness probe, checked against processes this suite owns.
//!
//! The cases encode the asymmetry [`sangkar_core::platform`] documents: a pid this process can see
//! is alive, and only a pid that is provably gone is dead. The child case is the one a reclaim
//! depends on — after `wait()` the pid is reaped and free, so reporting it alive is the answer that
//! leaves a lock stuck behind a dead holder.

use std::process::{Command, Stdio};

use sangkar_core::platform::process_alive;

#[test]
fn the_current_process_is_alive() {
    assert!(
        process_alive(std::process::id()),
        "a probe that cannot see its own process would treat every live holder as dead"
    );
}

#[test]
fn a_waited_on_child_is_dead() {
    // `--list` prints the test names and exits instead of running the suite, so the child is short
    // lived and cannot re-enter this test. Its list goes to `/dev/null`: a spawned child inherits
    // the parent's descriptors, and a probe case has no business writing into the suite's stdout. A
    // pid reused between the reap and the probe would make this red; the window is a scheduling
    // artefact, not a claim the probe makes.
    let mut child = Command::new(std::env::current_exe().expect("the test binary has a path"))
        .arg("--list")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the test binary again");
    let pid = child.id();
    let status = child.wait().expect("reap the child");
    assert!(status.success(), "the child failed: {status}");

    assert!(
        !process_alive(pid),
        "pid {pid} is reaped and free, but the probe still reports it alive"
    );
}

#[test]
fn zero_is_never_a_process() {
    assert!(
        !process_alive(0),
        "0 is not a pid any holder can record, so a record that parses to it is not a lock"
    );
}
