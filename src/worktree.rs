//! Conservative checks for ordinary Git linked checkouts. There is intentionally
//! no filesystem deletion fallback. Run both public functions off the UI thread.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Review {
    pub branch: String,
    pub head: String,
    pub main: PathBuf,
    pub blockers: Vec<String>,
    pub summary: String,
    /// Explicitly ignored build/dependency folders that Git would erase.
    pub ignored: Vec<String>,
    // Bind confirmation to the exact checkout, registration and merge base.
    target: PathBuf,
    admin: PathBuf,
    main_head: String,
}

fn command(dir: &Path) -> Command {
    let mut git = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        git.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    // In particular, do not inherit an editor's GIT_DIR, GIT_INDEX_FILE or
    // injected configuration. -C keeps command lookup out of the target.
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            git.env_remove(key);
        }
    }
    git.stdin(Stdio::null())
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .args(["--no-optional-locks", "--no-pager", "-C"])
        .arg(dir)
        .args([
            "-c",
            "core.hooksPath=/dev/null",
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.untrackedCache=false",
            "-c",
            "core.ignoreStat=false",
            "-c",
            "maintenance.auto=false",
            "-c",
            "gc.auto=0",
        ]);
    git
}

fn run(git: &mut Command) -> Result<Output, String> {
    git.output().map_err(|e| format!("Could not run Git. {e}"))
}

fn checked(out: Output) -> Result<String, String> {
    if !out.status.success() {
        let message = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "Git failed ({}). {}",
            out.status,
            message.trim().chars().take(350).collect::<String>()
        ));
    }
    String::from_utf8(out.stdout)
        .map_err(|_| "Git returned a non-UTF-8 name. Review in Git.".into())
}

fn git(path: &Path, args: &[&str]) -> Result<String, String> {
    checked(run(command(path).args(args))?)
}

fn plain(path: &Path, directory: bool) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("{} — {e}", path.display()))?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err("Cannot verify a reparse point.".into());
        }
    }
    if !(if directory {
        meta.is_dir()
    } else {
        meta.is_file()
    }) {
        return Err(format!(
            "Not a regular Git checkout. Check {}",
            path.display()
        ));
    }
    Ok(())
}

// Use the same form of absolute local paths as Git for Windows.
fn canonical(path: &Path) -> Result<PathBuf, String> {
    let path = fs::canonicalize(path).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        let raw = path.to_str().ok_or("Unsupported worktree name.")?;
        let path = PathBuf::from(raw.strip_prefix(r"\\?\").unwrap_or(raw));
        if !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
        {
            return Err("Review network checkouts in Git.".into());
        }
        Ok(path)
    }
    #[cfg(not(windows))]
    Ok(path)
}

fn check_config(path: &Path) -> Result<(), String> {
    // Status can execute clean/process filters. Reject locally configured
    // drivers and include files before reading the working tree.
    let keys = git(
        path,
        &["config", "--null", "--name-only", "--list", "--no-includes"],
    )?;
    for key in keys.split_terminator('\0') {
        let key = key.to_ascii_lowercase();
        if key.starts_with("filter.")
            || key.starts_with("include.")
            || key.starts_with("includeif.")
            || key == "core.worktree"
            || key == "extensions.partialclone"
            || key.ends_with(".promisor")
        {
            return Err("Custom Git filters, includes, worktree paths or partial clones require manual review.".into());
        }
    }
    Ok(())
}

fn field<'a>(record: &'a str, key: &str) -> Option<&'a str> {
    record.split('\0').find_map(|s| s.strip_prefix(key))
}

fn hash(record: &str) -> Result<String, String> {
    field(record, "HEAD ")
        .filter(|id| matches!(id.len(), 40 | 64) && id.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_owned)
        .ok_or_else(|| "Incomplete Git worktree record.".into())
}

fn generated(root: &Path, path: &str) -> bool {
    let Some(name) = path.strip_suffix('/') else {
        return false;
    };
    let folder = Path::new(name);
    if !folder
        .components()
        .all(|p| matches!(p, std::path::Component::Normal(_)))
    {
        return false;
    }
    let dir = root.join(folder);
    let common = match folder.file_name().and_then(|s| s.to_str()) {
        Some(
            "node_modules" | ".next" | ".turbo" | "__pycache__" | ".pytest_cache" | ".ruff_cache"
            | ".mypy_cache",
        ) => true,
        Some("target") => dir.with_file_name("Cargo.toml").is_file(),
        _ => false,
    };
    common && plain(&dir, true).is_ok() && matches!(dir.join(".git").try_exists(), Ok(false))
}

