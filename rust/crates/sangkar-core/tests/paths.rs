//! The `Path` helpers: one spelling for a Windows directory, and the comparisons built on it.
//!
//! The `#[cfg(windows)]` arms compile under the gnu cross check and never run on this checkout, so
//! they pin exactly what the fold is allowed to hide — the verbatim marker, the case and the
//! separator — and nothing more. The unix arm pins the no-op that keeps a case-sensitive filesystem
//! honest.

use std::path::{Path, PathBuf};

use sangkar_core::paths::{same_path, strip_repo_prefix, strip_verbatim};

#[test]
fn a_plain_path_comes_back_unchanged() {
    let path = Path::new("/repos/sangkar/src/main.rs");
    assert_eq!(
        strip_verbatim(path),
        PathBuf::from("/repos/sangkar/src/main.rs"),
        "a path with no verbatim marker is not a path to rewrite"
    );
}

#[test]
fn a_plain_root_strips_its_child() {
    let root = Path::new("/repos/sangkar");
    assert_eq!(
        strip_repo_prefix(root, Path::new("/repos/sangkar/src/main.rs")),
        Some(PathBuf::from("src/main.rs")),
        "a child inside the root is the relative path `strip_prefix` answers"
    );
    assert_eq!(
        strip_repo_prefix(root, root),
        Some(PathBuf::new()),
        "the root strips to the empty path, exactly as `strip_prefix` answers it"
    );
    assert_eq!(
        strip_repo_prefix(root, Path::new("/repos/sangkar-old/src/main.rs")),
        None,
        "a sibling that merely shares a prefix is outside the root"
    );
    assert_eq!(
        strip_repo_prefix(root, Path::new("/elsewhere/src/main.rs")),
        None,
        "a path outside the root is outside"
    );
}

#[cfg(windows)]
#[test]
fn the_verbatim_marker_is_dropped_from_a_drive_path() {
    assert_eq!(
        strip_verbatim(Path::new(r"\\?\C:\repos\sangkar")),
        PathBuf::from(r"C:\repos\sangkar"),
        "the spelling `canonicalize` answers is not the one to store"
    );
    assert_eq!(
        strip_verbatim(Path::new(r"C:\repos\sangkar")),
        PathBuf::from(r"C:\repos\sangkar"),
        "a path that is already plain is returned unchanged, not rebuilt"
    );
}

#[cfg(windows)]
#[test]
fn a_verbatim_unc_path_becomes_a_plain_unc_path() {
    assert_eq!(
        strip_verbatim(Path::new(r"\\?\UNC\srv\share\repo")),
        PathBuf::from(r"\\srv\share\repo"),
        "the marker becomes one separator and the server and share stay where they are"
    );
    assert_eq!(
        strip_verbatim(Path::new(r"\\?\unc\srv\share\repo")),
        PathBuf::from(r"\\srv\share\repo"),
        "the marker is matched without regard to case, as the kernel matches it"
    );
}

#[cfg(windows)]
#[test]
fn case_and_separator_spelling_do_not_make_a_different_directory() {
    assert!(
        same_path(
            Path::new(r"C:\Repo\Src\main.rs"),
            Path::new("c:/repo/src/main.rs")
        ),
        "NTFS folds case and treats `/` as a separator, so these name one file"
    );
    assert!(
        same_path(Path::new(r"\\?\C:\Repo"), Path::new(r"c:\repo")),
        "the verbatim marker alone is not a difference"
    );
    assert!(
        !same_path(
            Path::new(r"C:\Repo\src\main.rs"),
            Path::new(r"C:\Repo\dst\main.rs")
        ),
        "a different name is still a different file"
    );
}

#[cfg(windows)]
#[test]
fn a_prefix_strip_matches_across_the_marker_and_the_case() {
    let root = Path::new(r"\\?\C:\Repo");
    assert_eq!(
        strip_repo_prefix(root, Path::new(r"c:\repo\src\main.rs")),
        Some(PathBuf::from(r"src\main.rs")),
        "a canonicalised root must still find a plainly spelled child"
    );
    assert_eq!(
        strip_repo_prefix(Path::new(r"C:\repo"), Path::new(r"\\?\C:\repo\src\main.rs")),
        Some(PathBuf::from(r"src\main.rs")),
        "and the other way round: a plain root must find a verbatim child"
    );
    assert_eq!(
        strip_repo_prefix(root, Path::new(r"\\?\C:\Repo")),
        Some(PathBuf::new()),
        "the root strips to the empty path, exactly as `strip_prefix` answers it"
    );
    assert_eq!(
        strip_repo_prefix(root, Path::new(r"C:\Repo-old\src\main.rs")),
        None,
        "a sibling that merely shares a prefix is outside the root"
    );
    assert_eq!(
        strip_repo_prefix(root, Path::new(r"D:\Repo\src\main.rs")),
        None,
        "another drive is outside the root"
    );
}

#[cfg(not(windows))]
#[test]
fn a_unix_name_is_compared_exactly() {
    let path = Path::new("/repos/sangkar/src/main.rs");
    assert!(same_path(path, path));
    assert!(
        !same_path(Path::new("/repos/Sangkar/src/main.rs"), path),
        "a unix name keeps `S` and `s` apart"
    );
    assert!(
        !same_path(
            Path::new(r"/repos\sangkar\src"),
            Path::new("/repos/sangkar/src")
        ),
        "`\\` is an ordinary character in a unix name, not a separator"
    );
}
