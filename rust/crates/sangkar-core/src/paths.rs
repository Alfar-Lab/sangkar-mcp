//! Repo-relative path formatting and the half-open prefix range.
//!
//! Ported from `src/shared/paths.ts`: the one place that turns a filesystem path into the form
//! stored in `node.file` and `node.qn`, and the only correct "is this path under that prefix" test.
//!
//! The [`Path`] helpers at the bottom answer the same containment question for a filesystem path
//! instead of a stored one. A Windows directory has two spellings — `canonicalize` hands out
//! `\\?\C:\repo`, everything else (`git rev-parse --show-toplevel`, an argv, a config file) says
//! `C:\repo` — and they compare unequal as strings. A project id, a watch filter and a change set
//! must not depend on which spelling they were handed, so the prefix is stripped before either
//! side is compared, stored or printed.

use std::path::{Path, PathBuf};

/// Repo-relative path with forward slashes and no leading `./`.
///
/// `..` is kept as-is, because collapsing it silently would make an escaping path look contained.
#[must_use]
pub fn normalize_rel(path: &str) -> String {
    let slashed = path.replace('\\', "/");
    let mut kept: Vec<&str> = Vec::new();
    for segment in slashed.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        kept.push(segment);
    }
    kept.join("/")
}

/// `path::Scope.name`, the qualified name of a symbol.
///
/// A top-level symbol passes an empty scope and gets `path::name` rather than the malformed
/// `path::.name`.
#[must_use]
pub fn qn(rel_path: &str, scope: &str, name: &str) -> String {
    let path = normalize_rel(rel_path);
    if scope.is_empty() {
        format!("{path}::{name}")
    } else {
        format!("{path}::{scope}.{name}")
    }
}

/// `./x.js` from `src/a/b.ts` is `src/a/x`; `../c` from `src/a/b.ts` is `src/c`.
///
/// Collapses `.` and `..` and strips a trailing extension, then returns `None` when the specifier
/// climbs above the repository root — a module string is not a stored path, so [`normalize_rel`]'s
/// `..`-preserving rule does not apply. Absolute specifiers return `None`.
///
/// The answer is mechanical for a bare or `node:`-style specifier (`lodash` becomes
/// `src/a/lodash`): the resolver only reaches this function for a relative specifier, guarded by
/// the `is_relative_specifier` test, which is what keeps a package name out of a stored path.
#[must_use]
pub fn resolve_from(importer: &str, specifier: &str) -> Option<String> {
    let spec = specifier.replace('\\', "/");
    // A rooted specifier (POSIX or a Windows drive) is a filesystem path, and an empty one names
    // nothing: neither is a module inside this tree.
    if spec.is_empty() || spec.starts_with('/') || is_drive_rooted(&spec) {
        return None;
    }

    let from = normalize_rel(importer);
    let mut segments: Vec<&str> = match from.rfind('/') {
        Some(slash) => from[..slash].split('/').collect(),
        None => Vec::new(),
    };
    for segment in spec.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            // Nothing left to climb into: the specifier leaves the tree, which is not a stored path.
            if segments.is_empty() {
                return None;
            }
            segments.pop();
            continue;
        }
        segments.push(segment);
    }
    if segments.is_empty() {
        return None;
    }

    let last = segments.len() - 1;
    let name = segments[last];
    if let Some(dot) = name.rfind('.')
        && dot > 0
    {
        // `dot > 0` keeps a dotfile (`.eslintrc`) intact; only an extension after a name is stripped.
        segments[last] = &name[..dot];
    }
    Some(segments.join("/"))
}

fn is_drive_rooted(spec: &str) -> bool {
    let bytes = spec.as_bytes();
    bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/'
}

/// The half-open bounds of "path is under this prefix".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrefixBounds {
    /// The prefix itself, which sorts before `low` and is therefore matched by equality only.
    pub exact: String,
    /// Exclusive lower bound of the subtree range: `exact + "/"`.
    pub low: String,
    /// Exclusive upper bound: `exact + "0"`, the successor of `/` (0x2f) in ASCII.
    pub high: String,
}

/// The only correct bounds for "path is under this prefix": `path == exact || (path > low &&
/// path < high)`.
///
/// The naive `path >= exact && path < high` also matches siblings such as `src-old`, because `-`
/// (0x2d) sorts below `/` (0x2f) — the lower bound must be `exact + "/"`, not `exact`.
#[must_use]
pub fn prefix_bounds(prefix: &str) -> PrefixBounds {
    let exact = normalize_rel(prefix);
    let low = format!("{exact}/");
    // '/' + 1 is '0', so `high` is the first string the subtree range cannot contain.
    let high = format!("{exact}0");
    PrefixBounds { exact, low, high }
}

/// The membership test for [`prefix_bounds`], so callers cannot re-derive it wrongly.
#[must_use]
pub fn is_under_prefix(path: &str, prefix: &str) -> bool {
    let bounds = prefix_bounds(prefix);
    path == bounds.exact || (path > bounds.low.as_str() && path < bounds.high.as_str())
}

