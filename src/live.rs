use super::*;
use diskmiser::scan::refresh::Patch;
use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

const BATCH_LIMIT: usize = 4096;
const FLASH: Duration = Duration::from_millis(2600);

#[derive(Default)]
struct Pending {
    paths: HashSet<PathBuf>,
    deleting: Vec<PathBuf>,
    overflow: bool,
    first: Option<Instant>,
    last: Option<Instant>,
    error: Option<String>,
    ready: bool,
}
impl Pending {
    fn event(&mut self, event: notify::Result<Event>) {
        match event {
            Ok(evt) if evt.need_rescan() => self.overflow = true,
            Ok(evt) if matches!(evt.kind, EventKind::Access(_)) => return,
            Ok(evt) => {
                if self.overflow {
                    return;
                }
                // The scheduler refreshes these branches on completion, including
                // partial failures. A large delete must not overflow the queue
                // or repeatedly index the same disappearing directory.
                let mut paths = evt
                    .paths
                    .into_iter()
                    .filter(|p| !self.deleting.iter().any(|root| p.starts_with(root)))
                    .peekable();
                if paths.peek().is_none() {
                    return;
                }
                self.paths.extend(paths);
                if self.paths.len() > BATCH_LIMIT {
                    self.paths.clear();
                    self.overflow = true;
                }
            }
            Err(e) => {
                self.error = Some(e.to_string());
                self.overflow = true;
            }
        }
        self.first.get_or_insert_with(Instant::now);
        self.last = Some(Instant::now());
    }
    fn take(&mut self) -> Option<(bool, Vec<PathBuf>)> {
        if self.last?.elapsed() < Duration::from_millis(250)
            && self.first?.elapsed() < Duration::from_secs(1)
        {
            return None;
        }
        self.first = None;
        self.last = None;
        Some((
            std::mem::take(&mut self.overflow),
            self.paths.drain().collect(),
        ))
    }
}

/// Construct and drop native watchers away from egui. Linux may need to
/// register one kernel watch per directory. An unavailable watch is visible.
pub struct Monitor {
    pending: Arc<Mutex<Pending>>,
    stop: Arc<AtomicBool>,
    _hold: mpsc::Sender<()>,
}
impl Monitor {
    pub(super) fn deleting(&self, paths: &[&std::path::Path]) {
        let mut q = self.pending.lock().unwrap();
        if !q
            .deleting
            .iter()
            .map(PathBuf::as_path)
            .eq(paths.iter().copied())
        {
            q.deleting = paths.iter().map(|p| p.to_path_buf()).collect();
        }
    }