pub fn inspect(path: &Path) -> Result<Review, String> {
    plain(path, true)?;
    plain(&path.join(".git"), false)?;
    let target = canonical(path)?;
    check_config(&target)?;
    let paths = git(
        &target,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--git-dir",
            "--git-common-dir",
        ],
    )?;
    let paths: Vec<_> = paths.lines().map(PathBuf::from).collect();
    let [top, admin, common] = paths.as_slice() else {
        return Err("Could not verify checkout paths.".into());
    };
    let main = common.parent().ok_or("Missing main checkout.")?.to_owned();
    if top != &target
        || !common.ends_with(".git")
        || admin.parent() != Some(&common.join("worktrees"))
        || !main.is_absolute()
        || main.starts_with(&target)
    {
        return Err("Only standard, linked Git worktrees can be removed.".into());
    }
    for path in [&main, common, &common.join("worktrees"), admin] {
        plain(path, true)?;
    }
    // A copied or misdirected .git file may resolve to another checkout's
    // index even if both directories have entries in the worktree list.
    let backlink = admin.join("gitdir");
    plain(&backlink, false)?;
    let pointer = fs::read_to_string(&backlink).map_err(|e| e.to_string())?;
    if canonical(&admin.join(pointer.trim_end_matches(['\r', '\n'])))? != target.join(".git") {
        return Err("Worktree registration points to another checkout.".into());
    }
    check_config(&main)?;
    let listing = git(&main, &["worktree", "list", "--porcelain", "-z"])?;
    let mut records = listing.split("\0\0").filter(|s| !s.is_empty());
    let first = records.next().ok_or("No main Git checkout.")?;
    if field(first, "worktree ").map(Path::new) != Some(&main) {
        return Err("Main checkout does not match Git registration.".into());
    }
    let mut found = None;
    let mut blockers = vec![];
    for record in records {
        let listed = Path::new(field(record, "worktree ").ok_or("Invalid worktree record.")?);
        if listed == target && found.is_none() {
            found = Some(record);
        } else if listed == target {
            return Err("Duplicate registration. Review in Git.".into());
        } else if let Ok(inner) = listed.strip_prefix(&target) {
            blockers.push(format!(
                "Contains a registered checkout at {}. Review it separately first.",
                inner.display()
            ));
        }
    }
    let record = found.ok_or("Path is not registered as a linked checkout.")?;
    let branch = field(record, "branch refs/heads/")
        .unwrap_or("(detached)")
        .to_owned();
    let head = hash(record)?;
    let main_head = hash(first)?;
    let main_branch = field(first, "branch refs/heads/")
        .ok_or("Main checkout has a detached HEAD. Review in Git.")?;
    if field(record, "locked").is_some() || field(record, "prunable").is_some() {
        blockers.push("Worktree is locked or pending pruning.".into());
    }
    for state in [
        "locked",
        "index.lock",
        "MERGE_HEAD",
        "REVERT_HEAD",
        "CHERRY_PICK_HEAD",
        "BISECT_START",
        "rebase-apply",
        "rebase-merge",
        "sequencer",
    ] {
        if admin.join(state).try_exists().map_err(|e| e.to_string())? {
            if state != "locked" || blockers.is_empty() {
                blockers.push(format!("Git operation or lock present ({state})."));
            }
            break;
        }
    }
    let comparison = run(command(&main).args(["merge-base", "--is-ancestor", &head, &main_head]))?;
    let merged = match comparison.status.code() {
        Some(0) => true,
        Some(1) => {
            blockers.push(format!("HEAD is not merged into {main_branch}."));
            false
        }
        _ => return Err(checked(comparison).unwrap_err()),
    };
    // Do not let assume-unchanged, sparse checkout or nested submodules
    // silently conceal edits. Skip submodule traversal in status itself.
    let index = git(&target, &["ls-files", "-v", "--stage", "-z"])?;
    if index
        .split_terminator('\0')
        .any(|s| !s.starts_with("H ") || s.starts_with("H 160000 "))
    {
        blockers.push("Index has hidden or conflicted entries or submodules.".into());
    }
    let status = run(command(&target).args([
        "status",
        "--porcelain=v1",
        "-z",
        "--no-renames",
        "--untracked-files=normal",
        "--ignored=matching",
        "--ignore-submodules=all",
    ]))?;
    if status.status.success() && !status.stderr.is_empty() {
        blockers.push("Git reported warnings while checking files. Review manually.".into());
    }
    let mut changes = 0;
    let mut ignored = vec![];
    let mut other = vec![];
    for entry in checked(status)?.split_terminator('\0') {
        match entry.strip_prefix("!! ") {
            Some(name) if generated(&target, name) => ignored.push(name.to_owned()),
            Some(name) => other.push(name.to_owned()),
            None => changes += 1,
        }
    }
    if changes > 0 {
        blockers.push(format!("{changes} changed or untracked entries."));
    }
    if let Some(example) = other.first() {
        blockers.push(format!(
            "{} other ignored entries, including {example}.",
            other.len()
        ));
    }
    let summary = format!(
        "{} into {main_branch} · {} · {} ignored entries",
        if merged { "Merged" } else { "Not merged" },
        if changes == 0 {
            "No reported changes"
        } else {
            "Local changes"
        },
        ignored.len() + other.len()
    );
    Ok(Review {
        branch,
        head,
        main,
        blockers,
        summary,
        ignored,
        target,
        admin: admin.clone(),
        main_head,
    })
}

