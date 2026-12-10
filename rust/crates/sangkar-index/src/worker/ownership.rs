//! Who owns the graph at a data dir, decided before the worker creates or locks anything.
//!
//! The default data dir is `<checkout>/.sangkar`, and `--data-dir` can name any other path. Two
//! checkouts that write one `graph.db` corrupt each other's generations, and a graph copied from a
//! sibling carries the sibling's identity. The classifier therefore refuses every destination it cannot
//! prove is this checkout's own, or a same-family copy it may repair.
//!
//! [`precheck_destination`] reads path metadata only and creates nothing, so the worker runs it before
//! `create_dir_all` and before the lock. [`inspect_destination`] adds the entry probe and reads the
//! recorded owner from the graph. Both are side-effect free and never open a writer. This is the
//! classification, not the lock: the caller holds `write.lock` and classifies again, because a file can
//! change between the probe and the take.

use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use sangkar_core::config::DATA_DIR_NAME;
use sangkar_core::errors::{AppError, ErrorCode};
use sangkar_core::paths::strip_verbatim;
use sangkar_core::platform::file_link_info;
use sangkar_core::registry::{canonical_root, git_common_dir, linked_common_dir};
use sangkar_store::db::inspect_graph_identity;

use super::DATABASE_FILE;

/// Every file a writer or the gitignore step would touch in the data dir. Each must be absent or an
/// unshared regular file. A link or a second name would let a write land in a file another checkout
/// still reads. `ensure_data_dir_ignore_file` writes through `.gitignore`, so an alias there is the same
/// hazard as one on the graph.
const GUARDED_ENTRIES: [&str; 6] = [
    DATABASE_FILE,
    "graph.db-wal",
    "graph.db-shm",
    "graph.db-journal",
    "write.lock",
    ".gitignore",
];

/// What the graph at a data dir is, once it is known to be safe to use or repair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    /// No `graph.db` here. The caller creates the graph.
    Missing,
    /// The graph's recorded `project_root` is this checkout. The caller opens it.
    Owned,
    /// The graph was written by another checkout of the same Git family that still exists, and the
    /// file is not shared with that checkout's standard data dir. The caller may take it over as a
    /// repair; it is not this checkout's graph yet.
    RepairCopy,
}

/// The path-only half of the classification, safe before anything is created or locked.
///
/// A linked worktree's data dir must sit strictly inside that checkout. Outside it, the dir could be a
/// sibling's or the main checkout's store, and a path that routes through another checkout's admin
/// directory would let two checkouts write one graph. A symlink or reparse component below the checkout
/// is refused because the path it names is not the path the caller spelled. A primary checkout keeps
/// its ordinary private custom data dirs, since its layout leaves nothing to route around.
pub fn precheck_destination(repo_root: &Path, data_dir: &Path) -> Result<(), AppError> {
    let checkout = checkout_root(repo_root)?;
    if !data_dir.is_absolute() {
        return Err(refuse(
            format!("data dir {} is not absolute", data_dir.display()),
            "pass an absolute --data-dir",
        ));
    }
    let linked = linked_common_dir(&checkout).is_some();
    let Some((base, rel)) = split_checkout(&checkout, data_dir) else {
        if linked {
            return Err(refuse(
                format!(
                    "linked checkout {} keeps its data dir inside itself; {} is outside it",
                    checkout.display(),
                    data_dir.display()
                ),
                "point --data-dir inside the checkout",
            ));
        }
        return Ok(());
    };

    let mut walked = base;
    for part in rel.components() {
        let Component::Normal(name) = part else {
            return Err(refuse(
                format!(
                    "data dir {} names a path that is not plain",
                    data_dir.display()
                ),
                "remove '.' and '..' from --data-dir",
            ));
        };
        if name.eq_ignore_ascii_case(".git") {
            return Err(refuse(
                format!(
                    "data dir {} is inside a Git administrative path",
                    data_dir.display()
                ),
                "choose a data dir outside .git",
            ));
        }
        walked.push(name);
        match fs::symlink_metadata(&walked) {
            Ok(meta) if is_link(&meta) => {
                return Err(refuse(
                    format!(
                        "{} is a symlink or reparse point below the checkout",
                        walked.display()
                    ),
                    "use a real directory for the data dir",
                ));
            }
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(AppError::internal(format!(
                    "cannot stat {}: {error}",
                    walked.display()
                )));
            }
        }
        if fs::symlink_metadata(walked.join(".git")).is_ok() {
            return Err(refuse(
                format!(
                    "{} is another checkout; the data dir would live inside it",
                    walked.display()
                ),
                "choose a data dir that is not inside a nested checkout",
            ));
        }
    }

    if linked {
        let Some(common) = git_common_dir(&checkout) else {
            return Err(refuse(
                format!(
                    "linked checkout {} has no Git common dir",
                    checkout.display()
                ),
                "re-create the worktree with git worktree add",
            ));
        };
        if checkout.join(rel).starts_with(&common) {
            return Err(refuse(
                format!(
                    "data dir {} is inside the Git common dir",
                    data_dir.display()
                ),
                "point --data-dir inside the checkout, outside .git",
            ));
        }
    }
    Ok(())
}

