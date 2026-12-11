//! The verified linked checkouts of one Git repository.
//!
//! Why a verified set and not the listing: `git worktree add` makes a second checkout of one
//! repository, and the daemon cannot watch a checkout it does not know about. So one pass asks Git
//! which checkouts exist and then proves each answer from disk — a filter that only read the listing
//! would repeat the listing's own claims, and a stale `worktrees/` entry or a hand-copied `.git`
//! gitfile would come back as a checkout.
//!
//! This module produces candidates and nothing else. Registering one, deciding whether to index it
//! and opening its watcher belong to the reconciler; [`list_linked`] is the seam.
//!
//! # How Git's answer is framed
//!
//! Measured on git 2.53: each porcelain line is one token, every token ends in NUL, and one extra
//! empty token closes a record. A record is `worktree <path>`, then zero or more attribute tokens
//! (`HEAD <sha>`, `branch <ref>` or `detached`, `bare`, `locked[ <reason>]`, `prunable <reason>`),
//! then the closing token; records are separated by `\0\0` and the whole listing ends in NUL. A
//! successful listing always carries at least the anchor's own record, so an empty one is not a
//! listing.
//!
//! `-z` is mandatory rather than tidy: a path may contain a space, a tab or a newline, so splitting a
//! record on whitespace or a line break would turn one checkout into two plausible-looking paths.
//! NUL is the one byte a path cannot contain, which is why it separates the fields, and a path is
//! decoded as an OS path ([`os_path`]) instead of text.
//!
//! # What is dropped, and why dropping it is safe
//!
//! - a record this version cannot read: a header that is not `worktree `, a path that is not a valid
//!   OS path, or an attribute not listed above. Dropping a candidate costs a checkout the registry
//!   can still add by hand; guessing at an unknown shape risks indexing a tree that is not this
//!   repository's. Each drop is one `worktrees.row_skipped` debug line, because a future Git adding
//!   an attribute would otherwise look like a repository that lost its checkouts;
//! - `bare`: the record names the repository itself, not a checkout of it;
//! - `prunable`: Git's own verdict that the administrative entry no longer names a usable checkout;
//! - an absent path: [`fs::canonicalize`] is the existence test, so a removed directory is dropped by
//!   the same call that produces the returned spelling, and this covers a *locked* checkout, whose
//!   record is not marked `prunable` even after its directory is gone;
//! - anything [`linked_common_dir`] does not claim as a linked checkout of *this* common directory:
//!   the primary checkout, a checkout of another repository, and a copied gitfile whose admin
//!   backlink names a different root. Identity is re-derived from the administrative directory,
//!   never read off the listing;
//! - the anchor itself, so a root that is already a linked checkout does not come back as a second
//!   registration of the tree the pass started from.
//!
//! Duplicates are dropped while keeping the listing's order, so two passes over one repository
//! produce the same vector and a caller can compare candidates by equality.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use sangkar_core::log;
use sangkar_core::paths::{same_path, strip_verbatim};
use sangkar_core::registry::linked_common_dir;
use serde_json::Value;

/// The linked checkouts of the repository `anchor` belongs to, canonical and in listing order.
///
/// `anchor` is any checkout of the repository whose `.git` holds the worktree list; `common` is that
/// repository's common directory (what `git_common_dir` answers for the anchor), and every candidate
/// must prove, through its own administrative backlink, that it belongs to it.
///
/// `Err` is a listing that could not be read or could not be understood — a `git` that is missing, an
/// anchor that is not a repository, non-zero exit, a truncated or empty listing, or a `common` that
/// cannot be resolved. None of those may collapse into `Ok(vec![])`: "this repository has no linked
/// checkouts" and "the question could not be answered" are different facts, and the caller acts on
/// the difference.
pub fn list_linked(anchor: &Path, common: &Path) -> Result<Vec<PathBuf>, String> {
    let listing = run_listing(anchor)?;
    verified_candidates(&listing, anchor, common)
}

