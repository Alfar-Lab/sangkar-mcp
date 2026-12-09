//! The process entry point (`bin/sangkar.ts`) and the tool registry it dispatches to.
//!
//! Every case drives [`dispatch`] with a stated machine — a temporary home injected through the
//! environment seam, a temporary working directory, a stdin that answers the gate's question or
//! closes without answering — and reads the two buffers instead of the process's streams. What is
//! asserted is what a caller sees: the bytes on each stream and the code the process would exit
//! with.
//!
//! Three things are pinned beyond the ported cases, because they are this port's own risk:
//!
//! - **the registry order and every schema**, against the frame the TypeScript server really sent
//!   (`rust/tests/vectors/mcp_session.ndjson`, recorded by TASK-011). The comparison is on the
//!   serialised entries, so a re-ordered key is a failure and not only a swapped value.
//! - **stdout stays empty on every failure path**, because stdout carries one rendered envelope and a
//!   refusal that wrote there would corrupt the bytes a caller parses.
//! - **the name is the first token that is not a global flag**, so `--repo-root <tree> status` and
//!   `status --repo-root <tree>` are one command.

use std::fs;
use std::io::Cursor;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use sangkar_cli::dispatch::{Invocation, USAGE, dispatch};
use sangkar_core::errors::{AppError, ErrorCode};
use sangkar_core::instructions::TOOL_NAMES;
use sangkar_store::migrate::migrate;
use sangkar_store::migrations::schema_version;
use sangkar_store::publish::{begin_write, with_stage};
use sangkar_telemetry::report::{Calendar, read_records};
use sangkar_tools::registry::TOOLS;
use serde_json::Value;

#[path = "support/tools_list.rs"]
mod tools_list;

/// A temporary directory that removes itself, so the suite leaves no home, tree or database behind.
struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let unique = format!(
            "sangkar-dispatch-{label}-{}-{nanos}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        );
        let path = std::env::temp_dir().join(unique);
        fs::create_dir_all(&path).expect("create the temp directory");
        let path = fs::canonicalize(&path).expect("canonicalise the temp directory");
        Self(path)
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

/// What one invocation answered.
struct Run {
    code: i32,
    stdout: String,
    stderr: String,
}

/// One machine: a home whose settings file and registry are the run's, and the trees a case makes in
/// it.
struct Machine {
    root: TempDir,
}

impl Machine {
    fn new(label: &str) -> Self {
        Self {
            root: TempDir::new(label),
        }
    }

    fn home(&self) -> &Path {
        self.root.path()
    }

    /// A tree that looks like a repository, so autodetection stops there instead of walking out of
    /// the temporary root.
    fn tree(&self, name: &str) -> PathBuf {
        let tree = self.home().join(name);
        fs::create_dir_all(tree.join(".git")).expect("create the tree");
        tree
    }

    /// One run of the dispatcher in `cwd`, with no terminal and a stdin that closes without an
    /// answer — the answer a script gives.
    fn run_in(&self, cwd: &Path, argv: &[&str]) -> Run {
        self.run_with(cwd, argv, "")
    }

    /// One run in the machine's home, with `stdin` as the bytes the gate may read.
    fn run_with(&self, cwd: &Path, argv: &[&str], stdin: &str) -> Run {
        let home = self.home().display().to_string();
        let env = |name: &str| match name {
            "SANGKAR_HOME" | "HOME" => Some(home.clone()),
            _ => None,
        };
        let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_owned()).collect();
        let mut answered = Cursor::new(stdin.as_bytes().to_vec());
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let code = dispatch(&mut Invocation {
            argv,
            env: &env,
            cwd: cwd.to_path_buf(),
            tty: false,
            stdin: &mut answered,
            stdout: &mut stdout,
            stderr: &mut stderr,
        });
        Run {
            code,
            stdout: String::from_utf8(stdout).expect("stdout is UTF-8"),
            stderr: String::from_utf8(stderr).expect("stderr is UTF-8"),
        }
    }
}