    pub fn start(root: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let pending = Arc::new(Mutex::new(Pending::default()));
        let events = pending.clone();
        let shared = pending.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let quit = stop.clone();
        thread::spawn(move || {
            let setup = || -> Answer<RecommendedWatcher> {
                let path = dunce::canonicalize(root).map_err(|e| e.to_string())?;
                if quit.load(Ordering::Relaxed) {
                    return Err("Stopped".into());
                }
                let mut watcher = RecommendedWatcher::new(
                    move |evt| events.lock().unwrap().event(evt),
                    Config::default().with_follow_symlinks(false),
                )
                .map_err(|e| e.to_string())?;
                watcher
                    .watch(&path, RecursiveMode::Recursive)
                    .map_err(|e| e.to_string())?;
                Ok(watcher)
            };
            match setup() {
                Ok(_watcher) => {
                    shared.lock().unwrap().ready = true;
                    let _ = rx.recv();
                }
                Err(err) => shared.lock().unwrap().error = Some(err),
            }
        });
        Self {
            pending,
            stop,
            _hold: tx,
        }
    }
}
impl Drop for Monitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed)
    }
}
enum Update {
    Changes(Patch),
    All(Tree),
}
struct Task {
    rx: Receiver<Answer<Update>>,
    ctl: Arc<Control>,
    manual: bool,
}
impl Drop for Task {
    fn drop(&mut self) {
        self.ctl.cancel()
    }
}
#[derive(Default)]
pub struct Live {
    pub palette: treemap::Palette,
    pub monitor: Option<Monitor>,
    task: Option<Task>,
    manual: Vec<PathBuf>,
    flashes: HashMap<Id, Instant>,
    pub issue: Option<String>,
    pub last_change: Option<(String, Instant)>,
}
impl Live {
    pub fn pause(&mut self) {
        *self = Self {
            palette: std::mem::take(&mut self.palette),
            ..Default::default()
        };
    }
    pub fn flash(&self, id: Id) -> f32 {
        self.flashes.get(&id).map_or(0., |ts| {
            (1. - ts.elapsed().as_secs_f32() / FLASH.as_secs_f32()).max(0.)
        })
    }
    pub fn status(&self) -> &'static str {
        if self.issue.is_some() {
            "Check live updates"
        } else if self.task.is_some() {
            "Updating…"
        } else if let Some(m) = &self.monitor {
            if m.pending.lock().unwrap().ready {
                "Live"
            } else {
                "Connecting…"
            }
        } else {
            "Paused"
        }
    }
    pub fn refresh(&mut self, path: PathBuf) {
        self.manual.push(path)
    }
    pub fn manual_pending(&self) -> bool {
        !self.manual.is_empty() || self.task.as_ref().is_some_and(|t| t.manual)
    }
}
impl App {
    fn install_update(&mut self, update: Update, manual: bool) {
        let Some(data) = self.tree.as_mut() else {
            return;
        };
        let Some(t) = Arc::get_mut(data) else { return };
        // IDs are reused after deletions. Keep user navigation tied to paths.
        let selected = t.path(self.selected);
        let extras: Vec<_> = self.extra.iter().map(|&id| t.path(id)).collect();
        let current = t.path(self.folder);
        let back: Vec<_> = self.back.iter().map(|id| t.path(*id)).collect();
        let forward: Vec<_> = self.forward.iter().map(|id| t.path(*id)).collect();
        let paths = match update {
            Update::All(new) => {
                let root = new.root.clone();
                let old = std::mem::replace(t, new);
                thread::spawn(move || drop(old));
                vec![root]
            }
            Update::Changes(patch) => {
                let paths = patch.paths.clone();
                if paths.is_empty() {
                    t.apply(patch);
                    if manual {
                        self.live.last_change = Some(("Up to date".into(), Instant::now()))
                    }
                    return;
                }
                t.apply(patch);
                paths
            }
        };
        self.folder = current
            .ancestors()
            .filter_map(|p| t.locate(p))
            .find(|id| t.node(*id).is_dir())
            .unwrap_or(0);
        self.extra = extras.iter().filter_map(|p| t.locate(p)).collect();
        self.selected = t
            .locate(&selected)
            .or_else(|| {
                let id = self.extra.iter().copied().min()?;
                self.extra.remove(&id);
                Some(id)
            })
            .unwrap_or(self.folder);
        self.hidden.rebuild(t);
        let restore = |p: &PathBuf| t.locate(p).filter(|id| t.node(*id).is_dir());
        self.back = back.iter().filter_map(restore).collect();
        self.forward = forward.iter().filter_map(restore).collect();
        self.filter.invalidate();
        // No confirmation may survive a changed worktree. Other checkouts
        // keep their reviews and an ongoing batch may continue.
        let affected = |id: &Id| {
            if !t.worktrees.contains(id) {
                return true;
            }
            let path = t.path(*id);
            paths
                .iter()
                .any(|p| p.starts_with(&path) || path.starts_with(p))
        };
        self.git.chosen.retain(|id| !affected(id));
        self.git.done.retain(|id, _| !affected(id));
        self.git.pending.retain(|id| !affected(id));
        if self
            .git
            .running
            .as_ref()
            .is_some_and(|(id, _)| affected(id))
        {
            self.git.running = None
        }
        let at = Instant::now();
        self.live.flashes.clear();
        for p in paths.iter().take(1024) {
            if let Some(id) = p.ancestors().find_map(|p| t.locate(p)) {
                for parent in t.ancestors(id) {
                    self.live.flashes.insert(parent, at);
                }
            }
        }
        let name = paths
            .first()
            .and_then(|p| p.file_name())
            .unwrap_or_default()
            .to_string_lossy();
        self.live.last_change = Some((
            if paths.len() > 1 {
                format!("{} changes", paths.len())
            } else {
                format!("Updated {name}")
            },
            at,
        ));
    }
    pub fn live_tick(&mut self, ctx: &Context) {
        if self.tree.is_none()
            || self.job.is_some()
            || self.dialog.is_some()
            || ctx.input(|i| i.pointer.any_down())
            || eframe::egui::Popup::is_any_open(ctx)
        {
            return;
        }
        if let Some(w) = &self.live.monitor {
            let mut q = w.pending.lock().unwrap();
            if let Some(e) = q.error.take() {
                self.live.issue = Some(e)
            }
            ctx.request_repaint_after(Duration::from_millis(190));
        }
        if self.live.task.is_some() {
            ctx.request_repaint_after(Duration::from_millis(60));
            if let Some(t) = &self.tree
                && Arc::strong_count(t) > 1
            {
                return;
            }
            if let Some(job) = &self.live.task
                && let Some(done) = poll(&job.rx)
            {
                let manual = job.manual;
                self.live.task = None;
                match done {
                    Ok(update) => self.install_update(update, manual),
                    Err(e) => {
                        if manual {
                            self.message = e
                        } else {
                            self.live.issue = Some(e)
                        }
                    }
                }
            }
        }
        if self.live.task.is_none() {
            let manual = !self.live.manual.is_empty();
            let todo = if manual {
                Some((false, std::mem::take(&mut self.live.manual)))
            } else {
                self.live
                    .monitor
                    .as_ref()
                    .and_then(|w| w.pending.lock().unwrap().take())
            };
            if let Some((full, mut paths)) = todo {
                let ctl = self.operations.scan_control();
                if !manual && !full {
                    paths.retain(|path| !ctl.is_temporary(path));
                    if paths.is_empty() {
                        return;
                    }
                }
                let t = self.tree.as_ref().unwrap().clone();
                let c = ctl.clone();
                let rx = background(move || {
                    if full || (manual && paths.contains(&t.root)) {
                        scan::scan(&t.root, &c).map(Update::All)
                    } else {
                        t.prepare(&paths, manual, &c).map(Update::Changes)
                    }
                });
                self.live.task = Some(Task { rx, ctl, manual });
                ctx.request_repaint_after(Duration::from_millis(50));
            }
        }
        self.live.flashes.retain(|_, ts| ts.elapsed() < FLASH);
        if !self.live.flashes.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(45))
        }
        if self
            .live
            .last_change
            .as_ref()
            .is_some_and(|(_, at)| at.elapsed() > Duration::from_secs(4))
        {
            self.live.last_change = None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_removal_collapses_only_its_own_events() {
        let mut q = Pending {
            deleting: vec![PathBuf::from("root/old")],
            ..Default::default()
        };
        let mut event = Event::new(EventKind::Remove(notify::event::RemoveKind::File));
        event.paths = (0..BATCH_LIMIT + 5)
            .map(|i| PathBuf::from(format!("root/old/{i}")))
            .collect();
        event.paths.push(PathBuf::from("root/old-project/keep"));
        q.event(Ok(event));
        assert!(!q.overflow);
        assert_eq!(
            q.paths,
            HashSet::from([PathBuf::from("root/old-project/keep")])
        );
        q.deleting.clear();
        q.event(Ok(
            Event::new(EventKind::Any).add_path(PathBuf::from("root/old/new"))
        ));
        assert!(q.paths.contains(std::path::Path::new("root/old/new")));
    }
    #[test]
    fn live_refresh_drops_missing_picks_and_preserves_surviving_paths() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        for name in ["a", "b", "c"] {
            std::fs::write(root.join(name), name).unwrap();
        }
        let tree = scan::scan(&root, &Default::default()).unwrap();
        let mut app = App {
            selected: tree.locate(&root.join("a")).unwrap(),
            extra: HashSet::from([
                tree.locate(&root.join("b")).unwrap(),
                tree.locate(&root.join("c")).unwrap(),
            ]),
            tree: Some(Arc::new(tree)),
            ..Default::default()
        };
        std::fs::rename(root.join("a"), root.join("replacement")).unwrap();
        app.install_update(
            Update::All(scan::scan(&root, &Default::default()).unwrap()),
            true,
        );
        let actual: HashSet<_> = app
            .selection_ids()
            .into_iter()
            .map(|i| app.tree.as_ref().unwrap().path(i))
            .collect();
        assert_eq!(actual, HashSet::from([root.join("b"), root.join("c")]));
    }
    #[test]
    fn real_notifications_update_selection_and_flash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let tree = scan::scan(&root, &Control::default()).unwrap();
        let monitor = Monitor::start(root.clone());
        let start = Instant::now();
        while !monitor.pending.lock().unwrap().ready {
            assert!(
                start.elapsed() < Duration::from_secs(6),
                "watcher startup timed out"
            );
            thread::sleep(Duration::from_millis(20));
        }
        let mut app = App {
            tree: Some(Arc::new(tree)),
            live: Live {
                monitor: Some(monitor),
                ..Default::default()
            },
            ..Default::default()
        };
        let f = root.join("new-file.txt");
        let ctx = Context::default();
        let drive = |app: &mut App, expected: u64| {
            let start = Instant::now();
            while app.tree.as_ref().unwrap().node(0).size != expected {
                assert!(
                    start.elapsed() < Duration::from_secs(6),
                    "event timeout {:?}",
                    app.live.issue
                );
                let _ = ctx.run(Default::default(), |ctx| app.live_tick(ctx));
                thread::sleep(Duration::from_millis(30));
            }
        };
        std::fs::write(&f, "hello").unwrap();
        drive(&mut app, 5);
        app.selected = app.tree.as_ref().unwrap().locate(&f).unwrap();
        assert!(app.live.flash(app.selected) > 0.);
        std::fs::write(&f, "new size").unwrap();
        drive(&mut app, 8);
        assert_eq!(app.tree.as_ref().unwrap().path(app.selected), f);
        std::fs::remove_file(&f).unwrap();
        drive(&mut app, 0);
        assert_eq!(app.selected, 0);
    }
}