/// `git worktree list --porcelain -z` at `anchor`, as the bytes Git wrote.
///
/// Both stdio ends are ours: stdin is null so a Git that decided to ask something cannot block the
/// daemon, and the three location overrides are removed so an inherited `GIT_DIR` cannot point this
/// question at a different repository than the anchor names.
fn run_listing(anchor: &Path) -> Result<Vec<u8>, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(anchor)
        .args(["worktree", "list", "--porcelain", "-z"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .stdin(Stdio::null())
        .output()
        .map_err(|error| {
            format!(
                "git worktree list could not run in {}: {error}",
                anchor.display()
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "git worktree list failed in {} ({}): {}",
            anchor.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

/// The candidates a listing names once every claim in it has been checked against disk.
///
/// `anchor` and `common` mean what they mean in [`list_linked`]; the listing is a parameter so a test
/// can present the records Git would never print and assert they are refused anyway.
fn verified_candidates(
    listing: &[u8],
    anchor: &Path,
    common: &Path,
) -> Result<Vec<PathBuf>, String> {
    let common = canonical_common(common)?;
    let anchor = fs::canonicalize(anchor)
        .map(|path| strip_verbatim(&path))
        .unwrap_or_else(|_| strip_verbatim(anchor));
    let mut seen = HashSet::new();
    let mut candidates = Vec::new();
    for row in parse_rows(listing)? {
        if row.bare || row.prunable {
            continue;
        }
        // `canonicalize` is the absence test: a checkout whose directory was removed has nothing to
        // index, and the returned spelling has to be canonical anyway.
        let Ok(path) = fs::canonicalize(&row.path) else {
            continue;
        };
        let path = strip_verbatim(&path);
        if path == anchor {
            continue;
        }
        // The listing said this is a checkout; only the administrative directory gets to confirm it,
        // so the two common directories are compared as paths, not as spellings: Windows answers
        // this one with a verbatim prefix and the caller's may be plain.
        let Some(linked) = linked_common_dir(&path) else {
            continue;
        };
        if !same_path(&linked, &common) {
            continue;
        }
        if seen.insert(path.clone()) {
            candidates.push(path);
        }
    }
    Ok(candidates)
}

/// The anchor's common directory resolved against the filesystem, or `Err` when it cannot be read —
/// in which case no candidate could ever be verified and an empty answer would be a lie.
fn canonical_common(common: &Path) -> Result<PathBuf, String> {
    fs::canonicalize(common).map_err(|error| {
        format!(
            "the anchor's common directory {} is unreadable: {error}",
            common.display()
        )
    })
}

/// One record of a `-z` listing, reduced to the facts the filter reads.
struct Row {
    /// The path Git spelled, decoded as an OS path.
    path: PathBuf,
    /// `bare`: the record names a bare repository, not a checkout of it.
    bare: bool,
    /// `prunable`: Git's own verdict that this administrative entry is no longer usable.
    prunable: bool,
}

/// Every record in `listing` this version understands, in listing order.
///
/// `Err` is reserved for the framing itself being wrong — a listing that is empty, has no closing
/// token, or ends mid-record — because none of those describe a repository's checkouts. A single
/// record that cannot be read is a different thing: it is skipped with one debug line, so an
/// unfamiliar future record costs that one candidate rather than the whole answer.
fn parse_rows(listing: &[u8]) -> Result<Vec<Row>, String> {
    if listing.is_empty() {
        return Err("the worktree listing is empty".to_owned());
    }
    let Some(body) = listing.strip_suffix(b"\0") else {
        return Err("the worktree listing does not end in a NUL terminator".to_owned());
    };
    let mut rows = Vec::new();
    let mut tokens: Vec<&[u8]> = Vec::new();
    // `body` still ends in the NUL of the last record's closing token, so the split yields one empty
    // token per record boundary and nothing more to interpret.
    for token in body.split(|byte| *byte == b'\0') {
        if !token.is_empty() {
            tokens.push(token);
            continue;
        }
        match row(&tokens) {
            Ok(parsed) => rows.push(parsed),
            Err(reason) => log::debug(
                "worktrees.row_skipped",
                &[("reason", Value::String(reason.to_owned()))],
            ),
        }
        tokens.clear();
    }
    if !tokens.is_empty() {
        return Err("the worktree listing ends in a record with no closing token".to_owned());
    }
    Ok(rows)
}

/// One record's tokens, or the reason this version drops it.
fn row(tokens: &[&[u8]]) -> Result<Row, &'static str> {
    let (header, attributes) = tokens
        .split_first()
        .ok_or("a record with no worktree line")?;
    let raw_path = header
        .strip_prefix(b"worktree ")
        .ok_or("a record whose first line is not a worktree line")?;
    if raw_path.is_empty() {
        return Err("a worktree line with no path");
    }
    let path = os_path(raw_path).ok_or("a worktree path that is not a valid OS path")?;
    let mut bare = false;
    let mut prunable = false;
    for attribute in attributes {
        if is_known_attribute_without_effect(attribute) {
            continue;
        }
        if *attribute == b"bare" {
            bare = true;
        } else if *attribute == b"prunable" || attribute.starts_with(b"prunable ") {
            prunable = true;
        } else {
            // Refusing the whole record is the conservative half: a checkout nobody reads the
            // attributes of is a checkout nobody has established the shape of.
            return Err("an attribute this version does not know");
        }
    }
    Ok(Row {
        path,
        bare,
        prunable,
    })
}

/// The attributes that carry information this module does not filter on: the commit, the branch (or
/// no branch) and a lock, which says a checkout is pinned, not that it is unusable.
fn is_known_attribute_without_effect(attribute: &[u8]) -> bool {
    attribute.starts_with(b"HEAD ")
        || attribute.starts_with(b"branch ")
        || attribute == b"detached"
        || attribute == b"locked"
        || attribute.starts_with(b"locked ")
}

/// The bytes Git wrote, decoded as the platform's own path type. A path is not text: on Unix every
/// byte but NUL is a legal file name, so the bytes go straight into an `OsStr` without a UTF-8 gate.
#[cfg(unix)]
fn os_path(raw: &[u8]) -> Option<PathBuf> {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    Some(PathBuf::from(OsStr::from_bytes(raw)))
}

/// On Windows a checkable name has to survive the conversion to UTF-16. A listing whose bytes are not
/// UTF-8 names a path this version cannot represent, so the row is skipped rather than guessed at.
#[cfg(not(unix))]
fn os_path(raw: &[u8]) -> Option<PathBuf> {
    std::str::from_utf8(raw).ok().map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use sangkar_core::log;
    use sangkar_core::registry::{canonical_root, git_common_dir, linked_common_dir};
    use serde_json::Value;

    use super::{list_linked, parse_rows, verified_candidates};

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
                "sangkar-worktrees-{label}-{}-{nanos}-{}",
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

    /// A git command in `cwd` with a fixed identity and no inherited repository location.
    fn git_command(cwd: &Path) -> Command {
        let mut command = Command::new("git");
        command
            .arg("-C")
            .arg(cwd)
            .args([
                "-c",
                "user.name=sangkar",
                "-c",
                "user.email=sangkar@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false"])
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::null());
        command
    }

    /// Runs it and asserts success, so a broken fixture names the command that broke.
    fn run(command: &mut Command) {
        let described = format!("{command:?}");
        let output = command.output().expect("run git");
        assert!(
            output.status.success(),
            "{described} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// `git <args>` in `cwd`.
    fn git(cwd: &Path, args: &[&str]) {
        let mut command = git_command(cwd);
        command.args(args);
        run(&mut command);
    }

    /// `git <args> <path>` in `cwd`, for the calls whose last argument is a fixture path.
    fn git_path(cwd: &Path, args: &[&str], path: &Path) {
        let mut command = git_command(cwd);
        command.args(args).arg(path);
        run(&mut command);
    }

    /// A primary checkout with one commit, so `git worktree add` has a commit to detach at, and the
    /// common directory that identifies it.
    fn primary_checkout(parent: &Path, name: &str) -> (PathBuf, PathBuf) {
        let root = parent.join(name);
        fs::create_dir_all(&root).expect("create the checkout");
        git(&root, &["init", "-q"]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let root = canonical_root(&root, None);
        let common = git_common_dir(&root).expect("the primary checkout has a common directory");
        (root, common)
    }

    /// A linked checkout of `main`, detached so the directory's own name never has to be a branch
    /// name — which is what lets a name with a space or a newline be a fixture.
    fn linked_checkout(main: &Path, parent: &Path, name: &OsStr) -> PathBuf {
        let path = parent.join(name);
        git_path(main, &["worktree", "add", "-q", "--detach"], &path);
        canonical_root(&path, None)
    }

    /// A directory symlink, on the one platform this suite can create one on.
    #[cfg(unix)]
    fn symlink_dir(target: &Path, link: &Path) {
        std::os::unix::fs::symlink(target, link).expect("create the directory symlink");
    }

    /// The platforms that cannot create one skip the test that calls this, before they get here.
    #[cfg(not(unix))]
    fn symlink_dir(target: &Path, link: &Path) {
        let _ = (target, link);
    }

    /// One record framed the way git 2.53 frames one: `worktree <path>`, the attribute tokens, then
    /// the token that closes the record, every one of them NUL-ended.
    fn record(path: &Path, attributes: &[&str]) -> Vec<u8> {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"worktree ");
        raw.extend_from_slice(path.as_os_str().as_encoded_bytes());
        raw.push(0);
        for attribute in attributes {
            raw.extend_from_slice(attribute.as_bytes());
            raw.push(0);
        }
        raw.push(0);
        raw
    }

    /// A `--porcelain -z` listing naming exactly these records, each detached the way a worktree
    /// created with `--detach` is printed.
    fn listing(records: &[&Path]) -> Vec<u8> {
        let mut raw = Vec::new();
        for path in records {
            raw.extend_from_slice(&record(
                path,
                &["HEAD 0123456789abcdef0123456789abcdef01234567", "detached"],
            ));
        }
        raw
    }

    /// The (path, bare, prunable) shape of a parsed listing, so one assertion covers both the paths
    /// and the flags.
    fn summary(rows: &[super::Row]) -> Vec<(String, bool, bool)> {
        rows.iter()
            .map(|row| (row.path.display().to_string(), row.bare, row.prunable))
            .collect()
    }

    #[test]
    fn the_parser_keeps_a_path_with_a_space_and_a_newline() {
        let raw = concat!(
            "worktree /tmp/a b\0HEAD 0123\0branch refs/heads/main\0\0",
            "worktree /tmp/line\nbreak\0HEAD 0123\0detached\0\0",
        );
        let rows = parse_rows(raw.as_bytes()).expect("the listing is framed correctly");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].path, PathBuf::from("/tmp/a b"));
        assert_eq!(rows[1].path, PathBuf::from("/tmp/line\nbreak"));
    }

    #[test]
    fn the_parser_reads_the_flags_and_skips_the_records_it_cannot_place() {
        let raw = concat!(
            "worktree /tmp/bare\0bare\0\0",
            "worktree /tmp/gone\0HEAD 0123\0detached\0prunable gitdir file points to non-existent location\0\0",
            "worktree /tmp/locked\0HEAD 0123\0locked by hand\0\0",
            // No worktree line at all, a worktree line without a path, and an attribute this version
            // cannot read: each is dropped on its own, without costing the records above.
            "worktreex /tmp/unreachable\0\0",
            "worktree \0HEAD 0123\0\0",
            "worktree /tmp/future\0HEAD 0123\0future-attribute\0\0",
        );
        let rows = parse_rows(raw.as_bytes()).expect("the listing is framed correctly");
        assert_eq!(
            summary(&rows),
            vec![
                ("/tmp/bare".to_owned(), true, false),
                ("/tmp/gone".to_owned(), false, true),
                ("/tmp/locked".to_owned(), false, false),
            ]
        );
    }

    #[test]
    fn a_listing_that_is_not_framed_the_way_git_frames_one_is_an_error() {
        assert!(
            parse_rows(b"").is_err(),
            "a listing with no record at all is not an empty repository"
        );
        assert!(
            parse_rows(b"worktree /tmp/a\0HEAD 0123\0detached").is_err(),
            "a listing with no closing token is a partial write"
        );
        assert!(
            parse_rows(b"worktree /tmp/a\0HEAD 0123\0detached\0").is_err(),
            "a record with no closing token is a partial write"
        );
    }

    #[test]
    fn a_fresh_linked_checkout_is_a_candidate_and_the_anchor_is_not() {
        let temp = TempDir::new("fresh");
        let (main, common) = primary_checkout(temp.path(), "main");
        let first = linked_checkout(&main, temp.path(), OsStr::new("wt one"));
        let second = linked_checkout(&main, temp.path(), OsStr::new("wt-two"));

        let candidates = list_linked(&main, &common).expect("the listing is readable");
        let mut sorted = candidates.clone();
        sorted.sort();
        let mut expected = vec![first, second];
        expected.sort();
        assert_eq!(sorted, expected, "both linked checkouts, canonicalized");
        assert!(
            !candidates.contains(&main),
            "the anchor is the reference, not one of its own candidates"
        );
    }

    #[test]
    fn a_symlinked_spelling_of_the_common_directory_is_the_same_repository() {
        if cfg!(not(unix)) {
            log::warn(
                "worktrees.fixture_skipped",
                &[(
                    "reason",
                    Value::String(
                        "a directory symlink needs a privilege this fixture cannot assume on this \
                         platform"
                            .to_owned(),
                    ),
                )],
            );
            return;
        }
        let temp = TempDir::new("symlink");
        let (main, common) = primary_checkout(temp.path(), "main");
        let linked = linked_checkout(&main, temp.path(), OsStr::new("wt"));
        // A second name for the common directory: `common` is verified by resolving it, so the
        // caller's spelling — which `git_common_dir` may not have produced — cannot change the answer.
        let link = temp.path().join("common-link");
        symlink_dir(&common, &link);
        assert_ne!(link, common, "two spellings of one directory");

        assert_eq!(
            list_linked(&main, &link).expect("the listing is readable"),
            vec![linked]
        );
    }

    #[test]
    fn a_checkout_behind_a_newline_in_its_name_is_a_candidate() {
        if cfg!(not(unix)) {
            log::warn(
                "worktrees.fixture_skipped",
                &[(
                    "reason",
                    Value::String(
                        "this platform's file names cannot contain LF, so a real checkout with a \
                         newline in its name cannot be created here"
                            .to_owned(),
                    ),
                )],
            );
            return;
        }
        let temp = TempDir::new("newline");
        let (main, common) = primary_checkout(temp.path(), "main");
        let linked = linked_checkout(&main, temp.path(), OsStr::new("wt\nline"));

        assert_eq!(
            list_linked(&main, &common).expect("the listing is readable"),
            vec![linked]
        );
    }

    #[test]
    fn a_linked_anchor_is_not_its_own_candidate() {
        let temp = TempDir::new("anchor");
        let (main, common) = primary_checkout(temp.path(), "main");
        let other = linked_checkout(&main, temp.path(), OsStr::new("other"));
        let anchor = linked_checkout(&main, temp.path(), OsStr::new("anchor"));

        // A registered root may itself be a linked checkout, whose listing then names it too. The
        // primary checkout is absent for the other reason: it is not a linked checkout at all.
        assert_eq!(
            list_linked(&anchor, &common).expect("the listing is readable"),
            vec![other]
        );
    }

    #[test]
    fn a_removed_checkout_is_dropped_and_a_successful_empty_answer_is_not_a_failure() {
        let temp = TempDir::new("removed");
        let (main, common) = primary_checkout(temp.path(), "main");
        // Nothing linked yet: the listing succeeds and has nothing to offer, which is an answer.
        assert_eq!(list_linked(&main, &common), Ok(Vec::new()));

        let removed = linked_checkout(&main, temp.path(), OsStr::new("gone"));
        let locked = linked_checkout(&main, temp.path(), OsStr::new("locked"));
        // Locked and then removed: Git reports `locked` and not `prunable`, so only the absence test
        // can drop this one, and a filter that trusted `prunable` alone would return it.
        git_path(&main, &["worktree", "lock"], &locked);
        fs::remove_dir_all(&removed).expect("remove the checkout");
        fs::remove_dir_all(&locked).expect("remove the locked checkout");

        assert_eq!(list_linked(&main, &common), Ok(Vec::new()));
    }

    #[test]
    fn a_failed_command_is_an_error_and_not_an_empty_answer() {
        let temp = TempDir::new("failing");
        let not_a_repository = temp.path().join("plain");
        fs::create_dir_all(&not_a_repository).expect("create the directory");

        let failure = list_linked(&not_a_repository, &not_a_repository)
            .expect_err("git refusing to list is not an empty candidate set");
        assert!(
            failure.contains("git worktree list"),
            "the error names the command that failed: {failure}"
        );
    }

    #[test]
    fn a_common_directory_that_is_not_there_is_an_error() {
        let temp = TempDir::new("unresolvable");
        let (main, _common) = primary_checkout(temp.path(), "main");
        let missing = temp.path().join("missing");

        // Nothing can be verified against a common directory that does not resolve, so this is a
        // failure: answering `Ok(vec![])` would claim the repository has no linked checkouts.
        let failure = verified_candidates(&listing(&[&main]), &main, &missing)
            .expect_err("an unresolvable common directory cannot verify anything");
        assert!(
            failure.contains("common directory"),
            "the error names the unanswered question: {failure}"
        );
    }

    #[test]
    fn a_record_git_flags_bare_or_prunable_is_dropped_even_where_the_directory_verifies() {
        let temp = TempDir::new("flagged");
        let (main, common) = primary_checkout(temp.path(), "main");
        let linked = linked_checkout(&main, temp.path(), OsStr::new("wt"));

        // The directory behind both records is a valid linked checkout, so only the flag can drop
        // it: a listing that says `prunable` or `bare` is not rescued by what the disk still holds.
        let mut raw = record(
            &linked,
            &["detached", "prunable gitdir file points to nowhere"],
        );
        raw.extend_from_slice(&record(&linked, &["bare"]));
        assert_eq!(
            verified_candidates(&raw, &main, &common).expect("the listing is framed correctly"),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn a_candidate_that_belongs_to_another_repository_is_rejected() {
        let temp = TempDir::new("foreign");
        let (main_a, common_a) = primary_checkout(temp.path(), "a");
        let (main_b, common_b) = primary_checkout(temp.path(), "b");
        let linked_a = linked_checkout(&main_a, temp.path(), OsStr::new("a-linked"));
        let linked_b = linked_checkout(&main_b, temp.path(), OsStr::new("b-linked"));

        // A listing for `b` that also names `a`'s checkout: it is a real linked checkout, linked to a
        // different common directory, so the answer for `b` must not include it.
        let raw = listing(&[&linked_b, &linked_a]);
        assert_eq!(
            verified_candidates(&raw, &main_b, &common_b).expect("the listing is framed correctly"),
            vec![linked_b]
        );
        // The same record is legitimate for its own repository, so the rejection is the mismatch and
        // not an accident of the fixture.
        let raw = listing(&[&linked_a]);
        assert_eq!(
            verified_candidates(&raw, &main_a, &common_a).expect("the listing is framed correctly"),
            vec![linked_a]
        );
    }

    #[test]
    fn a_gitfile_copied_from_another_checkout_is_rejected() {
        let temp = TempDir::new("copied");
        let (main, common) = primary_checkout(temp.path(), "main");
        let original = linked_checkout(&main, temp.path(), OsStr::new("original"));
        // A plain directory wearing a copy of a linked checkout's gitfile. Git would not print this
        // record, but a listing is data and the filter has to hold even if it did: the administrative
        // backlink still names `original`, so this is not a checkout of the repository.
        let copied = temp.path().join("copied");
        fs::create_dir_all(&copied).expect("create the directory");
        fs::copy(original.join(".git"), copied.join(".git")).expect("copy the gitfile");
        let copied = canonical_root(&copied, None);
        assert_eq!(linked_common_dir(&copied), None, "a copied gitfile");

        let raw = listing(&[&copied]);
        assert_eq!(
            verified_candidates(&raw, &main, &common).expect("the listing is framed correctly"),
            Vec::<PathBuf>::new()
        );
    }

    #[test]
    fn duplicates_are_dropped_in_listing_order() {
        let temp = TempDir::new("duplicates");
        let (main, common) = primary_checkout(temp.path(), "main");
        let first = linked_checkout(&main, temp.path(), OsStr::new("first"));
        let second = linked_checkout(&main, temp.path(), OsStr::new("second"));

        // `second` twice, and before `first`: the answer keeps the listing's order and the first
        // occurrence of each path.
        let raw = listing(&[&second, &first, &second]);
        assert_eq!(
            verified_candidates(&raw, &main, &common).expect("the listing is framed correctly"),
            vec![second, first]
        );
    }
}
