use crate::scan::{self, Id, Tree};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn drives() -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        // SAFETY: this API takes no parameters and returns a drive bitmask.
        let bits = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        (0..26)
            .filter(|i| bits & (1 << i) != 0)
            .map(|i| PathBuf::from(format!("{}:\\", (b'A' + i) as char)))
            .collect()
    }
    #[cfg(not(windows))]
    {
        let mut paths = vec![PathBuf::from("/")];
        #[cfg(target_os = "linux")]
        if let Ok(mounts) = fs::read_to_string("/proc/self/mountinfo") {
            for line in mounts.lines() {
                if let Some(p) = line.split_whitespace().nth(4)
                    && (p.starts_with("/media/")
                        || p.starts_with("/run/media/")
                        || p.starts_with("/mnt/")
                        || p == "/home")
                {
                    paths.push(PathBuf::from(
                        p.replace("\\040", " ").replace("\\134", "\\"),
                    ));
                }
            }
        }
        #[cfg(target_os = "macos")]
        if let Ok(volumes) = fs::read_dir("/Volumes") {
            paths.extend(
                volumes
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| !p.is_symlink()),
            );
        }
        paths.sort();
        paths.dedup();
        paths
    }
}
pub fn open_path(path: &Path) -> Result<(), String> {
    open::that_detached(path).map_err(|e| e.to_string())
}
pub fn reveal(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut arg = std::ffi::OsString::from("/select,");
        arg.push(path);
        std::process::Command::new("explorer.exe")
            .creation_flags(0x08000000)
            .arg(arg)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        open_path(path.parent().unwrap_or(path))
    }
}
fn reserved(p: &Path) -> bool {
    if p.iter().any(|s| {
        s.eq_ignore_ascii_case(".git")
            || s.eq_ignore_ascii_case("$Recycle.Bin")
            || s.eq_ignore_ascii_case("System Volume Information")
    }) {
        return true;
    }
    if std::env::home_dir().is_some_and(|home| home.starts_with(p)) {
        return true;
    }
    #[cfg(windows)]
    for key in [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ] {
        if let Some(root) = std::env::var_os(key)
            && p.starts_with(root)
        {
            return true;
        }
    }
    #[cfg(unix)]
    if [
        "/dev", "/sys", "/etc", "/proc", "/System", "/usr", "/bin", "/sbin", "/boot", "/Library",
    ]
    .iter()
    .any(|s| p.starts_with(s))
    {
        return true;
    }
    false
}
pub fn blocked(t: &Tree, id: Id) -> Option<&'static str> {
    protected(t, id).or_else(|| {
        t.has_git(id)
            .then_some("Contains Git metadata. Review linked checkouts in Worktrees.")
    })
}
fn protected(t: &Tree, id: Id) -> Option<&'static str> {
    if id == 0 {
        return Some("The scan root is protected.");
    }
    if t.incomplete(id) {
        return Some("Some items could not be read. Inspect this folder manually.");
    }
    if reserved(&t.path(id)) {
        return Some("This location is protected.");
    }
    None
}

/// Only a verified ZIP can include a regular repository and then recycle it.
/// A linked checkout's .git file alone cannot preserve its Git history.
pub fn archive_recycle_blocked(t: &Tree, id: Id) -> Option<&'static str> {
    protected(t, id).or_else(|| archive_git_blocker(t, id))
}

fn archive_git_blocker(t: &Tree, id: Id) -> Option<&'static str> {
    if !t.has_git(id) {
        return None;
    }
    let child = |parent, name: &str| {
        t.children(parent)
            .iter()
            .copied()
            .find(|&i| t.node(i).name.eq_ignore_ascii_case(name))
    };
    let mut pending = vec![id];
    while let Some(dir) = pending.pop() {
        let mut found = false;
        for &i in t.children(dir) {
            if t.has_git(i) {
                pending.push(i);
            }
            if !t.node(i).name.eq_ignore_ascii_case(".git") {
                continue;
            }
            found = true;
            if !t.node(i).is_dir() {
                return Some(
                    "A .git file can point to a linked worktree or submodule. Review it in Worktrees.",
                );
            }
            if child(i, "worktrees").is_some() {
                return Some(
                    "This repository has worktree registrations. Review them in Worktrees first.",
                );
            }
            let objects = child(i, "objects").filter(|&j| t.node(j).is_dir());
            if !child(i, "HEAD").is_some_and(|j| !t.node(j).is_dir())
                || objects.is_none()
                || ["modules", "commondir", "gitdir"]
                    .iter()
                    .any(|name| child(i, name).is_some())
                || objects
                    .and_then(|j| child(j, "info"))
                    .and_then(|j| child(j, "alternates"))
                    .is_some()
            {
                return Some(
                    "Git metadata is incomplete or may depend on another repository. Review it manually.",
                );
            }
        }
        if t.direct_git(dir) && !found {
            return Some("The scan skipped a Git marker. Review it manually.");
        }
    }
    None
}
mod delete;
pub use delete::{
    DeleteProgress, DeleteStage, permanent, permanent_with_progress, recycle, recycle_with_progress,
};