/// The same path without the `\\?\` verbatim marker Windows writes into a canonical path.
///
/// [`crate::registry::canonical_root`] answers `\\?\C:\repo` for an existing tree, while the
/// watcher's root-relative form (`index/src/watch.rs`) and the change set's `repo_relative`
/// (`domain/src/diff.rs`) are handed the plain spelling by git and by argv. A repo root from one
/// and a child from the other never pass a string comparison, so the registry entry, the poller and
/// the diff each end up naming a directory the others do not recognise. A `\\?\` path is therefore
/// never stored, printed or hashed: strip it at the boundary and compare what is left.
///
/// The wide units after the marker are rebuilt rather than run through [`Path::components`], so the
/// separator that followed the marker and any unpaired surrogate survive unchanged. A path without
/// the marker comes back as it went in, and so does every path on a platform that has no verbatim
/// form — which is why the unix arm is a plain copy.
#[must_use]
pub fn strip_verbatim(path: &Path) -> PathBuf {
    strip_verbatim_impl(path)
}

/// Whether `a` and `b` name one path, comparing them the way the filesystem does.
///
/// Both sides are stripped of the verbatim marker first (see [`strip_verbatim`]). On Windows the
/// comparison then folds case and treats `/` and `\` as the same separator, because NTFS does: the
/// `sangkar` watcher's root and the diff's reported path routinely differ in both. On a unix
/// filesystem a name is case-sensitive and `\` is an ordinary character in it, so equality is the
/// whole rule and `a == b` is the answer.
#[must_use]
pub fn same_path(a: &Path, b: &Path) -> bool {
    same_path_impl(a, b)
}

/// `path` relative to `root`, or `None` when it is outside — `Path::strip_prefix` for a path pair
/// that may disagree on marker, case and separator.
///
/// The same mismatch [`same_path`] describes makes the standard call answer `Err` for a directory
/// that is in fact under the root: `\\?\C:\Repo` against `C:\repo\src\main.rs`. Both sides are
/// stripped first, then compared component by component with the platform's rule. The root itself
/// strips to the empty path, exactly as [`Path::strip_prefix`] answers it.
#[must_use]
pub fn strip_repo_prefix(root: &Path, path: &Path) -> Option<PathBuf> {
    strip_repo_prefix_impl(root, path)
}

/// The verbatim marker is `\\?\`: two separators, a question mark, one separator.
#[cfg(windows)]
const VERBATIM_UNITS: [u16; 4] = [0x5c, 0x5c, 0x3f, 0x5c];

/// `\\?\C:\x` becomes `C:\x` and `\\?\UNC\srv\share\x` becomes `\\srv\share\x`. The units are
/// copied, never re-parsed, so a path that is already plain is bit-identical on the way out.
#[cfg(windows)]
fn strip_verbatim_impl(path: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    // Fewer than five units cannot be the marker plus anything to keep, and dropping the marker
    // alone would leave a path that names nothing.
    if units.len() < 5 || units[..4] != VERBATIM_UNITS {
        return path.to_path_buf();
    }

    let rest = &units[4..];
    // `UNC` is the marker for a network path: `\\?\UNC\srv\share\x` is `\\srv\share\x`, and the
    // server and share stay where they are. It is matched without regard to case, as the kernel
    // matches it — treating `\\?\unc\` as a relative path would store a broken one.
    if rest.len() >= 4
        && rest[3] == VERBATIM_UNITS[0]
        && rest[..3].iter().zip(*b"unc").all(|(&unit, letter)| {
            u8::try_from(unit).is_ok_and(|byte| byte.eq_ignore_ascii_case(&letter))
        })
    {
        let mut joined = Vec::with_capacity(rest.len() + 1);
        joined.extend_from_slice(&VERBATIM_UNITS[..2]);
        joined.extend_from_slice(&rest[4..]);
        return PathBuf::from(OsString::from_wide(&joined));
    }
    // A drive path keeps its `C:\` root: the marker is the only thing that goes.
    PathBuf::from(OsString::from_wide(rest))
}

/// `/` for every separator and case folded: the form NTFS compares.
#[cfg(windows)]
fn folded(path: &Path) -> String {
    // A name outside Unicode's case mapping folds to `U+FFFD` on both sides, which can report two
    // different names equal but never the reverse — `to_lowercase` is the closest mapping the
    // standard library offers without a dependency on the upcase table itself.
    path.to_string_lossy().replace('\\', "/").to_lowercase()
}

#[cfg(windows)]
fn same_path_impl(a: &Path, b: &Path) -> bool {
    folded(&strip_verbatim_impl(a)) == folded(&strip_verbatim_impl(b))
}

#[cfg(windows)]
fn strip_repo_prefix_impl(root: &Path, path: &Path) -> Option<PathBuf> {
    let root = strip_verbatim_impl(root);
    let path = strip_verbatim_impl(path);
    let mut rest = path.components();
    for expected in root.components() {
        let found = rest.next()?;
        // One comparison covers every component kind: a drive is `C:`, the root is `\`, and a
        // name is itself, so folding the component's own text is enough for all three.
        if folded(Path::new(expected.as_os_str())) != folded(Path::new(found.as_os_str())) {
            return None;
        }
    }
    let mut relative = PathBuf::new();
    for component in rest {
        relative.push(component.as_os_str());
    }
    Some(relative)
}

/// No verbatim form exists off Windows, so the path is handed back untouched.
#[cfg(not(windows))]
fn strip_verbatim_impl(path: &Path) -> PathBuf {
    path.to_path_buf()
}

#[cfg(not(windows))]
fn same_path_impl(a: &Path, b: &Path) -> bool {
    a == b
}

#[cfg(not(windows))]
fn strip_repo_prefix_impl(root: &Path, path: &Path) -> Option<PathBuf> {
    // Case and `\` are both meaningful in a unix name, so the standard call already answers it.
    path.strip_prefix(root).ok().map(Path::to_path_buf)
}