/// The classification: [`precheck_destination`], then the entry probe, then the graph's recorded owner.
///
/// Every refusal is `wrong_project_db`, because each one means the destination belongs to, or cannot be
/// proven to belong to, this checkout:
/// - a path the precheck refuses: a link below the checkout, a nested checkout, a Git admin path;
/// - a guarded entry that is a link, not a regular file, or has more than one name: a write could land
///   in a file another checkout reads;
/// - a graph with no recorded `project_root`, or whose recorded root no longer resolves: the owner
///   cannot be proven;
/// - a recorded root that is neither this checkout nor a same-family checkout: a foreign graph;
/// - a same-family graph that is the same directory or file as the recorded owner's standard data dir:
///   one store with two owners.
///
/// A store-level refusal (sidecar present, corrupt or WAL header, `schema_too_new`) passes through with
/// its own code from [`inspect_graph_identity`]. Reads metadata and the graph header only.
pub fn inspect_destination(repo_root: &Path, data_dir: &Path) -> Result<Destination, AppError> {
    precheck_destination(repo_root, data_dir)?;
    let checkout = checkout_root(repo_root)?;
    if !probe_entries(data_dir)? {
        return Ok(Destination::Missing);
    }

    let graph = data_dir.join(DATABASE_FILE);
    let Some(identity) = inspect_graph_identity(&graph)? else {
        return Ok(Destination::Missing);
    };
    let Some(recorded) = identity.project_root else {
        return Err(refuse(
            format!(
                "{} records no project_root; its owner is unknown",
                graph.display()
            ),
            "remove the graph or point --data-dir at a fresh directory",
        ));
    };
    let Ok(owner) = fs::canonicalize(&recorded) else {
        return Err(refuse(
            format!(
                "recorded project_root {recorded} no longer resolves; the checkout moved or was removed"
            ),
            "remove the graph or point --data-dir at a fresh directory",
        ));
    };
    let owner = strip_verbatim(&owner);

    if owner == checkout {
        return Ok(Destination::Owned);
    }
    if !same_family(&checkout, &owner) {
        return Err(refuse(
            format!(
                "{} belongs to {}, which is not in this checkout's Git family",
                graph.display(),
                owner.display()
            ),
            "point --data-dir at this checkout's own data dir",
        ));
    }
    if shares_store(&owner, data_dir, &graph)? {
        return Err(refuse(
            format!(
                "{} is physically shared with {}'s data dir",
                graph.display(),
                owner.display()
            ),
            "break the share by giving this checkout its own data dir",
        ));
    }
    Ok(Destination::RepairCopy)
}

/// The canonical checkout root. A path that names no directory is `not_found`, not a classification.
fn checkout_root(repo_root: &Path) -> Result<PathBuf, AppError> {
    let root = canonical_root(repo_root, None);
    if root.is_dir() {
        return Ok(root);
    }
    Err(AppError::new(
        ErrorCode::NOT_FOUND,
        format!("{} is not a directory", repo_root.display()),
    )
    .with_hint("pass the checkout root"))
}