/// Publishes one generation the way the worker does — a stage, `migrate`, one batch writing the
/// generation row plus the `meta` keys a reader reads back, then `with_stage`'s seal and rename over
/// the live file.
///
/// A real publication rather than a stub: the point of the tool case below is that the handler
/// answers from the file the composition root opened, and a fake store would prove the fake.
fn publish(live: &Path, generation: &str) {
    with_stage(live, false, |staged| {
        let mut scope = begin_write(&staged.path)?;
        migrate(scope.conn_mut().connection_mut())?;
        let sql = format!(
            "INSERT OR REPLACE INTO generation \
               (id, seq, published_at, base_commit, worktree_dirty, files_indexed, nodes, edges, \
                duration_ms, mode, status) \
             VALUES ('{generation}', 1, '2026-11-19T09:00:00.000Z', NULL, 0, 0, 0, 0, 12, \
                'full', 'ok');\
             INSERT OR REPLACE INTO meta (key, value) VALUES ('generation', '{generation}');\
             INSERT OR REPLACE INTO meta (key, value) VALUES ('project_name', 'dispatch-fixture');\
             INSERT OR REPLACE INTO meta (key, value) VALUES ('schema_version', '{}');",
            schema_version(),
        );
        scope.transaction(|tx| {
            tx.execute_batch(&sql)
                .map_err(|error| AppError::internal(format!("writing {generation}: {error}")))
        })?;
        scope.close()
    })
    .expect("publish a generation");
}

/// A successful run's stdout as the JSON envelope it is.
fn envelope_of(run: &Run) -> Value {
    serde_json::from_str(&run.stdout).expect("the answer is one JSON document")
}