pub(crate) fn verify(t: &Tree, id: Id) -> Result<PathBuf, String> {
    verify_with_control(t, id, &scan::Control::default())
}
fn verify_with_control(t: &Tree, id: Id, ctl: &scan::Control) -> Result<PathBuf, String> {
    if let Some(msg) = blocked(t, id) {
        return Err(msg.into());
    }
    verify_unchanged(t, id, ctl)
}

pub(crate) fn verify_archived_source(t: &Tree, id: Id) -> Result<PathBuf, String> {
    if let Some(msg) = archive_recycle_blocked(t, id) {
        return Err(msg.into());
    }
    verify_unchanged(t, id, &scan::Control::default())
}

fn verify_unchanged(t: &Tree, id: Id, ctl: &scan::Control) -> Result<PathBuf, String> {
    let path = t.path(id);
    let node = t.node(id);
    let stale = "The selection changed since scanning. Rescan and review it again.";
    let meta = fs::symlink_metadata(&path).map_err(|_| stale)?;
    if scan::link(&meta)
        || dunce::canonicalize(&path).map_err(|_| stale)? != path
        || meta.is_dir() != node.is_dir()
        || (!node.is_dir()
            && (!meta.is_file()
                || meta.len() != node.size
                || scan::modified(&meta) != node.modified
                || scan::subsec(&meta) != node.modified_nanos))
    {
        return Err(stale.into());
    }
    // Re-check for new nested repositories, unreadable paths and changed totals.
    if node.is_dir() {
        let current = scan::scan(&path, ctl)?;
        // Ordinary operations can only reach here with a Git-free snapshot.
        if current.has_git(0) != t.has_git(id)
            || archive_git_blocker(&current, 0).is_some()
            || current.incomplete(0)
            || current.node(0).size != node.size
            || current.counts(0) != t.counts(id)
        {
            return Err(stale.into());
        }
        // The timestamp on a directory entry can be cached on Windows.
        // Compare child names, types and regular file stamps instead.
        let mut pairs = vec![(id, 0)];
        while let Some((old, new)) = pairs.pop() {
            let before = t.node(old);
            let after = current.node(new);
            if before.is_dir() != after.is_dir()
                || before.size != after.size
                || (!before.is_dir()
                    && (before.modified, before.modified_nanos)
                        != (after.modified, after.modified_nanos))
            {
                return Err(stale.into());
            }
            if before.is_dir() {
                let children: std::collections::HashMap<&std::ffi::OsStr, Id> = current
                    .children(new)
                    .iter()
                    .map(|&i| (current.node(i).name.as_ref(), i))
                    .collect();
                if children.len() != t.children(old).len() {
                    return Err(stale.into());
                }
                for &child in t.children(old) {
                    pairs.push((
                        child,
                        *children.get(t.node(child).name.as_ref()).ok_or(stale)?,
                    ))
                }
            }
        }
    }
    Ok(path)
}