/// Splits `data_dir` at the shortest ancestor that canonicalises to `checkout`, and returns that
/// ancestor in the spelling `data_dir` uses with the remainder below it.
///
/// The shortest match is the root itself. A deeper match could be a symlink inside the checkout that
/// points back at it, and the walk must see that symlink as a component below the root.
#[must_use]
fn split_checkout<'a>(checkout: &Path, data_dir: &'a Path) -> Option<(PathBuf, &'a Path)> {
    let base = data_dir
        .ancestors()
        .skip(1)
        .filter(|ancestor| {
            fs::canonicalize(ancestor).is_ok_and(|path| strip_verbatim(&path) == checkout)
        })
        .last()?;
    let rel = data_dir.strip_prefix(base).ok()?;
    Some((base.to_path_buf(), rel))
}

/// A symlink, or on Windows any reparse point such as a junction. Both redirect a path, so neither may
/// sit in a data dir's path below the checkout.
#[must_use]
#[cfg(windows)]
fn is_link(meta: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
}

#[must_use]
#[cfg(not(windows))]
fn is_link(meta: &Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Whether the guarded entries are absent or unshared regular files, and whether `graph.db` exists.
///
/// Absent entries pass because the worker creates them itself; a file it creates has one name. Reads
/// metadata only, so it cannot create or repair anything.
fn probe_entries(data_dir: &Path) -> Result<bool, AppError> {
    let mut graph_present = false;
    for name in GUARDED_ENTRIES {
        let path = data_dir.join(name);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(AppError::internal(format!(
                    "cannot stat {}: {error}",
                    path.display()
                )));
            }
        };
        if is_link(&meta) {
            return Err(refuse(
                format!(
                    "{} is a link; the graph's files must be plain files",
                    path.display()
                ),
                "replace the link with the real file or point --data-dir elsewhere",
            ));
        }
        if !meta.is_file() {
            return Err(refuse(
                format!("{} is not a regular file", path.display()),
                "remove it or point --data-dir elsewhere",
            ));
        }
        let links = file_link_info(&path)
            .map_err(|error| {
                AppError::internal(format!(
                    "cannot read the identity of {}: {error}",
                    path.display()
                ))
            })?
            .link_count();
        if links > 1 {
            return Err(refuse(
                format!(
                    "{} has {links} names; a hard link shares the file with another path",
                    path.display()
                ),
                "replace the hard link with a private copy or point --data-dir elsewhere",
            ));
        }
        if name == DATABASE_FILE {
            graph_present = true;
        }
    }
    Ok(graph_present)
}

/// Whether two checkouts share one Git common directory. Both must be real checkouts: `git_common_dir`
/// accepts a linked worktree only through its `gitdir` backlink, so a copied gitfile does not join a
/// family.
#[must_use]
fn same_family(checkout: &Path, owner: &Path) -> bool {
    match (git_common_dir(checkout), git_common_dir(owner)) {
        (Some(ours), Some(theirs)) => ours == theirs,
        _ => false,
    }
}

/// Whether `data_dir` and the recorded owner's standard data dir are one directory or one graph file.
///
/// A copy has its own inode, so only a shared store matches. A file whose identity cannot be read is a
/// refusal, not a guess: an unknown proof does not clear the share. A missing owner graph is no share.
fn shares_store(owner: &Path, data_dir: &Path, graph: &Path) -> Result<bool, AppError> {
    let owner_dir = owner.join(DATA_DIR_NAME);
    if let (Ok(ours), Ok(theirs)) = (fs::canonicalize(data_dir), fs::canonicalize(&owner_dir))
        && ours == theirs
    {
        return Ok(true);
    }

    let owner_graph = owner_dir.join(DATABASE_FILE);
    let theirs = match file_link_info(&owner_graph) {
        Ok(info) => info,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => {
            return Err(AppError::internal(format!(
                "cannot read the identity of {}: {error}",
                owner_graph.display()
            )));
        }
    };
    let ours = file_link_info(graph).map_err(|error| {
        AppError::internal(format!(
            "cannot read the identity of {}: {error}",
            graph.display()
        ))
    })?;
    Ok(ours.volume() == theirs.volume() && ours.file_index() == theirs.file_index())
}