#[test]
fn cli_recording_uses_project_settings_then_global_and_writes_one_record() {
    let machine = Machine::new("cli-telemetry");
    let tree = machine.tree("project");
    let data = tree.join(".sangkar");
    let logs = data.join("telemetry");
    let global = machine.home().join("config.json");
    fs::write(&global, r#"{"watch":true,"watch_interval":2000,"telemetry":false,"daemon":{"host":"127.0.0.1","port":7317},"budgets":{"default_tokens":1200,"max_tokens":32000}}"#)
        .expect("disable telemetry globally");

    let flags = [
        "search",
        "--query",
        "private-symbol",
        "--json",
        "--repo-root",
        tree.to_str().unwrap(),
    ];
    assert_eq!(machine.run_in(&tree, &flags).code, 1);
    assert!(
        !logs.exists(),
        "a missing project config inherits global off"
    );

    fs::create_dir_all(&data).expect("create the local data dir");
    fs::write(
        data.join("config.json"),
        r#"{"watch":true,"watch_interval":2000,"telemetry":true}"#,
    )
    .expect("enable telemetry for this project");
    let run = machine.run_in(&tree, &flags);
    assert_eq!(run.code, 1);
    assert_eq!(envelope_of(&run)["status"], "bootstrapping");

    let files: Vec<_> = fs::read_dir(&logs).expect("open logs").collect();
    assert_eq!(files.len(), 1);
    let entry: Value = serde_json::from_slice(
        &fs::read(files.into_iter().next().unwrap().expect("daily log").path()).expect("read log"),
    )
    .expect("one record written immediately");
    assert_eq!(entry["function"], "cli.search");
    assert_eq!(entry["args"], serde_json::json!(["query"]));
    assert_eq!(entry["status"], "bootstrapping");
    assert_eq!(entry["exit_code"], 1);
    assert_eq!(entry["error_code"], "bootstrapping");
    assert_eq!(entry["exit_message"], "Index not ready");
    assert!(
        entry["timestamp"]
            .as_str()
            .is_some_and(|ts| ts.ends_with('Z'))
    );
    assert!(entry["duration_ms"].is_u64());
    assert!(!entry.to_string().contains("private-symbol"));

    // The retired report is replaced by the reader it used: the same daily file, read back through
    // `report::read_records`, still shows the completed call and its consent.
    // A pinned zero offset: this case asserts counts and one record, not a date, but a test must
    // never lean on the host's zone.
    let read = read_records(&logs, None, &Calendar::utc());
    assert_eq!(read.files, 1);
    assert_eq!(read.unparsed, 0, "the line is a complete execution record");
    assert!(read.records.is_empty(), "no legacy call record was written");
    assert_eq!(read.data.totals.execution_records, 1);
    assert_eq!(read.data.totals.records, 1);
    assert_eq!(read.executions.len(), 1);
    let execution = &read.executions[0];
    assert_eq!(execution.function, "cli.search");
    assert_eq!(execution.args, ["query"]);
    assert_eq!(execution.status, "bootstrapping");
    assert_eq!(execution.exit_code, Some(1));
    assert_eq!(execution.error_code, Some(ErrorCode::BOOTSTRAPPING));
    assert_eq!(execution.exit_message.as_deref(), Some("Index not ready"));
    assert!(
        !serde_json::to_string(&read.executions)
            .expect("serialise the executions")
            .contains("private-symbol")
    );
}

/// Every `.html` file under `dir`, at any depth.
fn html_files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next).expect("read the directory") {
            let path = entry.expect("directory entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "html") {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn the_retired_telemetry_verb_is_an_unknown_name_and_writes_no_html_or_port() {
    let machine = Machine::new("retired-telemetry");
    let tree = machine.tree("project");
    let data = tree.join(".sangkar");
    let logs = data.join("telemetry");
    fs::create_dir_all(&data).expect("create the local data dir");
    fs::write(
        data.join("config.json"),
        r#"{"watch":true,"watch_interval":2000,"telemetry":true}"#,
    )
    .expect("enable telemetry for this project");

    // One real daily file for the retired verb to have been able to report on.
    let search = machine.run_in(
        &tree,
        &[
            "search",
            "--query",
            "private-symbol",
            "--json",
            "--repo-root",
            tree.to_str().unwrap(),
        ],
    );
    assert_eq!(search.code, 1);
    assert_eq!(fs::read_dir(&logs).expect("open logs").count(), 1);

    // The report port is the one the settings file names; reserve a free one and release it, so a
    // listener left behind by the verb would be the only thing answering there.
    let port = TcpListener::bind("127.0.0.1:0")
        .expect("reserve a port")
        .local_addr()
        .expect("the reserved address")
        .port();
    fs::write(
        machine.home().join("config.json"),
        format!(
            r#"{{"watch":true,"watch_interval":2000,"telemetry":true,"daemon":{{"host":"127.0.0.1","port":{port}}},"budgets":{{"default_tokens":1200,"max_tokens":32000}}}}"#
        ),
    )
    .expect("name the report port");

    let plain = machine.run_in(&tree, &["telemetry"]);
    let serve = machine.run_in(
        &tree,
        &["telemetry", "--serve", "--port", &port.to_string()],
    );
    for run in [&plain, &serve] {
        assert_eq!(
            run.code, 2,
            "a retired verb is an unknown name: {}",
            run.stderr
        );
        assert!(run.stdout.is_empty(), "a usage refusal writes no stdout");
        assert_eq!(
            run.stderr,
            format!("sangkar: unknown tool \"telemetry\"\n{USAGE}"),
            "the reason, then the whole surface, and no other byte"
        );
    }

    assert!(
        html_files_under(machine.home()).is_empty(),
        "no HTML was written anywhere on the machine: {:?}",
        html_files_under(machine.home())
    );
    assert_eq!(
        fs::read_dir(&logs).expect("open logs").count(),
        1,
        "the telemetry directory still holds only the search's daily file"
    );
    assert!(
        TcpStream::connect(("127.0.0.1", port)).is_err(),
        "nothing listens on the report port {port}"
    );
}

#[test]
fn the_name_is_the_first_token_that_is_not_a_global_flag() {
    let machine = Machine::new("globals");
    let tree = machine.tree("tree");
    let arg = tree.display().to_string();

    let before = machine.run_in(machine.home(), &["--repo-root", &arg, "status"]);
    let after = machine.run_in(machine.home(), &["status", "--repo-root", &arg]);
    assert_eq!(
        before.code, after.code,
        "a global's position changes nothing"
    );
    assert_eq!(before.stdout, after.stdout);

    // And the same for a verb: `repo` receives the whole line minus its own name, whatever the
    // order of the flags around it.
    let verb_before = machine.run_in(machine.home(), &["--json", "repo", "list"]);
    let verb_after = machine.run_in(machine.home(), &["repo", "list", "--json"]);
    assert_eq!(verb_before.code, 0);
    assert_eq!(verb_before.stdout, verb_after.stdout);
    assert_eq!(
        verb_before.stdout.trim_end(),
        r#"{"version":1,"repos":[]}"#,
        "the registry verb answers the JSON document for a machine with no entries"
    );
}

#[test]
fn every_reserved_name_reaches_its_own_module() {
    let machine = Machine::new("verbs");
    let tree = machine.tree("tree");
    let arg = tree.display().to_string();

    // `repo` is a real module: the registry document is the answer.
    let repo = machine.run_in(machine.home(), &["repo", "list", "--json"]);
    assert_eq!(repo.code, 0);
    assert_eq!(repo.stdout.trim_end(), r#"{"version":1,"repos":[]}"#);

    // `index` is a real module: the gate refuses a tree nothing vouched for, and says nothing on
    // stdout. No worker is started, which is the point of asking first.
    let deeper = tree.join("sub");
    fs::create_dir_all(&deeper).expect("create the nested directory");
    let index = machine.run_in(&deeper, &["index", "--data-dir", &arg]);
    assert_eq!(index.code, 2, "a gate refusal is a usage exit");
    assert!(index.stdout.is_empty());
    assert!(
        index.stderr.contains("is not registered as a repository"),
        "the gate names what it refused: {}",
        index.stderr
    );

    // `worker` is a real module since TASK-046: it is the run itself, the process `index` spawns.
    // On a tree with nothing to index it still publishes (an empty graph is an answer), so the exit
    // is 0 and its report is log lines on stderr — stdout stays empty, because its caller either
    // renders its own answer or is a session whose stdout carries a protocol.
    let worker_root = machine.tree("worker-tree").display().to_string();
    let worker_data = machine.home().join("worker-data").display().to_string();
    let worker = machine.run_in(
        machine.home(),
        &[
            "worker",
            "--repo-root",
            &worker_root,
            "--data-dir",
            &worker_data,
        ],
    );
    assert_eq!(
        worker.code, 0,
        "`worker` publishes even a tree with nothing to index: {}",
        worker.stderr
    );
    assert!(
        worker.stdout.is_empty(),
        "`worker` writes nothing to stdout"
    );
    assert!(
        Path::new(&worker_data).join("graph.db").is_file(),
        "the run published a graph: {}",
        worker.stderr
    );

    // `daemon` is a real module since TASK-067, and the arm hands it the home this machine names.
    // An untouched home answers the daemon's own line — not a refusal, and nothing about a task —
    // and `--json` is the one flag that changes an answer.
    let daemon = machine.run_in(machine.home(), &["daemon", "status"]);
    assert_eq!(
        daemon.code, 1,
        "`daemon status` on a home with no pid file is not running: {}",
        daemon.stderr
    );
    assert_eq!(daemon.stdout, "not running\n", "the daemon's own line");
    assert!(
        !daemon.stderr.contains("not implemented") && !daemon.stderr.contains("TASK-"),
        "`daemon` is no longer a refusal naming a task: {}",
        daemon.stderr
    );
    let json = machine.run_in(machine.home(), &["daemon", "status", "--json"]);
    assert_eq!(json.code, 1, "the code follows the status it printed");
    assert_eq!(
        json.stdout.lines().count(),
        1,
        "`--json` is one object line: {:?}",
        json.stdout
    );
    let status: Value = serde_json::from_str(&json.stdout).expect("the answer is one JSON object");
    assert!(status["pid"].is_null(), "no pid file, no pid: {status}");
    assert_eq!(
        status["repositories"].as_array().map(Vec::len),
        Some(0),
        "a home with no registry has no row: {status}"
    );

    // The pid file *is* what the module reads, and it reads the one in this home: a live file here is
    // what makes `status` say running and exit 0, which is the evidence that the verb reached its own
    // module with the resolved home rather than merely not crashing. Written by the test and only
    // read by `status` — a daemon this suite started would outlive it.
    fs::write(
        machine.home().join("daemon.pid"),
        format!(
            r#"{{"pid":{},"startedAt":"1970-01-01T00:00:00.000Z"}}"#,
            std::process::id()
        ),
    )
    .expect("write a live pid file");
    let running = machine.run_in(machine.home(), &["daemon", "status"]);
    assert_eq!(
        running.code, 0,
        "a live pid file is a running daemon: {}",
        running.stderr
    );
    assert_eq!(
        running.stdout,
        format!("running, pid {}\n", std::process::id()),
        "the daemon's own status line, from this home's pid"
    );

    // `mcp` is a real module too, and the fourth of the group stopped being one: a client that
    // closes stdin before saying hello asked for nothing, so the server answers exit 0 rather than a
    // refusal that names a task. Nothing reaches stdout either way — there was no request to answer.
    let mcp = machine.run_in(machine.home(), &["mcp"]);
    assert_eq!(mcp.code, 0, "a client-gone stdin is not a failure");
    assert!(mcp.stdout.is_empty(), "no request, no frame");
}

#[test]
fn an_unknown_name_exits_two_with_the_banner_on_stderr_and_nothing_on_stdout() {
    let machine = Machine::new("bogus");
    let run = machine.run_in(machine.home(), &["bogus"]);
    assert_eq!(run.code, 2);
    assert!(run.stdout.is_empty(), "a usage refusal writes no stdout");
    assert_eq!(
        run.stderr,
        format!("sangkar: unknown tool \"bogus\"\n{USAGE}"),
        "the reason, then the whole surface, and no other byte"
    );
}

#[test]
fn no_failure_path_writes_a_byte_to_stdout() {
    let machine = Machine::new("silent");
    let tree = machine.tree("tree");
    let arg = tree.display().to_string();
    let deeper = tree.join("nested");
    fs::create_dir_all(&deeper).expect("create the nested directory");

    let cases: [(&[&str], &Path); 5] = [
        (&["nosuchtool"], machine.home()),
        (&["daemon"], machine.home()),
        // A tool named wrongly: the parser's refusal plus the banner, both on stderr.
        (&["trace", "--repo-root", &arg], machine.home()),
        (
            &["status", "--nonsense", "--repo-root", &arg],
            machine.home(),
        ),
        // A refused index run: the gate's three lines, on stderr.
        (&["index", "--data-dir", &arg], &deeper),
    ];
    for (argv, cwd) in cases {
        let run = machine.run_in(cwd, argv);
        assert!(
            run.stdout.is_empty(),
            "`{}` wrote {} bytes to stdout: {:?}",
            argv.join(" "),
            run.stdout.len(),
            run.stdout
        );
        assert!(
            !run.stderr.is_empty(),
            "`{}` refused without saying why",
            argv.join(" ")
        );
        assert!(
            run.code == 1 || run.code == 2,
            "`{}` exited {}: a failure is 1 or 2",
            argv.join(" "),
            run.code
        );
    }
}

#[test]
fn a_tool_name_resolves_to_the_registry_and_answers_from_the_published_graph() {
    let machine = Machine::new("tool");
    let tree = machine.tree("tree");
    let data_dir = tree.join(".sangkar");
    fs::create_dir_all(&data_dir).expect("create the data directory");
    publish(&data_dir.join("graph.db"), "g-d00001");

    // `status` is the orientation tool: the cheapest answer that proves the whole path — the config,
    // the selection, the store, the context, the handler, the rendering, the exit code.
    let run = machine.run_in(
        machine.home(),
        &[
            "status",
            "--repo-root",
            &tree.display().to_string(),
            "--json",
        ],
    );
    assert_eq!(run.code, 0, "stderr was: {}", run.stderr);
    let envelope = envelope_of(&run);
    assert_eq!(envelope["status"], "ok");
    assert_eq!(
        envelope["read_status"]["generation"], "g-d00001",
        "the handler answered from the file the composition root opened"
    );
    assert!(
        envelope["payload"].is_object(),
        "an ok answer carries the status payload"
    );

    // A name that is not in the registry is refused before anything is opened, and the reason is
    // the only thing on the two streams.
    let unknown = machine.run_in(
        machine.home(),
        &["nosuchtool", "--repo-root", &tree.display().to_string()],
    );
    assert_eq!(unknown.code, 2);
    assert!(
        unknown
            .stderr
            .contains("sangkar: unknown tool \"nosuchtool\"")
    );
}

#[test]
fn a_missing_graph_is_bootstrapping_for_every_tool_but_status() {
    let machine = Machine::new("absent");
    let tree = machine.tree("tree");
    let arg = tree.display().to_string();

    // `status` is the one tool that answers an empty tree instead of failing: "no index yet" is its
    // whole job. Without `--json` the answer is the bare line, not an envelope.
    let status = machine.run_in(machine.home(), &["status", "--repo-root", &arg]);
    assert_eq!(status.code, 0);
    assert!(
        status.stdout.contains("no index at"),
        "the bare line names the file: {}",
        status.stdout
    );
    assert!(
        serde_json::from_str::<Value>(&status.stdout).is_err(),
        "the absent line is not an envelope: {}",
        status.stdout
    );

    // `status --json` is an envelope like every other tool: `bootstrapping`, exit 1.
    let status_json = machine.run_in(machine.home(), &["status", "--repo-root", &arg, "--json"]);
    assert_eq!(status_json.code, 1);
    let envelope = envelope_of(&status_json);
    assert_eq!(envelope["status"], "bootstrapping");
    assert_eq!(envelope["error"]["code"], "bootstrapping");

    // Every other tool answers a `bootstrapping` envelope and exits 1: it could not read a graph,
    // so it has not answered the question it was asked.
    let search = machine.run_in(
        machine.home(),
        &["search", "anything", "--repo-root", &arg, "--json"],
    );
    assert_eq!(search.code, 1);
    let envelope = envelope_of(&search);
    assert_eq!(envelope["status"], "bootstrapping");
    assert_eq!(envelope["error"]["code"], "bootstrapping");
    assert_eq!(envelope["error"]["retry_after_ms"], 5_000);
    assert!(
        envelope["read_status"].get("decisive").is_none(),
        "decisive is withdrawn from the wire: {envelope}"
    );
    assert!(
        envelope.get("next_tools").is_none(),
        "next_tools is withdrawn from the wire: {envelope}"
    );
}

/// POSIX-only: the worker command it names is `/bin/true`, which no Windows host has.
#[cfg(unix)]
#[test]
fn the_gate_accepts_a_named_tree_and_the_worker_returns_its_own_code() {
    let machine = Machine::new("index");
    let tree = machine.tree("tree");
    let arg = tree.display().to_string();
    let data_dir = tree.join(".sangkar");

    // A named tree is never questioned; the child is `/bin/true`, so the verb's code is the child's
    // own `0` and no index run happens in this process. `SANGKAR_WORKER_CMD` is the one seam that
    // names the child, which is exactly why the verb reads it through the config.
    let argv = ["index", "--repo-root", &arg, "--no-register"];
    let home = machine.home().display().to_string();
    let env = |name: &str| match name {
        "SANGKAR_HOME" | "HOME" => Some(home.clone()),
        "SANGKAR_WORKER_CMD" => Some("/bin/true".to_owned()),
        _ => None,
    };
    let argv: Vec<String> = argv.iter().map(|token| (*token).to_owned()).collect();
    let mut stdin = Cursor::new(Vec::new());
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = dispatch(&mut Invocation {
        argv,
        env: &env,
        cwd: tree.clone(),
        tty: false,
        stdin: &mut stdin,
        stdout: &mut stdout,
        stderr: &mut stderr,
    });
    assert_eq!(code, 0, "the child's own status is the verb's answer");
    assert!(stdout.is_empty(), "the verb writes no envelope");
    assert!(!data_dir.join("graph.db").exists(), "nothing was indexed");
}

/// Runs the dispatcher with `SANGKAR_WORKER_CMD` set to `worker`, for an index case that must see a
/// real child process end with a chosen status.
///
/// POSIX-only: every `worker` this is called with is a `#!/bin/sh` script.
#[cfg(unix)]
fn run_index_with_worker(machine: &Machine, cwd: &Path, argv: &[&str], worker: &Path) -> Run {
    let home = machine.home().display().to_string();
    let worker = worker.display().to_string();
    let env = |name: &str| match name {
        "SANGKAR_HOME" | "HOME" => Some(home.clone()),
        "SANGKAR_WORKER_CMD" => Some(worker.clone()),
        _ => None,
    };
    let argv: Vec<String> = argv.iter().map(|arg| (*arg).to_owned()).collect();
    let mut stdin = Cursor::new(Vec::new());
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = dispatch(&mut Invocation {
        argv,
        env: &env,
        cwd: cwd.to_path_buf(),
        tty: false,
        stdin: &mut stdin,
        stdout: &mut stdout,
        stderr: &mut stderr,
    });
    Run {
        code,
        stdout: String::from_utf8(stdout).expect("stdout is UTF-8"),
        stderr: String::from_utf8(stderr).expect("stderr is UTF-8"),
    }
}

/// A worker that prints noise on stdout and exits `status`: the noise must never reach the caller.
///
/// POSIX-only: the stub is a `#!/bin/sh` script made executable with `0o755`.
#[cfg(unix)]
fn worker_exiting(machine: &Machine, status: i32) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = machine.home().join(format!("worker-{status}"));
    fs::write(
        &path,
        format!("#!/bin/sh\necho WORKER-NOISE\nexit {status}\n"),
    )
    .expect("write the worker stub");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod the stub");
    path
}

/// POSIX-only: it drives `worker_exiting`, the `#!/bin/sh` stub it chmods to `0o755`.
#[cfg(unix)]
#[test]
fn index_json_answers_one_envelope_line_for_each_worker_outcome() {
    let machine = Machine::new("index-json");
    let tree = machine.tree("tree");
    let arg = tree.display().to_string();

    for status in [0, 2, 75, 3] {
        let worker = worker_exiting(&machine, status);
        let run = run_index_with_worker(
            &machine,
            &tree,
            &["index", "--json", "--repo-root", &arg, "--no-register"],
            &worker,
        );
        assert_eq!(run.code, status, "the worker's own exit is the verb's exit");
        assert!(
            !run.stdout.contains("WORKER-NOISE"),
            "worker output stays off stdout: {}",
            run.stdout
        );
        let lines: Vec<&str> = run.stdout.lines().collect();
        assert_eq!(
            lines.len(),
            1,
            "exactly one JSON line on stdout: {:?}",
            run.stdout
        );
        let envelope: Value =
            serde_json::from_str(lines[0]).expect("the line is one JSON document");
        assert!(
            envelope.get("status").is_some(),
            "an envelope: {}",
            lines[0]
        );
    }

    let mut statuses = Vec::new();
    for file in fs::read_dir(tree.join(".sangkar/telemetry")).expect("telemetry directory") {
        let raw = fs::read_to_string(file.expect("daily file").path()).expect("read log");
        assert!(!raw.contains("WORKER-NOISE"));
        statuses.extend(
            raw.lines()
                .map(|line| serde_json::from_str::<Value>(line).expect("an execution record")),
        );
    }
    let no_report = statuses
        .iter()
        .find(|entry| entry["exit_code"] == 0)
        .expect("worker exit 0");
    assert_eq!(no_report["status"], "error", "the worker did not publish");
    assert_eq!(no_report["error_code"], "internal");
    assert_eq!(no_report["exit_message"], "Internal error");

    // A worker that cannot start answers the failure envelope and exits 1, still on one line.
    let missing = machine.home().join("no-such-worker");
    let run = run_index_with_worker(
        &machine,
        &tree,
        &["index", "--json", "--repo-root", &arg, "--no-register"],
        &missing,
    );
    assert_eq!(run.code, 1);
    assert_eq!(run.stdout.lines().count(), 1, "one line: {:?}", run.stdout);
    assert_eq!(envelope_of(&run)["status"], "error");
    assert!(
        !tree.join(".sangkar").join("graph.db").exists(),
        "nothing was indexed"
    );
}

/// POSIX-only: it drives `worker_exiting`, the `#!/bin/sh` stub it chmods to `0o755`.
#[cfg(unix)]
#[test]
fn index_human_keeps_stdout_empty_and_the_worker_code() {
    let machine = Machine::new("index-human");
    let tree = machine.tree("tree");
    let arg = tree.display().to_string();
    let worker = worker_exiting(&machine, 2);

    let run = run_index_with_worker(
        &machine,
        &tree,
        &["index", "--repo-root", &arg, "--no-register"],
        &worker,
    );
    assert_eq!(run.code, 2);
    assert!(
        run.stdout.is_empty(),
        "the human run writes no envelope: {:?}",
        run.stdout
    );
}

#[test]
fn help_answers_on_stdout_and_a_refusal_answers_on_stderr() {
    let machine = Machine::new("help");

    let surface = machine.run_in(machine.home(), &["--help"]);
    assert_eq!(surface.code, 0);
    assert_eq!(surface.stdout, USAGE);
    assert!(surface.stderr.is_empty());

    // `sangkar help` is the same request spelled with a word.
    let spelled = machine.run_in(machine.home(), &["help"]);
    assert_eq!(spelled.code, 0);
    assert_eq!(spelled.stdout, USAGE);

    // A verb's block, answered before anything runs: `index --help` must not start a run.
    let verb = machine.run_in(machine.home(), &["index", "--help"]);
    assert_eq!(verb.code, 0);
    assert!(verb.stdout.starts_with("usage: sangkar index "));
    assert!(verb.stdout.contains("--yes"));

    // A tool's block, generated from the manifest the registry publishes.
    let tool = machine.run_in(machine.home(), &["trace", "--help"]);
    assert_eq!(tool.code, 0);
    assert!(tool.stdout.starts_with("sangkar trace [<query>] [options]"));
    assert!(tool.stdout.contains("--depth <integer>"));
}

/// Indexes one Rust file with the built binary, so the detail case below answers from a graph with
/// real symbols; the publication in [`publish`] has none to rank.
fn index_alpha(machine: &Machine, tree: &Path) {
    fs::create_dir_all(tree.join("src")).expect("create the source dir");
    fs::write(
        tree.join("src").join("lib.rs"),
        "pub fn alpha(x: u32) -> u32 {\n    beta(x)\n}\n\npub fn beta(x: u32) -> u32 {\n    x + 1\n}\n",
    )
    .expect("write the source");
    let indexed = Command::new(env!("CARGO_BIN_EXE_sangkar"))
        .args(["index", "--yes", "--no-register", "--repo-root"])
        .arg(tree)
        .env_clear()
        .env("SANGKAR_HOME", machine.home())
        .env("HOME", machine.home())
        .env("SANGKAR_TELEMETRY", "off")
        .output()
        .expect("run index");
    assert!(
        indexed.status.success(),
        "index failed: {}",
        String::from_utf8_lossy(&indexed.stderr)
    );
}

#[test]
fn detail_diagnostics_and_ranking_add_their_blocks_and_the_defaults_leave_them_out() {
    let machine = Machine::new("detail");
    let tree = machine.tree("tree");
    index_alpha(&machine, &tree);
    let arg = tree.display().to_string();

    let compact = machine.run_in(machine.home(), &["status", "--repo-root", &arg, "--json"]);
    let diagnostics = machine.run_in(
        machine.home(),
        &[
            "status",
            "--repo-root",
            &arg,
            "--json",
            "--detail",
            "diagnostics",
        ],
    );
    assert_eq!(compact.code, 0, "stderr was: {}", compact.stderr);
    assert_eq!(diagnostics.code, 0, "stderr was: {}", diagnostics.stderr);
    let compact = envelope_of(&compact);
    let diagnostics = envelope_of(&diagnostics);
    for block in ["config", "languages"] {
        assert!(
            compact["payload"].get(block).is_none(),
            "the default omits {block}: {compact}"
        );
        assert!(
            diagnostics["payload"].get(block).is_some(),
            "diagnostics carries {block}: {diagnostics}"
        );
    }
    assert!(compact["payload"]["graph"].get("size_bytes").is_none());
    assert!(diagnostics["payload"]["graph"]["size_bytes"].is_number());
    assert!(diagnostics["payload"]["graph"]["db_path"].is_string());
    assert_eq!(
        compact["payload"]["project"], diagnostics["payload"]["project"],
        "detail adds blocks; it does not change the project block"
    );

    let plain = machine.run_in(
        machine.home(),
        &["search", "alpha", "--repo-root", &arg, "--json"],
    );
    let ranked = machine.run_in(
        machine.home(),
        &[
            "search",
            "alpha",
            "--repo-root",
            &arg,
            "--json",
            "--detail",
            "ranking",
        ],
    );
    assert_eq!(plain.code, 0, "stderr was: {}", plain.stderr);
    assert_eq!(ranked.code, 0, "stderr was: {}", ranked.stderr);
    let plain = envelope_of(&plain);
    let ranked = envelope_of(&ranked);
    let plain_hit = &plain["payload"]["results"][0];
    let ranked_hit = &ranked["payload"]["results"][0];
    assert!(plain_hit.is_object(), "the search found alpha: {plain}");
    assert!(
        plain_hit.get("score").is_none() && plain_hit.get("degree").is_none(),
        "the default hides the ranking evidence: {plain_hit}"
    );
    assert!(
        ranked_hit["score"].is_number(),
        "ranking carries the bm25 score: {ranked_hit}"
    );
    assert!(
        ranked_hit["degree"].is_object(),
        "ranking carries the degree pair: {ranked_hit}"
    );
    assert_eq!(
        plain["payload"]["results"].as_array().map(Vec::len),
        ranked["payload"]["results"].as_array().map(Vec::len),
        "detail changes the shape of each hit, not the hits"
    );
}

#[test]
fn the_registry_order_and_every_schema_match_the_recorded_tools_list_frame() {
    let vector = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("vectors")
        .join("mcp_session.ndjson");
    let session = fs::read_to_string(&vector).expect("read the recorded session");
    let mut listed: Option<Value> = None;
    for line in session.lines().filter(|line| !line.trim().is_empty()) {
        let record: Value = serde_json::from_str(line).expect("a recorded line");
        if record["dir"] != "s2c" {
            continue;
        }
        let raw = record["raw"].as_str().expect("a recorded frame");
        let frame: Value = serde_json::from_str(raw).expect("a JSON-RPC frame");
        if frame["result"]["tools"].is_array() {
            listed = Some(frame["result"]["tools"].clone());
            break;
        }
    }
    let recorded = listed
        .expect("the session carries a tools/list answer")
        .as_array()
        .cloned();
    let recorded = recorded.expect("tools/list answers an array");
    let expected = tools_list::with_detail_additions(&recorded);

    let names: Vec<&str> = TOOLS.iter().map(|tool| tool.name).collect();
    assert_eq!(
        names,
        TOOL_NAMES.to_vec(),
        "the registry order is the published surface's order"
    );
    assert_eq!(
        recorded.len(),
        TOOLS.len(),
        "the recorded surface has seven tools"
    );

    for (index, (frame, tool)) in expected.iter().zip(TOOLS.iter()).enumerate() {
        assert_eq!(
            frame["name"].as_str(),
            Some(tool.name),
            "the recorded tool at {index} is {}",
            tool.name
        );
        let derived = tool.descriptor();
        // Serialised, not just compared as a value: `preserve_order` makes the string a statement
        // about the key order the TypeScript sent, which a map comparison would not make.
        assert_eq!(
            serde_json::to_string(frame).expect("the recorded entry"),
            serde_json::to_string(&derived).expect("the derived entry"),
            "the {} descriptor differs from the recorded frame",
            tool.name
        );
    }
}
