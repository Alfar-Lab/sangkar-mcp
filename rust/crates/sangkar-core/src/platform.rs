//! The platform probes no crate below this one may own: whether a recorded pid still belongs to a
//! running process, and which file a path currently names.
//!
//! ## Liveness
//!
//! The daemon's pid file ([`crate::pidlock`]) and `sangkar-store`'s writer lock both reclaim a
//! lock only after the pid inside it is gone, so the two answers are not symmetric. A wrong *alive*
//! costs one reclaim cycle — the age rule expires the file instead of the pid rule. A wrong *dead*
//! hands the lock to a second holder and breaks the "exactly one" promise the file exists to keep.
//! The rule is therefore asymmetric on purpose: only evidence that the pid is missing counts as
//! dead, and every ambiguous answer stays alive.
//!
//! The Linux arm is the `/proc` rule the locks already carried. The Windows arm is `OpenProcess`,
//! because a pid there has no filesystem entry to test — the handle *is* the existence check.
//!
//! ## File identity
//!
//! A publish renames a new file over the live database (`sangkar_store::publish`), so the reader's
//! stale-payload check is a comparison of file identities. Unix reads `st_ino` from the `metadata`
//! the caller already paid for. Windows has no `st_ino`: there the identity is a handle query, made
//! here because `sangkar-cli` may not name `windows-sys` and this crate owns the plan's one
//! manifest edge to it.

use std::path::Path;

/// Whether `pid` names a process that is still running.
///
/// `false` means the pid is provably gone, so a lock recorded against it may be reclaimed. Every
/// other answer — a pid this process is not allowed to inspect, a target with no probe at all — is
/// `true`, because "cannot prove dead" must never reclaim a lock.
pub fn process_alive(pid: u32) -> bool {
    // Zero is not a pid: POSIX leaves it to mean the caller's own process group and `OpenProcess`
    // rejects it outright, so a record that parsed to `0` is a torn write rather than a holder.
    if pid == 0 {
        return false;
    }
    probe(pid)
}

