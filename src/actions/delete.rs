//! Keep checks ahead of destructive work. Files can be unlinked independently,
//! but each directory must outlive all its children.
use super::*;
#[cfg(test)]
mod tests;
use rayon::prelude::*;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteStage {
    Verifying,
    Checking,
    Deleting,
    Recycling,
}

pub struct DeleteProgress {
    total: u64,
    scan: scan::Control,
    stage: Mutex<DeleteStage>,
    checked: AtomicU64,
    removed: AtomicU64,
}

fn count(t: &Tree, id: Id) -> u64 {
    let (files, dirs) = t.counts(id);
    files + dirs + u64::from(t.node(id).is_dir())
}

impl DeleteProgress {
    pub fn new(t: &Tree, id: Id) -> Self {
        Self {
            total: count(t, id),
            scan: scan::Control::default(),
            stage: Mutex::new(DeleteStage::Verifying),
            checked: AtomicU64::new(0),
            removed: AtomicU64::new(0),
        }
    }
    pub fn snapshot(&self) -> (DeleteStage, u64, u64) {
        let stage = *self.stage.lock().unwrap();
        let done = match stage {
            DeleteStage::Verifying => {
                let p = self.scan.progress.lock().unwrap();
                (p.files + p.dirs).min(self.total.saturating_sub(1))
            }
            DeleteStage::Checking => self.checked.load(Relaxed),
            DeleteStage::Deleting => self.removed.load(Relaxed),
            DeleteStage::Recycling => 0,
        };
        (stage, done, self.total)
    }
}

pub fn recycle(t: &Tree, id: Id) -> Result<(), String> {
    trash::delete(verify(t, id)?).map_err(|e| e.to_string())
}

pub fn recycle_with_progress(t: &Tree, id: Id, progress: &DeleteProgress) -> Result<(), String> {
    let path = verify_with_control(t, id, &progress.scan)?;
    *progress.stage.lock().unwrap() = DeleteStage::Recycling;
    trash::delete(path).map_err(|e| e.to_string())
}

pub fn permanent(t: &Tree, id: Id) -> Result<(), String> {
    remove(t, id, None)
}

pub fn permanent_with_progress(t: &Tree, id: Id, progress: &DeleteProgress) -> Result<(), String> {
    remove(t, id, Some(progress))
}

fn remove(t: &Tree, id: Id, progress: Option<&DeleteProgress>) -> Result<(), String> {
    let root = match progress {
        Some(p) => verify_with_control(t, id, &p.scan)?,
        None => verify(t, id)?,
    };
    if let Some(p) = progress {
        *p.stage.lock().unwrap() = DeleteStage::Checking;
    }

    // Breadth first gives a child-before-parent order on reversal and groups
    // siblings for path reuse. Never collect extra paths from the live disk.
    let (file_count, dir_count) = t.counts(id);
    let mut dirs = Vec::with_capacity(dir_count as usize + 1);
    let mut files = Vec::with_capacity(file_count as usize);
    if t.node(id).is_dir() {
        dirs.push(id)
    } else {
        files.push(id)
    }
    let mut i = 0;
    while i < dirs.len() {
        for &child in t.children(dirs[i]) {
            if t.node(child).is_dir() {
                dirs.push(child)
            } else {
                files.push(child)
            }
        }
        i += 1;
    }

    // Finish all preflight checks before deleting anything.
    let checked = progress.map(|p| &p.checked);
    visit(t, &dirs, checked, check_entry)?;
    visit(t, &files, checked, check_entry)?;
    if let Some(p) = progress {
        *p.stage.lock().unwrap() = DeleteStage::Deleting;
    }
    let removed = progress.map(|p| &p.removed);
    visit(t, &files, removed, |t, key, path| {
        unlink(t, key, path, &root)
    })?;
    // Directory removal is ordered. Never recursively delete unexpected files.
    for key in dirs.into_iter().rev() {
        unlink(t, key, &t.path(key), &root)?;
        if let Some(counter) = removed {
            counter.fetch_add(1, Relaxed);
        }
    }
    Ok(())
}

fn check_entry(t: &Tree, key: Id, path: &Path) -> Result<(), String> {
    let n = t.node(key);
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if scan::link(&meta) || n.is_dir() != meta.is_dir() || (!n.is_dir() && !matches_file(n, &meta))
    {
        return Err("Contents changed. Refresh and review before deleting.".into());
    }
    if n.is_dir() {
        let mut count = 0;
        for child in fs::read_dir(path).map_err(|e| e.to_string())? {
            let md = child
                .and_then(|e| e.metadata())
                .map_err(|e| e.to_string())?;
            if scan::link(&md) || !(md.is_dir() || md.is_file()) {
                return Err(
                    "Folder includes links or special entries. Inspect these manually.".into(),
                );
            }
            count += 1;
        }
        if count != t.children(key).len() {
            return Err("Folder contents changed. Refresh first.".into());
        }
    }
    Ok(())
}

fn matches_file(n: &scan::Node, meta: &fs::Metadata) -> bool {
    meta.is_file()
        && !scan::link(meta)
        && meta.len() == n.size
        && scan::modified(meta) == n.modified
        && scan::subsec(meta) == n.modified_nanos
}

fn unlink(t: &Tree, key: Id, path: &Path, root: &Path) -> Result<(), String> {
    let n = t.node(key);
    if !path.starts_with(root) || dunce::canonicalize(path).ok().as_deref() != Some(path) {
        return Err("Path changed. Deletion stopped.".into());
    }
    let result = if n.is_dir() {
        fs::remove_dir(path)
    } else {
        let m = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !matches_file(n, &m) {
            return Err("File changed. Deletion stopped.".into());
        }
        fs::remove_file(path)
    };
    result.map_err(|e| format!("Deletion stopped at {}. {e}", path.display()))
}

const CHUNK: usize = 32;
// Separate all deletion jobs from scans and ZIP compression, sharing a single
// small pool so three simultaneous deletes cannot triple the worker count.
fn pool() -> Option<&'static rayon::ThreadPool> {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism()
            .map_or(2, usize::from)
            .min(4);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .ok()
    })
    .as_ref()
}

fn visit(
    t: &Tree,
    ids: &[Id],
    counter: Option<&AtomicU64>,
    action: impl Fn(&Tree, Id, &Path) -> Result<(), String> + Sync,
) -> Result<(), String> {
    let error = OnceLock::new();
    let batch = |chunk: &[Id]| {
        let mut parent = None;
        let mut path = PathBuf::new();
        let mut completed = 0;
        for &key in chunk {
            if error.get().is_some() {
                break;
            }
            let n = t.node(key);
            if parent != Some(n.parent) {
                path = t.path(n.parent);
                parent = Some(n.parent);
            }
            path.push(&*n.name);
            if let Err(e) = action(t, key, &path) {
                let _ = error.set(e);
                break;
            }
            completed += 1;
            path.pop();
        }
        if let Some(count) = counter {
            count.fetch_add(completed, Relaxed);
        }
        if error.get().is_some() {
            Err(())
        } else {
            Ok(())
        }
    };
    if ids.len() >= CHUNK * 4
        && let Some(pool) = pool()
    {
        let _ = pool.install(|| ids.par_chunks(CHUNK).try_for_each(batch));
    } else {
        let _ = ids.chunks(CHUNK).try_for_each(batch);
    }
    error.into_inner().map_or(Ok(()), Err)
}