/// The one refusal this module returns. `wrong_project_db` is the existing code for "this store is
/// not this project's", and every failure here is that or an unproven owner.
fn refuse(message: impl Into<String>, hint: &str) -> AppError {
    AppError::new(ErrorCode::WRONG_PROJECT_DB, message).with_hint(hint)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use sangkar_core::errors::{AppError, ErrorCode};
    use sangkar_core::registry::canonical_root;
    use sangkar_store::db::open_writer;
    use sangkar_store::migrate::migrate;
    use sangkar_store::publish::seal;

    use super::{DATABASE_FILE, Destination, inspect_destination, precheck_destination};

    /// A temporary directory that removes itself, so no fixture outlives its test.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0);
            let unique = format!(
                "sangkar-index-ownership-{label}-{}-{nanos}-{}",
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
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A git command with a fixed identity and no inherited repository environment.
    fn git(cwd: &Path, args: &[&str]) {
        let output = Command::new("git")
            .arg("-C")
            .arg(cwd)
            .args([
                "-c",
                "user.name=sangkar",
                "-c",
                "user.email=sangkar@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// A primary checkout with one commit, so `git worktree add` has a branch point.
    fn primary_checkout(parent: &Path, name: &str) -> PathBuf {
        let root = parent.join(name);
        fs::create_dir_all(&root).expect("create the checkout");
        git(&root, &["init", "-q"]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "init"]);
        canonical_root(&root, None)
    }

    /// A linked worktree of `main`, checked out detached so no branch name is needed.
    fn linked_checkout(main: &Path, parent: &Path, name: &str) -> PathBuf {
        let root = parent.join(name);
        let root_text = root.to_str().expect("utf-8 temp path");
        git(main, &["worktree", "add", "-q", "--detach", root_text]);
        canonical_root(&root, None)
    }

    /// A migrated graph sealed the way publish seals a stage. `project_root` is recorded only when given.
    fn sealed_graph(path: &Path, project_root: Option<&Path>) {
        let mut writer = open_writer(path).expect("create the graph");
        migrate(writer.connection_mut()).expect("migrate the graph");
        if let Some(root) = project_root {
            writer
                .connection()
                .execute(
                    "INSERT INTO meta (key, value) VALUES ('project_root', ?1)",
                    [root.to_str().expect("utf-8 temp path")],
                )
                .expect("record the project root");
        }
        writer.close().expect("close the writer");
        seal(path).expect("seal the graph");
    }

    /// Every entry in the directory with its bytes. Empty when the directory does not exist.
    fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        if !dir.exists() {
            return BTreeMap::new();
        }
        fs::read_dir(dir)
            .expect("list the directory")
            .map(|entry| {
                let entry = entry.expect("read a directory entry");
                let bytes = fs::read(entry.path()).expect("read the entry");
                (entry.file_name().to_string_lossy().into_owned(), bytes)
            })
            .collect()
    }

    fn classify(root: &Path, data_dir: &Path) -> Result<Destination, AppError> {
        inspect_destination(root, data_dir)
    }

    fn refusal(result: Result<Destination, AppError>) -> AppError {
        match result {
            Ok(destination) => panic!("expected a refusal, got {destination:?}"),
            Err(error) => error,
        }
    }

    #[test]
    fn an_absent_data_dir_is_missing_and_nothing_is_created() {
        let dir = TempDir::new("missing");
        let root = primary_checkout(dir.path(), "main");
        let data_dir = root.join(".sangkar");

        precheck_destination(&root, &data_dir).expect("precheck a private custom dir");
        assert_eq!(
            classify(&root, &data_dir).expect("classify"),
            Destination::Missing
        );
        assert!(!data_dir.exists(), "the probe created the data dir");
    }

    #[test]
    fn an_empty_data_dir_is_missing_and_its_bytes_stay_put() {
        let dir = TempDir::new("empty-dir");
        let root = primary_checkout(dir.path(), "main");
        let data_dir = root.join(".sangkar");
        fs::create_dir_all(&data_dir).expect("create the data dir");
        let before = snapshot(&data_dir);

        assert_eq!(
            classify(&root, &data_dir).expect("classify"),
            Destination::Missing
        );
        assert_eq!(snapshot(&data_dir), before);
    }

    #[test]
    fn a_graph_recorded_for_this_checkout_is_owned() {
        let dir = TempDir::new("owned");
        let root = primary_checkout(dir.path(), "main");
        let data_dir = root.join(".sangkar");
        fs::create_dir_all(&data_dir).expect("create the data dir");
        sealed_graph(&data_dir.join(DATABASE_FILE), Some(&root));
        let before = snapshot(&data_dir);

        assert_eq!(
            classify(&root, &data_dir).expect("classify"),
            Destination::Owned
        );
        assert_eq!(snapshot(&data_dir), before);
    }

    #[test]
    fn a_copy_of_a_same_family_sibling_graph_is_repair_copy() {
        let dir = TempDir::new("repair");
        let main = primary_checkout(dir.path(), "main");
        let sibling = linked_checkout(&main, dir.path(), "sibling");
        let target = linked_checkout(&main, dir.path(), "target");

        let sibling_data = sibling.join(".sangkar");
        fs::create_dir_all(&sibling_data).expect("create the sibling data dir");
        sealed_graph(&sibling_data.join(DATABASE_FILE), Some(&sibling));

        let target_data = target.join(".sangkar");
        fs::create_dir_all(&target_data).expect("create the target data dir");
        fs::copy(
            sibling_data.join(DATABASE_FILE),
            target_data.join(DATABASE_FILE),
        )
        .expect("copy the sibling graph");
        let before = snapshot(&target_data);

        assert_eq!(
            classify(&target, &target_data).expect("classify"),
            Destination::RepairCopy
        );
        assert_eq!(snapshot(&target_data), before);
    }

    #[test]
    fn a_graph_recorded_for_an_unrelated_repo_is_refused() {
        let dir = TempDir::new("foreign");
        let root = primary_checkout(dir.path(), "main");
        let other = primary_checkout(dir.path(), "other");
        let data_dir = root.join(".sangkar");
        fs::create_dir_all(&data_dir).expect("create the data dir");
        sealed_graph(&data_dir.join(DATABASE_FILE), Some(&other));
        let before = snapshot(&data_dir);

        let error = refusal(classify(&root, &data_dir));
        assert_eq!(error.code, ErrorCode::WRONG_PROJECT_DB);
        assert_eq!(snapshot(&data_dir), before);
    }

    #[test]
    fn an_unrecorded_or_moved_owner_is_refused() {
        let dir = TempDir::new("unrecorded");
        let root = primary_checkout(dir.path(), "main");
        let data_dir = root.join(".sangkar");
        fs::create_dir_all(&data_dir).expect("create the data dir");
        let graph = data_dir.join(DATABASE_FILE);

        sealed_graph(&graph, None);
        let before = snapshot(&data_dir);
        assert_eq!(
            refusal(classify(&root, &data_dir)).code,
            ErrorCode::WRONG_PROJECT_DB
        );
        assert_eq!(snapshot(&data_dir), before);

        fs::remove_file(&graph).expect("remove the unrecorded graph");
        sealed_graph(&graph, Some(&dir.path().join("gone")));
        let before = snapshot(&data_dir);
        assert_eq!(
            refusal(classify(&root, &data_dir)).code,
            ErrorCode::WRONG_PROJECT_DB
        );
        assert_eq!(snapshot(&data_dir), before);
    }

    #[test]
    fn a_hard_linked_graph_is_refused() {
        let dir = TempDir::new("hardlink");
        let root = primary_checkout(dir.path(), "main");
        let data_dir = root.join(".sangkar");
        fs::create_dir_all(&data_dir).expect("create the data dir");
        let elsewhere = dir.path().join("elsewhere.db");
        sealed_graph(&elsewhere, Some(&root));
        fs::hard_link(&elsewhere, data_dir.join(DATABASE_FILE)).expect("hard-link the graph");
        let before = snapshot(&data_dir);

        assert_eq!(
            refusal(classify(&root, &data_dir)).code,
            ErrorCode::WRONG_PROJECT_DB
        );
        assert_eq!(snapshot(&data_dir), before);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_graph_is_refused() {
        let dir = TempDir::new("symlink");
        let root = primary_checkout(dir.path(), "main");
        let data_dir = root.join(".sangkar");
        fs::create_dir_all(&data_dir).expect("create the data dir");
        let elsewhere = dir.path().join("elsewhere.db");
        sealed_graph(&elsewhere, Some(&root));
        std::os::unix::fs::symlink(&elsewhere, data_dir.join(DATABASE_FILE))
            .expect("symlink the graph");
        let before = snapshot(&data_dir);

        assert_eq!(
            refusal(classify(&root, &data_dir)).code,
            ErrorCode::WRONG_PROJECT_DB
        );
        assert_eq!(snapshot(&data_dir), before);
    }

    #[test]
    fn a_wal_or_tampered_graph_is_refused() {
        let dir = TempDir::new("tampered");
        let root = primary_checkout(dir.path(), "main");
        let data_dir = root.join(".sangkar");
        fs::create_dir_all(&data_dir).expect("create the data dir");
        let graph = data_dir.join(DATABASE_FILE);

        fs::write(&graph, vec![b'x'; 128]).expect("write a non-SQLite file");
        let before = snapshot(&data_dir);
        assert!(classify(&root, &data_dir).is_err());
        assert_eq!(snapshot(&data_dir), before);

        fs::remove_file(&graph).expect("remove the non-SQLite file");
        sealed_graph(&graph, Some(&root));
        let mut bytes = fs::read(&graph).expect("read the sealed graph");
        bytes[18] = 2;
        bytes[19] = 2;
        fs::write(&graph, bytes).expect("mark the graph WAL");
        let before = snapshot(&data_dir);
        assert!(classify(&root, &data_dir).is_err());
        assert_eq!(snapshot(&data_dir), before);
    }

    #[test]
    fn a_linked_checkout_keeps_its_data_dir_inside_itself() {
        let dir = TempDir::new("containment");
        let main = primary_checkout(dir.path(), "main");
        let wt = linked_checkout(&main, dir.path(), "wt");
        let outside = dir.path().join("outside");

        assert_eq!(
            precheck_destination(&wt, &outside)
                .expect_err("outside the checkout")
                .code,
            ErrorCode::WRONG_PROJECT_DB
        );
        assert!(precheck_destination(&wt, &wt).is_err());
        assert!(precheck_destination(&wt, &wt.join(".git").join("sangkar")).is_err());

        let nested = wt.join("vendor").join("nested");
        fs::create_dir_all(nested.join(".git")).expect("create a nested checkout");
        assert!(precheck_destination(&wt, &nested.join(".sangkar")).is_err());

        precheck_destination(&wt, &wt.join(".sangkar")).expect("inside the checkout");
        precheck_destination(&main, &outside)
            .expect("a primary checkout keeps a private custom dir");
        assert!(!outside.exists(), "the precheck created a directory");
        assert!(
            !wt.join(".sangkar").exists(),
            "the precheck created a directory"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_below_a_linked_checkout_is_refused() {
        let dir = TempDir::new("link-below");
        let main = primary_checkout(dir.path(), "main");
        let wt = linked_checkout(&main, dir.path(), "wt");
        let real = wt.join("real");
        fs::create_dir_all(&real).expect("create the real dir");
        std::os::unix::fs::symlink(&real, wt.join("link")).expect("symlink a component");

        assert!(precheck_destination(&wt, &wt.join("link").join(".sangkar")).is_err());
    }
}