pub fn bin_root(path: &Path) -> Option<PathBuf> {
    if !cfg!(windows) || !path.file_name()?.eq_ignore_ascii_case("$Recycle.Bin") {
        return None;
    }
    let root = path.parent()?;
    let raw = root.as_os_str().as_encoded_bytes();
    if matches!(raw,[d,b':',b'\\'|b'/'] if d.is_ascii_alphabetic()) {
        Some(root.to_owned())
    } else {
        None
    }
}
#[cfg(windows)]
fn shell_call(path: &Path, empty: bool) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{System::Com::*, UI::Shell::*};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: run in a fresh worker STA. The string lives across the shell
    // call. Never pass a null or empty root to SHEmptyRecycleBinW.
    unsafe {
        if CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32) < 0 {
            return Err("Could not initialize the Windows shell.".into());
        }
        let ok = if empty {
            wide.len() == 4 && SHEmptyRecycleBinW(null_mut(), wide.as_ptr(), 0) == 0
        } else {
            SHObjectProperties(null_mut(), SHOP_FILEPATH as u32, wide.as_ptr(), null()) != 0
        };
        CoUninitialize();
        if ok {
            Ok(())
        } else {
            Err("Windows canceled or could not complete the operation.".into())
        }
    }
}
pub fn empty_bin(path: &Path) -> Result<(), String> {
    let _root = bin_root(path).ok_or("Select the Recycle Bin at the root of a local drive.")?;
    #[cfg(windows)]
    {
        shell_call(&_root, true)
    }
    #[cfg(not(windows))]
    {
        Err("Use the desktop trash manager on this platform.".into())
    }
}
#[cfg(windows)]
pub fn properties(path: &Path) -> Result<(), String> {
    shell_call(path, false)
}
pub fn move_to(t: &Tree, id: Id, folder: &Path) -> Result<(), String> {
    let src = verify(t, id)?;
    let folder = dunce::canonicalize(folder).map_err(|e| e.to_string())?;
    if !folder.is_dir()
        || folder.starts_with(&src)
        || folder.iter().any(|s| s.eq_ignore_ascii_case(".git"))
    {
        return Err("Choose another destination folder.".into());
    }
    let dst = folder.join(src.file_name().ok_or("No file name")?);
    if fs::symlink_metadata(&dst).is_ok() {
        return Err("That name already exists at the destination.".into());
    }
    move_exclusive(&src, &dst)
        .map_err(|e| format!("Could not move the item. Choose a location on the same drive. {e}"))
}
#[cfg(windows)]
fn move_exclusive(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }
    let (s, d) = (wide(src), wide(dst));
    // SAFETY: two valid null-terminated paths live through the entire call.
    // No replace-existing or copy-allowed flags.
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(s.as_ptr(), d.as_ptr(), 0) }
        == 0
    {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn move_exclusive(src: &Path, dst: &Path) -> std::io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    Ok(renameat_with(CWD, src, CWD, dst, RenameFlags::NOREPLACE)?)
}
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn move_exclusive(_: &Path, _: &Path) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delete_checks_contents_and_keeps_siblings() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("folder");
        fs::create_dir_all(src.join("inside")).unwrap();
        fs::write(src.join("inside/file"), b"one").unwrap();
        fs::write(tmp.path().join("keep"), b"safe").unwrap();
        let old = scan::scan(tmp.path(), &Default::default()).unwrap();
        fs::write(src.join("inside/file"), b"something new").unwrap();
        assert!(permanent(&old, old.search("folder")[0]).is_err());
        assert!(src.join("inside/file").is_file());
        let tree = scan::scan(tmp.path(), &Default::default()).unwrap();
        assert!(permanent(&tree, 0).is_err());
        permanent(&tree, tree.search("folder")[0]).unwrap();
        assert!(!src.exists());
        assert!(tmp.path().join("keep").is_file());
    }
    #[test]
    #[cfg(windows)]
    fn only_offer_bin_for_a_real_drive_root_path() {
        assert_eq!(
            bin_root(Path::new(r"D:\$RECYCLE.BIN")),
            Some(PathBuf::from(r"D:\"))
        );
        for p in [
            r"C:\anything\$Recycle.Bin",
            r"\\host\share\$Recycle.Bin",
            r"C:\$Recycle.Bin\user",
            r"C:\other",
        ] {
            assert_eq!(bin_root(Path::new(p)), None)
        }
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "round trip through the real Windows Recycle Bin with a new temporary file"]
    fn recycle_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        let path = root.join("diskmiser-disposable-test.txt");
        fs::write(&path, "recovery check").unwrap();
        let t = scan::scan(&root, &Default::default()).unwrap();
        recycle(&t, t.children(0)[0]).unwrap();
        assert!(!path.exists());
        let matches: Vec<_> = trash::os_limited::list()
            .unwrap()
            .into_iter()
            .filter(|entry| entry.original_path() == path)
            .collect();
        assert_eq!(matches.len(), 1);
        trash::os_limited::restore_all(matches).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"recovery check");
    }
    #[test]
    fn guards_and_no_replace() {
        let base = tempfile::tempdir().unwrap();
        let src = base.path().join("source");
        let dst = base.path().join("destination");
        fs::create_dir_all(src.join("outer/repo/.git")).unwrap();
        fs::create_dir(&dst).unwrap();
        fs::write(src.join("report"), "fixture").unwrap();
        let t = scan::scan(&src, &Default::default()).unwrap();
        assert!(verify(&t, 0).is_err());
        assert!(verify(&t, t.search("outer")[0]).is_err());
        let id = t.search("report")[0];
        fs::write(dst.join("report"), "preserve").unwrap();
        assert!(move_to(&t, id, &dst).is_err());
        assert!(move_exclusive(&src.join("report"), &dst.join("report")).is_err());
        assert_eq!(fs::read(dst.join("report")).unwrap(), b"preserve");
        fs::write(src.join("report"), "changed size").unwrap();
        assert!(verify(&t, id).is_err());
        let t = scan::scan(&src, &Default::default()).unwrap();
        move_to(&t, t.search("report")[0], base.path()).unwrap();
        assert_eq!(
            fs::read(base.path().join("report")).unwrap(),
            b"changed size"
        );
        assert!(!src.join("report").exists());
    }
}