/// Call only after confirmation covering *all* ignored folders in the review.
pub fn remove(path: &Path, expected: &Review) -> Result<(), String> {
    if !expected.blockers.is_empty() {
        return Err("This worktree has unresolved blockers.".into());
    }
    let current = inspect(path)?;
    if !current.blockers.is_empty() || &current != expected {
        return Err("Worktree or repository changed. Review again.".into());
    }
    checked(run(command(&current.main)
        .args(["worktree", "remove", "--"])
        .arg(&current.target))?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(path: &Path) {
        git(path, &["add", "-A"]).unwrap();
        git(
            path,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-m",
                "fixture",
            ],
        )
        .unwrap();
    }

    fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let main = canonical(temp.path()).unwrap();
        let linked = main.join(".claude/worktrees/agent task");
        git(&main, &["init", "-b", "main"]).unwrap();
        fs::write(main.join(".gitignore"), "node_modules/\nsecret.env\n").unwrap();
        fs::write(main.join("note"), "original").unwrap();
        commit(&main);
        git(
            &main,
            &["worktree", "add", "-b", "review", linked.to_str().unwrap()],
        )
        .unwrap();
        (temp, main, linked)
    }

    #[test]
    fn nested_checkouts_block_removal_even_if_ignored() {
        let (_temp, main, linked) = fixture();
        let inner = linked.join("node_modules/nested");
        git(
            &main,
            &["worktree", "add", "--detach", inner.to_str().unwrap()],
        )
        .unwrap();
        let r = inspect(&linked).unwrap();
        assert!(r.blockers.iter().any(|s| s.contains("nested")));
        assert!(remove(&linked, &r).is_err());
        assert!(inner.join("note").exists());
    }
    #[test]
    fn only_explicitly_reviewed_ignored_folders_are_eligible() {
        let (_temp, main, linked) = fixture();
        assert!(inspect(&main).is_err());
        let old = inspect(&linked).unwrap();
        assert!(old.blockers.is_empty(), "{old:?}");
        fs::create_dir(linked.join("node_modules")).unwrap();
        fs::write(linked.join("node_modules/npm"), "fixture").unwrap();
        assert!(remove(&linked, &old).is_err());
        let updated = inspect(&linked).unwrap();
        assert_eq!(updated.ignored, ["node_modules/"]);
        assert!(updated.blockers.is_empty(), "{updated:?}");
        remove(&linked, &updated).unwrap();
        assert!(!linked.exists());
        assert!(main.join("note").exists());
        assert!(git(&main, &["rev-parse", "review"]).is_ok());
    }

    #[test]
    fn changed_untracked_ignored_locked_and_unmerged_work_is_protected() {
        let (_temp, main, linked) = fixture();
        let original = inspect(&linked).unwrap();
        fs::write(linked.join("note"), "modified").unwrap();
        fs::write(linked.join("scratch"), "untracked").unwrap();
        fs::write(linked.join("secret.env"), "fixture").unwrap();
        assert!(remove(&linked, &original).is_err());
        let dirty = inspect(&linked).unwrap();
        assert!(dirty.blockers.iter().any(|b| b.contains("2 changed")));
        assert!(dirty.blockers.iter().any(|b| b.contains("secret.env")));
        fs::remove_file(linked.join("secret.env")).unwrap();
        commit(&linked);
        git(&main, &["worktree", "lock", linked.to_str().unwrap()]).unwrap();
        let blocked = inspect(&linked).unwrap();
        assert!(blocked.blockers.iter().any(|b| b.contains("locked")));
        assert!(blocked.blockers.iter().any(|b| b.contains("not merged")));
        assert!(remove(&linked, &blocked).is_err());
        assert!(linked.exists());
    }

    #[test]
    fn rejects_copied_git_markers_and_custom_filters() {
        let (_temp, main, linked) = fixture();
        let copy = main.join("imposter");
        fs::create_dir(&copy).unwrap();
        fs::copy(linked.join(".git"), copy.join(".git")).unwrap();
        assert!(inspect(&copy).is_err());
        git(&main, &["config", "filter.fixture.clean", "unused"]).unwrap();
        assert!(inspect(&linked).unwrap_err().contains("filters"));
    }
}