/// `kill(pid, 0)` by the only route this crate has: whether `/proc/<pid>` exists.
///
/// No dependency may be added for this and `libc` is not one. The errno rule is preserved rather
/// than reduced to existence: only a *missing* entry counts as dead, so any other error — the
/// `EPERM` of another user's pid, or a `hidepid` mount that keeps the directory unreadable — stays
/// alive, exactly as the TypeScript treats every errno except `ESRCH`.
#[cfg(target_os = "linux")]
fn probe(pid: u32) -> bool {
    match std::fs::metadata(format!("/proc/{pid}")) {
        Ok(_) => true,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// `GetExitCodeProcess` on a handle opened for query, because a Windows pid has no `/proc` entry.
///
/// `OpenProcess` is the existence test, and the failure code says which kind of failure. A pid the
/// kernel refuses with `ERROR_INVALID_PARAMETER` (87) does not name a process, so it is dead.
/// `ERROR_ACCESS_DENIED` (5) is the opposite answer: the pid was found and the security descriptor
/// hid it, which is what a lock recorded by another user's service looks like, so it is alive. Any
/// other failure, and any failure to read the exit code of a handle that did open, stay alive for
/// the reason this module exists.
///
/// A process that has exited keeps its pid reserved while a handle to it is open, so
/// `STILL_ACTIVE` is the one answer that proves the process is still *running* rather than merely
/// still named. `GetExitCodeProcess` writes a `u32`, while `windows-sys` declares `STILL_ACTIVE` as
/// the `NTSTATUS` it really is (`0x103`, an `i32`) — hence the cast in the comparison.
#[cfg(windows)]
fn probe(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    // SAFETY: both arguments are plain values, and a handle returned non-null is closed below on
    // every path that reaches the end of this function.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        // SAFETY: `GetLastError` takes no arguments; it reads the calling thread's error, which the
        // `OpenProcess` immediately above is the one that set.
        return unsafe { GetLastError() } != ERROR_INVALID_PARAMETER;
    }

    let mut exit_code: u32 = 0;
    // SAFETY: `handle` is non-null on this path and was opened for query, and `exit_code` is a live
    // `u32` for the call to write through.
    let queried = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
    // SAFETY: `handle` came from `OpenProcess`, is non-null here, and is closed exactly once.
    unsafe { CloseHandle(handle) };

    // A handle that opened proved the pid existed at that moment; a failed query afterwards cannot
    // prove it gone, so it stays alive.
    queried == 0 || exit_code == STILL_ACTIVE as u32
}

/// No probe: on every other target a pid is assumed alive.
///
/// The BSDs and macOS reach `kill(pid, 0)` through `libc`, which is not a dependency, so the honest
/// answer is the safe one. A lock held there expires by the age rule; a lock guessed dead would be
/// reclaimed under a live holder. "Cannot prove dead" must never reclaim a lock.
#[cfg(not(any(target_os = "linux", windows)))]
fn probe(_pid: u32) -> bool {
    true
}

/// The file `path` names right now, as a number that changes when a publish replaces it.
///
/// A publish seals a stage and renames it over the live database, so two fingerprints of one path
/// describe one publication exactly when their identities are equal. `0` is the documented
/// "platform refused" value: every arm below answers it for a file it cannot open or query, so no
/// identity is ever invented — `size` and `mtime_ns` then carry the decision alone, which is a
/// degradation the caller can see rather than a wrong number it cannot.
pub fn file_identity(path: &Path) -> u64 {
    identity(path)
}

/// `st_ino` from a `stat` this arm has to take itself, because it is reached as a plain path.
///
/// `store_lifecycle` does not call this on unix — it reads `metadata.ino()` from the stat it already
/// made, so a refresh stays one `metadata` — but the function is public and a caller with only a
/// path gets the same number.
#[cfg(unix)]
fn identity(path: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;

    match std::fs::metadata(path) {
        Ok(metadata) => metadata.ino(),
        Err(_) => 0,
    }
}

/// The handle pair Windows answers with: `nFileIndex` names the file on a volume and
/// `dwVolumeSerialNumber` separates two volumes that hand out the same index.
///
/// `std::fs::File::open` rather than a private `CreateFileW`, and that is the point rather than a
/// shortcut: std's default share mode is `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`
/// (`library/std/src/sys/fs/windows.rs`, `OpenOptions::new`), so the handle this probe holds for
/// the length of one call never blocks the rename-over publish it exists to observe.
#[cfg(windows)]
fn identity(path: &Path) -> u64 {
    use std::os::windows::io::AsRawHandle;

    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };

    let Ok(file) = std::fs::File::open(path) else {
        return 0;
    };

    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` owns the handle for the whole call and `information` is a live
    // `BY_HANDLE_FILE_INFORMATION` for the call to write through. `file` is dropped below on both
    // paths, which is the only close this handle gets.
    let queried = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut information) };
    drop(file);
    if queried == 0 {
        return 0;
    }

    // Both halves of the index are load-bearing: `nFileIndexLow` alone repeats across files on a
    // volume large enough to overflow 32 bits, so the fold mixes in the volume serial instead of
    // masking the index down to one half.
    let file_index =
        u64::from(information.nFileIndexHigh) << 32 | u64::from(information.nFileIndexLow);
    file_index ^ u64::from(information.dwVolumeSerialNumber).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// No identity: a target with neither `st_ino` nor a handle query reports the documented `0`.
///
/// macOS and the BSDs do reach `st_ino` through `MetadataExt`, so they take the unix arm; what is
/// left here is a target this project does not build for, and `0` keeps "the platform refused"
/// distinct from a wrong number a rename could match.
#[cfg(not(any(unix, windows)))]
fn identity(_path: &Path) -> u64 {
    0
}
