use rayon::prelude::*;
#[cfg(feature = "gui")]
pub mod refresh;
#[cfg(feature = "gui")]
mod selection;
use std::{
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub type Id = u32;
const FILE: Id = Id::MAX;
pub const DAY: u64 = 86400;
pub fn now() -> u64 {
    seconds(SystemTime::now())
}
fn seconds(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
pub fn modified(m: &fs::Metadata) -> u64 {
    m.modified().map(seconds).unwrap_or_default()
}
pub fn subsec(m: &fs::Metadata) -> u32 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.subsec_nanos())
}
pub fn link(m: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    m.is_symlink()
}
pub fn bytes(n: u64) -> String {
    if n < 1024 {
        return format!("{n} B");
    }
    let mut x = n as f64;
    let mut unit = "B";
    for u in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        x /= 1024.;
        unit = u;
        if x < 1024. {
            break;
        }
    }
    format!("{x:.1} {unit}")
}
pub fn date(t: u64) -> String {
    if t == 0 {
        return "Unknown".into();
    }
    chrono::DateTime::from_timestamp(t as i64, 0)
        .map(|x| {
            x.with_timezone(&chrono::Local)
                .format("%b %e, %Y  %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Hint {
    #[default]
    None,
    Download,
    Old,
    Build,
    Cache,
    Temp,
    Worktree,
}
impl Hint {
    pub fn reason(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Download => {
                "In Downloads for 30+ days since modification. Check for the original before removing."
            }
            Self::Old => {
                "At least 10 MiB and unchanged for a year. Check whether you still need it."
            }
            Self::Build => "Possible build output or dependencies. Verify you can rebuild it.",
            Self::Cache => "Possible cache. Confirm it contains no offline or personal data.",
            Self::Temp => "Temporary file or incomplete download older than 7 days.",
            Self::Worktree => {
                "Possible linked Git checkout. Check its registration, changes and commits first."
            }
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Download => "Download",
            Self::Old => "Old file",
            Self::Build => "Build",
            Self::Cache => "Cache",
            Self::Temp => "Temporary",
            Self::Worktree => "Worktree",
        }
    }
}
fn named(n: &OsStr, s: &str) -> bool {
    n.eq_ignore_ascii_case(s)
}
fn hint(name: &OsStr, dir: bool, age: u64, size: u64, downloads: bool) -> Hint {
    if dir {
        if [
            "node_modules",
            "target",
            "dist",
            ".next",
            "__pycache__",
            ".turbo",
            ".gradle",
        ]
        .iter()
        .any(|s| named(name, s))
        {
            Hint::Build
        } else if [
            ".cache",
            "cache",
            "caches",
            ".pytest_cache",
            "code cache",
            "gpucache",
            ".npm",
            ".parcel-cache",
        ]
        .iter()
        .any(|s| named(name, s))
        {
            Hint::Cache
        } else {
            Hint::None
        }
    } else if downloads && age >= 30 * DAY {
        Hint::Download
    } else if age >= 7 * DAY
        && Path::new(name)
            .extension()
            .is_some_and(|x| ["tmp", "part", "crdownload"].iter().any(|e| named(x, e)))
    {
        Hint::Temp
    } else if age >= 365 * DAY && size >= 10 * 1024 * 1024 {
        Hint::Old
    } else {
        Hint::None
    }
}

// File entries never store a full path or a vector. Only folders own child lists.
#[derive(Clone)]
pub struct Node {
    pub name: Box<OsStr>,
    pub size: u64,
    pub modified: u64,
    pub modified_nanos: u32,
    pub parent: Id,
    dir: Id,
    pub hint: Hint,
}
impl Node {
    pub fn is_dir(&self) -> bool {
        self.dir != FILE
    }
}
#[derive(Default)]
struct Folder {
    ids: Vec<Id>,
    files: u64,
    dirs: u64,
    git: bool,
    incomplete: bool,
    direct_git: bool,
    direct_skipped: u64,
    direct_links: u64,
}
pub struct Tree {
    pub root: PathBuf,
    nodes: Vec<Node>,
    folders: Vec<Folder>,
    #[cfg(feature = "gui")]
    free_nodes: Vec<Id>,
    #[cfg(feature = "gui")]
    free_dirs: Vec<Id>,
    pub candidates: Vec<Id>,
    pub worktrees: Vec<Id>,
    pub skipped: u64,
    pub links: u64,
    pub excluded: u64,
    pub errors: Vec<String>,
    pub elapsed: Duration,
    pub space: Option<(u64, u64)>,
}
impl Tree {
    pub fn iter(&self) -> impl Iterator<Item = (Id, &Node)> {
        self.nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.parent != FILE)
            .map(|(i, n)| (i as Id, n))
    }
    pub fn node(&self, id: Id) -> &Node {
        &self.nodes[id as usize]
    }
    fn folder(&self, id: Id) -> Option<&Folder> {
        self.folders.get(self.node(id).dir as usize)
    }
    pub fn children(&self, id: Id) -> &[Id] {
        self.folder(id)
            .map(|d| d.ids.as_slice())
            .unwrap_or_default()
    }
    pub fn counts(&self, id: Id) -> (u64, u64) {
        self.folder(id).map(|d| (d.files, d.dirs)).unwrap_or((1, 0))
    }
    pub fn incomplete(&self, id: Id) -> bool {
        self.folder(id).is_some_and(|f| f.incomplete)
    }
    pub fn has_git(&self, id: Id) -> bool {
        self.folder(id).is_some_and(|f| f.git)
    }
    pub fn ancestors(&self, mut id: Id) -> Vec<Id> {
        let mut v = vec![id];
        while id != 0 {
            id = self.node(id).parent;
            v.push(id)
        }
        v.reverse();
        v
    }
    pub fn path(&self, id: Id) -> PathBuf {
        let mut out = self.root.clone();
        for p in self.ancestors(id).into_iter().skip(1) {
            out.push(&*self.node(p).name)
        }
        out
    }
    pub fn locate(&self, path: &Path) -> Option<Id> {
        let mut id = 0;
        for part in path.strip_prefix(&self.root).ok()?.iter() {
            id = *self
                .children(id)
                .iter()
                .find(|&&i| self.node(i).name.as_ref() == part)?;
        }
        Some(id)
    }
    pub fn search(&self, q: &str) -> Vec<Id> {
        let query = q.to_lowercase();
        let mut results: Vec<Id> = self
            .nodes
            .par_iter()
            .enumerate()
            .skip(1)
            .filter(|(_, n)| n.parent != FILE)
            .filter_map(|(i, n)| {
                n.name
                    .to_string_lossy()
                    .to_lowercase()
                    .contains(&query)
                    .then_some(i as Id)
            })
            .collect();
        results.par_sort_unstable_by_key(|i| std::cmp::Reverse(self.node(*i).size));
        results
    }
    fn finish(&mut self) {
        // Parents are always allocated before their descendants.
        for i in (1..self.nodes.len()).rev() {
            let n = &self.nodes[i];
            let p = n.parent as usize;
            let size = n.size;
            let parent = self.nodes[p].dir as usize;
            let (files, dirs) = self.counts(i as Id);
            let git = self.has_git(i as Id);
            let partial = self.incomplete(i as Id);
            let d = &mut self.folders[parent];
            d.files += files;
            d.dirs += dirs + u64::from(n.is_dir());
            d.git |= git;
            d.incomplete |= partial;
            self.nodes[p].size = self.nodes[p].size.saturating_add(size);
        }
        let key = |i: &Id| std::cmp::Reverse(self.nodes[*i as usize].size);
        self.folders
            .par_iter_mut()
            .for_each(|d| d.ids.sort_unstable_by_key(key));
        self.index_hints();
    }
    fn index_hints(&mut self) {
        for (i, n) in self.nodes.iter().enumerate() {
            if n.hint == Hint::Worktree {
                self.worktrees.push(i as Id);
            }
            if i > 0 && n.hint != Hint::None && n.size > 0 {
                self.candidates.push(i as Id)
            }
        }
        let key = |i: &Id| std::cmp::Reverse(self.nodes[*i as usize].size);
        self.candidates.par_sort_unstable_by_key(key);
        self.worktrees.sort_unstable_by_key(key);
    }
}

#[derive(Default, Clone)]
pub struct Progress {
    pub path: PathBuf,
    pub files: u64,
    pub dirs: u64,
    pub processed: u64,
    pub estimate: f32,
    pub sorting: bool,
    pub bytes: u64,
    pub skipped: u64,
    pub top: Vec<(String, u64)>,
}
#[derive(Default)]
pub struct Control {
    pub stop: AtomicBool,
    pub progress: Mutex<Progress>,
    #[cfg(feature = "gui")]
    pub temporary_files: Vec<std::sync::Arc<Mutex<Option<PathBuf>>>>,
}
impl Control {
    #[cfg(feature = "gui")]
    pub fn is_temporary(&self, path: &Path) -> bool {
        self.temporary_files
            .iter()
            .any(|slot| slot.lock().unwrap().as_deref() == Some(path))
    }
    pub fn cancelled(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    pub fn cancel(&self) {
        self.stop.store(true, Ordering::Relaxed)
    }
}
struct Job {
    id: Id,
    path: PathBuf,
    downloads: bool,
    grouped: bool,
    top: Id,
    weight: f64,
}
#[derive(Default)]
struct Listing {
    nodes: Vec<Node>,
    errors: Vec<String>,
    skipped: u64,
    links: u64,
    git: bool,
    linked: bool,
    excluded: u64,
    subdirs: usize,
}
impl Listing {
    fn error(&mut self, path: &Path, e: std::io::Error) {
        self.skipped += 1;
        if self.errors.len() < 3 {
            self.errors.push(format!("{}  •  {e}", path.display()))
        }
    }
}
pub struct ScanOptions {
    pub exclude: globset::GlobSet,
    pub one_file_system: bool,
}
impl Default for ScanOptions {
    fn default() -> Self {
        Self {
            exclude: globset::GlobSet::empty(),
            one_file_system: false,
        }
    }
}
struct Scope<'a> {
    root: &'a Path,
    options: &'a ScanOptions,
    #[cfg(unix)]
    device: u64,
}
fn read(job: &Job, at: u64, ctl: &Control, scope: &Scope<'_>) -> Listing {
    let mut entries = Listing::default();
    let listing = match fs::read_dir(&job.path) {
        Ok(entries) => entries,
        Err(e) => {
            entries.error(&job.path, e);
            return entries;
        }
    };
    for item in listing {
        if ctl.cancelled() {
            break;
        }
        let entry = match item {
            Ok(e) => e,
            Err(e) => {
                entries.error(&job.path, e);
                continue;
            }
        };
        let name = entry.file_name();
        // A sibling job can trigger a new parent listing during a ZIP write.
        // Only skip the exact temporary outputs owned by this instance.
        #[cfg(feature = "gui")]
        if !ctl.temporary_files.is_empty()
            && name.as_encoded_bytes().starts_with(b".diskmiser-")
            && ctl.is_temporary(&entry.path())
        {
            continue;
        }
        let exclude = &scope.options.exclude;
        if !exclude.is_empty()
            && (exclude.is_match(&name)
                || entry
                    .path()
                    .strip_prefix(scope.root)
                    .is_ok_and(|p| exclude.is_match(p)))
        {
            entries.excluded += 1;
            continue;
        }
        let dotgit = named(&name, ".git");
        entries.git |= dotgit;
        let m = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                entries.error(&entry.path(), e);
                continue;
            }
        };
        if link(&m) || !(m.is_file() || m.is_dir()) {
            entries.links += 1;
            continue;
        }
        #[cfg(unix)]
        if scope.options.one_file_system && std::os::unix::fs::MetadataExt::dev(&m) != scope.device
        {
            entries.excluded += 1;
            continue;
        }
        let dir = m.is_dir();
        entries.subdirs += usize::from(dir);
        entries.linked |= dotgit && !dir;
        let stamp = modified(&m);
        let age = if stamp > 0 {
            at.saturating_sub(stamp)
        } else {
            0
        };
        let size = if dir { 0 } else { m.len() };
        // Surface the cache or dependency root once, rather than every
        // stale package inside it. Git registration detection stays separate.
        let hint = if job.grouped || dotgit {
            Hint::None
        } else {
            hint(&name, dir, age, size, job.downloads)
        };
        entries.nodes.push(Node {
            name: name.into_boxed_os_str(),
            size,
            modified: stamp,
            modified_nanos: subsec(&m),
            parent: job.id,
            dir: if dir { 0 } else { FILE },
            hint,
        });
    }
    entries
}
pub fn scan(path: &Path, ctl: &Control) -> Result<Tree, String> {
    scan_with(path, ctl, &ScanOptions::default())
}
pub fn scan_with(path: &Path, ctl: &Control, options: &ScanOptions) -> Result<Tree, String> {
    let start = Instant::now();
    let at = now();
    let md = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if link(&md) || !md.is_dir() {
        return Err(
            "Choose a regular folder or a drive. Links and reparse points are skipped.".into(),
        );
    }
    let root = dunce::canonicalize(path).map_err(|e| e.to_string())?;
    let name = OsString::from(root.file_name().unwrap_or(root.as_os_str())).into_boxed_os_str();
    let root_node = Node {
        name,
        size: 0,
        modified: modified(&md),
        modified_nanos: subsec(&md),
        parent: 0,
        dir: 0,
        hint: Hint::None,
    };
    let mut tree = Tree {
        root: root.clone(),
        nodes: vec![root_node],
        folders: vec![Folder::default()],
        #[cfg(feature = "gui")]
        free_nodes: vec![],
        #[cfg(feature = "gui")]
        free_dirs: vec![],
        candidates: vec![],
        worktrees: vec![],
        skipped: 0,
        links: 0,
        excluded: 0,
        errors: vec![],
        elapsed: Duration::ZERO,
        space: fs2::available_space(&root)
            .ok()
            .zip(fs2::total_space(&root).ok()),
    };
    let downloads = root.iter().any(|s| named(s, "Downloads"));
    let scope = Scope {
        root: &root,
        options,
        #[cfg(unix)]
        device: std::os::unix::fs::MetadataExt::dev(&md),
    };
    let mut queue = vec![Job {
        id: 0,
        grouped: root.iter().any(|s| named(s, ".git")),
        path: root.clone(),
        downloads,
        top: 0,
        weight: 1.,
    }];
    let mut latest = Progress::default();
    let mut completed = 0.;
    let mut last = start;
    let mut totals = std::collections::HashMap::<Id, u64>::new();
    // Bounded batches keep the work queue local and amortize synchronization.
    while !queue.is_empty() {
        if ctl.cancelled() {
            return Err("Scan canceled".into());
        }
        let batch = queue.split_off(queue.len().saturating_sub(256));
        let results: Vec<_> = batch.par_iter().map(|j| read(j, at, ctl, &scope)).collect();
        for (job, listing) in batch.into_iter().zip(results) {
            // Share a parent's budget among its children. The estimate grows
            // monotonically without a second traversal to count entries.
            latest.processed += 1;
            let share = job.weight / (listing.subdirs.max(1) as f64);
            if listing.subdirs == 0 {
                completed += share;
            }
            latest.estimate = (completed as f32).clamp(0., 1.) * 0.97;
            if job.id == 0 && listing.skipped > 0 && listing.nodes.is_empty() {
                return Err(listing.errors[0].clone());
            }
            let dir = tree.node(job.id).dir as usize;
            let folder = &mut tree.folders[dir];
            folder.git = listing.git;
            folder.direct_git = listing.git;
            folder.direct_skipped = listing.skipped;
            folder.direct_links = listing.links;
            folder.incomplete = listing.skipped > 0;
            folder.ids.reserve_exact(listing.nodes.len());
            if listing.linked {
                tree.nodes[job.id as usize].hint = Hint::Worktree;
            }
            tree.skipped += listing.skipped;
            tree.links += listing.links;
            tree.excluded += listing.excluded;
            tree.errors
                .extend(listing.errors.into_iter().take(24 - tree.errors.len()));
            if tree.nodes.len() + listing.nodes.len() >= FILE as usize {
                return Err("Too many entries. Scan a smaller folder.".into());
            }
            let mut subtotal = 0u64;
            for mut n in listing.nodes {
                let id = tree.nodes.len() as Id;
                tree.folders[dir].ids.push(id);
                let top = if job.id == 0 { id } else { job.top };
                if n.is_dir() {
                    n.dir = tree.folders.len() as Id;
                    tree.folders.push(Folder::default());
                    queue.push(Job {
                        weight: share,
                        id,
                        path: job.path.join(&*n.name),
                        downloads: job.downloads || named(&n.name, "Downloads"),
                        grouped: job.grouped
                            || matches!(n.hint, Hint::Build | Hint::Cache)
                            || named(&n.name, ".git"),
                        top,
                    });
                    latest.dirs += 1;
                } else {
                    latest.files += 1;
                    subtotal = subtotal.saturating_add(n.size);
                    if job.id == 0 {
                        totals.insert(id, n.size);
                    }
                }
                tree.nodes.push(n);
            }
            latest.bytes = latest.bytes.saturating_add(subtotal);
            if job.id != 0 {
                let total = totals.entry(job.top).or_default();
                *total = total.saturating_add(subtotal)
            }
            if last.elapsed() >= Duration::from_millis(180) {
                latest.path = job.path;
                latest.skipped = tree.skipped;
                let mut top: Vec<_> = totals.iter().map(|(&id, &s)| (id, s)).collect();
                if top.len() > 64 {
                    top.select_nth_unstable_by_key(64, |v| std::cmp::Reverse(v.1));
                    top.truncate(64);
                }
                top.sort_unstable_by_key(|v| std::cmp::Reverse(v.1));
                latest.top = top
                    .into_iter()
                    .map(|(id, s)| (tree.node(id).name.to_string_lossy().into_owned(), s))
                    .collect();
                *ctl.progress.lock().unwrap() = latest.clone();
                last = Instant::now();
            }
        }
    }
    if ctl.cancelled() {
        return Err("Scan canceled".into());
    }
    latest.sorting = true;
    latest.skipped = tree.skipped;
    latest.estimate = 0.97;
    *ctl.progress.lock().unwrap() = latest;
    tree.finish();
    ctl.progress.lock().unwrap().estimate = 1.;
    tree.elapsed = start.elapsed();
    Ok(tree)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_order_candidates_and_registration_hints() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("Downloads");
        fs::create_dir_all(root.join(".claude/worktrees/checkout/node_modules")).unwrap();
        fs::write(root.join(".claude/worktrees/checkout/.git"), b"gitdir").unwrap();
        fs::write(
            root.join(".claude/worktrees/checkout/node_modules/module"),
            [1; 800],
        )
        .unwrap();
        fs::write(root.join("tiny"), [42]).unwrap();
        let t = scan(&root, &Control::default()).unwrap();
        assert_eq!(t.node(0).size, 807);
        assert_eq!(t.counts(0), (3, 4));
        assert_eq!(t.children(0).len(), 2);
        assert_eq!(t.node(t.children(0)[0]).size, 806);
        assert_eq!(t.worktrees.len(), 1);
        assert!(t.has_git(0));
        assert_eq!(t.candidates.len(), 2);
        let id = t.worktrees[0];
        assert_eq!(t.locate(&t.path(id)), Some(id));
        assert_eq!(t.search("CHECk"), vec![id]);
        assert_eq!(t.node(t.search("module")[0]).hint, Hint::Build);
    }
    #[test]
    fn groups_generated_children_but_preserves_nested_git_detection() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("node_modules/example/dist/.cache")).unwrap();
        fs::write(root.join("node_modules/example/dist/.cache/one"), "1").unwrap();
        fs::write(root.join("node_modules/example/.git"), "marker").unwrap();
        let t = scan(root, &Control::default()).unwrap();
        assert_eq!(t.worktrees.len(), 1);
        assert_eq!(t.candidates.len(), 2);
        assert_eq!(t.node(t.search("dist")[0]).hint, Hint::None);
        assert!(t.has_git(t.search("node_modules")[0]));
    }
    #[test]
    fn reasons_and_cancel() {
        assert_eq!(
            hint("abc".as_ref(), false, 31 * DAY, 12, true),
            Hint::Download
        );
        assert_eq!(hint("abc".as_ref(), false, 29 * DAY, 12, true), Hint::None);
        assert_eq!(
            hint("abc".as_ref(), false, 366 * DAY, 12000000, false),
            Hint::Old
        );
        let ctl = Control::default();
        ctl.cancel();
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(scan(tmp.path(), &ctl).err().unwrap(), "Scan canceled");
    }
    #[test]
    fn skips_directory_links() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        #[cfg(unix)]
        std::os::unix::fs::symlink(root, root.join("loop")).unwrap();
        #[cfg(windows)]
        if std::os::windows::fs::symlink_dir(root, root.join("loop")).is_err() {
            return;
        }
        let t = scan(root, &Control::default()).unwrap();
        assert_eq!(t.links, 1);
        assert_eq!(t.counts(0), (0, 0));
    }
}
