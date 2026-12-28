#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod batch;
#[cfg(windows)]
mod bin_review;
mod dialogs;
mod drives;
mod hidden;
mod live;
mod logo;
mod operations;
mod table;
mod theme;
mod treemap;
mod views;

use diskmiser::{
    actions,
    ai::{self, Provider},
    archive::Compression,
    scan::{self, Control, Hint, Id, Tree},
    worktree::{self, Review},
};
use eframe::egui::{Context, Event, Key, ViewportBuilder};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver},
    },
    thread,
    time::{Duration, Instant},
};

fn main() -> eframe::Result {
    let threads = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(12);
    let _ = rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global();
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1350., 850.])
            .with_min_inner_size([900., 620.])
            .with_icon(theme::app_icon()),
        ..Default::default()
    };
    eframe::run_native(
        "DiskMiser",
        options,
        Box::new(|cc| {
            theme::configure(&cc.egui_ctx);
            let mut app = App::default();
            if let Some(path) = std::env::args_os().nth(1) {
                app.start(path.into(), false)
            }
            Ok(Box::new(app))
        }),
    )
}

type Answer<T> = Result<T, String>;
fn background<T: Send + 'static>(
    f: impl FnOnce() -> Answer<T> + Send + 'static,
) -> Receiver<Answer<T>> {
    let (send, recv) = mpsc::channel();
    thread::spawn(move || {
        let _ = send.send(f());
    });
    recv
}
fn poll<T>(rx: &Receiver<Answer<T>>) -> Option<Answer<T>> {
    match rx.try_recv() {
        Ok(result) => Some(result),
        Err(mpsc::TryRecvError::Empty) => None,
        Err(mpsc::TryRecvError::Disconnected) => {
            Some(Err("Background operation stopped unexpectedly.".into()))
        }
    }
}
#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
enum View {
    #[default]
    Contents,
    Cleanup,
    Worktrees,
}
impl View {
    fn name(self) -> &'static str {
        match self {
            Self::Contents => "Contents",
            Self::Cleanup => "Cleanup",
            Self::Worktrees => "Worktrees",
        }
    }
}
struct ScanJob {
    monitor: Option<live::Monitor>,
    ctl: Arc<Control>,
    start: Instant,
    rx: Receiver<Answer<Tree>>,
    restore: Option<PathBuf>,
}
struct Filter {
    text: String,
    category: Hint,
    eligible: bool,
    oldest: bool,
    at: Instant,
    rx: Option<Receiver<Answer<Vec<Id>>>>,
    hits: Option<Vec<Id>>,
}
impl Default for Filter {
    fn default() -> Self {
        Self {
            text: String::new(),
            category: Hint::None,
            eligible: false,
            oldest: false,
            at: Instant::now(),
            rx: None,
            hits: None,
        }
    }
}
impl Filter {
    fn active(&self) -> bool {
        !self.text.trim().is_empty() || self.category != Hint::None || self.eligible || self.oldest
    }
    fn invalidate(&mut self) {
        self.rx = None;
        self.hits = None;
        self.at = Instant::now()
    }
}
#[derive(Default)]
struct GitChecks {
    done: HashMap<Id, Answer<Review>>,
    pending: VecDeque<Id>,
    running: Option<(Id, Receiver<Answer<Review>>)>,
    chosen: HashSet<Id>,
}
impl GitChecks {
    fn enqueue(&mut self, id: Id) {
        self.chosen.remove(&id);
        self.done.remove(&id);
        if self.running.as_ref().is_none_or(|r| r.0 != id) && !self.pending.contains(&id) {
            self.pending.push_back(id)
        }
    }
    fn busy(&self) -> bool {
        self.running.is_some() || !self.pending.is_empty()
    }
    fn ready(&self, id: Id) -> bool {
        self.done
            .get(&id)
            .is_some_and(|r| r.as_ref().is_ok_and(|v| v.blockers.is_empty()))
    }
}
enum Dialog {
    Batch(batch::Batch),
    #[cfg(windows)]
    Bin(Box<bin_review::Review>),
    Empty(Id),
    Archive(Id, Compression, dialogs::Originals),
    Permanent(Id, bool),
    Properties(Id),
    Trash(Id),
    Move(Id, PathBuf),
    Inspect(Id),
    Remove(Vec<Id>, bool),
    Ask,
    Skipped,
    Error(String),
}
#[derive(Default)]
struct Assistant {
    provider: Provider,
    dir: PathBuf,
    context: String,
    question: String,
    error: Option<String>,
}
#[derive(Default)]
struct App {
    hidden: hidden::Hidden,
    operations: operations::Operations,
    property_job: Option<Receiver<Answer<()>>>,
    drives: drives::Drives,
    live: live::Live,
    paused: bool,
    home: bool,
    input: String,
    tree: Option<Arc<Tree>>,
    job: Option<ScanJob>,
    message: String,
    folder: Id,
    selected: Id,
    extra: HashSet<Id>,
    cut_selection: Option<Id>,
    back: Vec<Id>,
    forward: Vec<Id>,
    view: View,
    table: bool,
    small_first: bool,
    focus_search: bool,
    filter: Filter,
    git: GitChecks,
    dialog: Option<Dialog>,
    assistant: Assistant,
}
impl App {
    fn start(&mut self, root: PathBuf, preserve: bool) {
        if self.job.is_some() {
            return;
        }
        if root.as_os_str().is_empty() {
            self.pick();
            return;
        }
        // A drive letter alone is commonly entered as "D:". Windows would
        // otherwise resolve that to the drive's working directory.
        #[cfg(windows)]
        let root = if matches!(root.as_os_str().as_encoded_bytes(),[drive,b':'] if drive.is_ascii_alphabetic())
        {
            let mut drive = root.into_os_string();
            drive.push(r"\");
            PathBuf::from(drive)
        } else {
            root
        };
        let restore = self
            .tree
            .as_ref()
            .filter(|_| preserve)
            .map(|t| t.path(self.folder));
        self.input = root.display().to_string();
        self.home = false;
        self.git = GitChecks::default();
        self.dialog = None;
        self.filter = Filter::default();
        let ctl = self.operations.scan_control();
        let c = ctl.clone();
        let monitor = (!self.paused).then(|| live::Monitor::start(root.clone()));
        let rx = background(move || scan::scan(&root, &c));
        self.job = Some(ScanJob {
            monitor,
            ctl,
            rx,
            start: Instant::now(),
            restore,
        });
    }
    fn pick(&mut self) {
        if let Some(p) = rfd::FileDialog::new()
            .set_title("Scan a folder or drive")
            .pick_folder()
        {
            self.start(p, false)
        }
    }
    fn refresh(&mut self) {
        if let Some(t) = &self.tree {
            self.start(t.root.clone(), true)
        }
    }
    fn navigate(&mut self, id: Id) {
        if self.folder != id {
            self.back.push(self.folder);
            self.forward.clear()
        }
        self.go(id);
    }
    fn go(&mut self, id: Id) {
        self.folder = id;
        self.extra.clear();
        self.selected = id;
        self.view = View::Contents;
        self.filter = Filter::default();
        self.table = false;
    }
    fn previous(&mut self) {
        if let Some(id) = self.back.pop() {
            self.forward.push(self.folder);
            self.go(id)
        }
    }
    fn next(&mut self) {
        if let Some(id) = self.forward.pop() {
            self.back.push(self.folder);
            self.go(id)
        }
    }
    fn select_result(&mut self, t: &Tree, id: Id) {
        self.extra.clear();
        let parent = t.node(id).parent;
        if self.folder != parent
            && id != self.folder
            && (self.view != View::Contents || !self.filter.text.is_empty())
        {
            self.back.push(self.folder);
            self.forward.clear();
            self.folder = parent;
        }
        self.selected = id;
    }
    fn set_view(&mut self, t: &Tree, view: View) {
        self.extra.clear();
        self.view = view;
        self.filter = Filter::default();
        self.table = view == View::Worktrees;
        self.small_first = false;
        if view != View::Contents
            && let Some(&id) = self.rows(t).first()
        {
            self.select_result(t, id)
        }
    }
    fn rows<'a>(&'a self, t: &'a Tree) -> &'a [Id] {
        if self.filter.active() {
            return self.filter.hits.as_deref().unwrap_or_default();
        }
        match self.view {
            View::Contents => self.hidden.children(t, self.folder),
            View::Cleanup => self.hidden.candidates(t),
            View::Worktrees => self.hidden.worktrees(t),
        }
    }
    fn result(&mut self, r: Answer<()>) {
        if let Err(e) = r {
            self.dialog = Some(Dialog::Error(e))
        }
    }
    fn request_trash(&mut self, t: &Tree, id: Id) {
        if !self.extra.is_empty() {
            self.batch_action(t, batch::Action::Trash);
            return;
        }
        #[cfg(windows)]
        if self.review_bin(t, &[id]) {
            return;
        }
        if t.node(id).hint == Hint::Worktree {
            self.inspect(id)
        } else if let Some(msg) = actions::blocked(t, id) {
            self.dialog = Some(Dialog::Error(msg.into()))
        } else {
            self.dialog = Some(Dialog::Trash(id))
        }
    }
    fn request_move(&mut self, t: &Tree, id: Id) {
        if let Some(msg) = actions::blocked(t, id) {
            self.dialog = Some(Dialog::Error(msg.into()));
            return;
        }
        if let Some(dest) = rfd::FileDialog::new()
            .set_title("Move to folder")
            .pick_folder()
        {
            self.dialog = Some(match dunce::canonicalize(dest) {
                Ok(path) => Dialog::Move(id, path),
                Err(e) => Dialog::Error(format!("Cannot access the destination. {e}")),
            })
        }
    }
    fn inspect(&mut self, id: Id) {
        if !self.git.done.contains_key(&id) && self.git.running.as_ref().is_none_or(|r| r.0 != id) {
            self.git.pending.retain(|i| *i != id);
            self.git.pending.push_front(id)
        }
        self.dialog = Some(Dialog::Inspect(id))
    }
    fn properties(&mut self, t: &Tree, id: Id) {
        #[cfg(windows)]
        {
            let p = t.path(id);
            self.property_job = Some(background(move || actions::properties(&p)));
        }
        #[cfg(not(windows))]
        {
            let _ = t;
            self.dialog = Some(Dialog::Properties(id));
        }
    }
    fn ask(&mut self, t: &Tree, id: Id) {
        let a = &mut self.assistant;
        (a.dir, a.context) =
            ai::context(t, id, self.git.done.get(&id).and_then(|v| v.as_ref().ok()));
        a.error = None;
        a.question.clear();
        self.dialog = Some(Dialog::Ask);
    }
    fn update_tasks(&mut self, ctx: &Context) {
        if let Some(job) = &self.job
            && let Some(r) = poll(&job.rx)
        {
            let job = self.job.take().unwrap();
            if let Some(previous) = &self.tree {
                self.input = previous.root.display().to_string();
            }
            if !job.ctl.cancelled() {
                match r {
                    Ok(t) => {
                        if job.restore.is_none() {
                            self.hidden = Default::default()
                        } else {
                            self.hidden.rebuild(&t)
                        }
                        self.live = live::Live::default();
                        self.live.monitor = job.monitor;
                        self.input = t.root.display().to_string();
                        let folder = job
                            .restore
                            .as_deref()
                            .and_then(|p| t.locate(p))
                            .filter(|id| t.node(*id).is_dir())
                            .unwrap_or(0);
                        if job.restore.is_none() {
                            self.view = View::Contents;
                            self.table = false;
                            self.message.clear()
                        }
                        self.back.clear();
                        self.forward.clear();
                        self.folder = folder;
                        self.selected = folder;
                        self.extra.clear();
                        if let Some(old) = self.tree.replace(Arc::new(t)) {
                            thread::spawn(move || drop(old));
                        }
                        if self.view != View::Contents
                            && let Some(&id) = self.rows(self.tree.as_ref().unwrap()).first()
                        {
                            self.selected = id;
                        }
                    }
                    Err(e) => self.dialog = Some(Dialog::Error(e)),
                }
            } else {
                self.message = "Scan canceled".into()
            }
        }
        self.poll_operations(ctx);
        if let Some(rx) = &self.property_job
            && let Some(r) = poll(rx)
        {
            self.property_job = None;
            if r.is_err() {
                self.dialog = Some(Dialog::Properties(self.selected))
            }
        }
        if let Some(t) = self.tree.clone()
            && self.job.is_none()
        {
            if let Some((id, rx)) = &self.git.running
                && let Some(r) = poll(rx)
            {
                self.git.done.insert(*id, r);
                self.git.running = None;
                if self.filter.eligible {
                    self.filter.invalidate()
                }
            }
            if self.git.running.is_none()
                && let Some(id) = self.git.pending.pop_front()
            {
                let p = t.path(id);
                self.git.running = Some((id, background(move || worktree::inspect(&p))));
            }
            let f = &mut self.filter;
            if let Some(rx) = &f.rx
                && let Some(r) = poll(rx)
            {
                f.rx = None;
                let mut hits = r.unwrap_or_default();
                if !f.oldest {
                    self.hidden.rank(&t, &mut hits);
                }
                f.hits = Some(hits);
            }
            if f.active()
                && f.hits.is_none()
                && f.rx.is_none()
                && (f.text.is_empty() || f.at.elapsed() > Duration::from_millis(230))
            {
                let q = f.text.trim().to_lowercase();
                let v = self.view;
                let hidden = self.hidden.paths.clone();
                let category = f.category;
                let oldest = f.oldest;
                let eligible = f.eligible.then(|| {
                    t.worktrees
                        .iter()
                        .copied()
                        .filter(|&id| id != 0 && self.git.ready(id) && !t.incomplete(id))
                        .collect::<HashSet<_>>()
                });
                f.rx = Some(background(move || {
                    let ids = match v {
                        View::Contents => {
                            let mut hits = t.search(&q);
                            if !hidden.is_empty() {
                                hits.retain(|id| !hidden::Hidden::contains(&hidden, &t.path(*id)))
                            }
                            return Ok(hits);
                        }
                        View::Cleanup => &t.candidates,
                        View::Worktrees => &t.worktrees,
                    };
                    let mut results: Vec<Id> = ids
                        .iter()
                        .copied()
                        .filter(|id| {
                            hidden.is_empty() || !hidden::Hidden::contains(&hidden, &t.path(*id))
                        })
                        .filter(|id| category == Hint::None || t.node(*id).hint == category)
                        .filter(|id| eligible.as_ref().is_none_or(|set| set.contains(id)))
                        .filter(|id| {
                            q.is_empty()
                                || t.node(*id)
                                    .name
                                    .to_string_lossy()
                                    .to_lowercase()
                                    .contains(&q)
                        })
                        .collect();
                    if oldest {
                        results.sort_by_key(|id| t.node(*id).modified)
                    }
                    Ok(results)
                }));
            }
        }
        if self.job.is_some()
            || self.git.busy()
            || self.property_job.is_some()
            || (self.filter.active() && self.filter.hits.is_none())
        {
            ctx.request_repaint_after(Duration::from_millis(75))
        }
    }
    fn shortcuts(&mut self, ctx: &Context, t: &Tree) {
        let pending = self.cut_selection.take();
        if self.dialog.is_some() || self.job.is_some() {
            return;
        }
        // Use modifiers from each key event. A complete key chord can land
        // in one frame, leaving the frame's final modifier state empty.
        let chord = |key| {
            ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    Event::Key {
                        key: k,
                        pressed: true,
                        modifiers,
                        repeat: false,
                        ..
                    } if *k == key => Some(*modifiers),
                    _ => None,
                })
            })
        };
        if chord(Key::F).is_some_and(|m| m.command) {
            self.focus_search = true
        }
        if ctx.wants_keyboard_input() || eframe::egui::Popup::is_any_open(ctx) {
            return;
        }
        // egui-winit on Windows converts Shift+Delete key-down to Cut.
        // Require the matching Delete key-up on the same selection. Ctrl+X
        // and a dedicated Cut key never count as deletion shortcuts.
        let mut shift_delete = false;
        if cfg!(windows) {
            self.cut_selection = pending;
            ctx.input(|i| {
                for event in &i.events {
                    match event {
                        Event::Cut => self.cut_selection = Some(self.selected),
                        Event::Key {
                            key: Key::Delete,
                            pressed: false,
                            ..
                        } => {
                            shift_delete |= self.cut_selection.take() == Some(self.selected);
                        }
                        Event::Key { .. }
                        | Event::WindowFocused(false)
                        | Event::PointerButton { .. } => self.cut_selection = None,
                        _ => {}
                    }
                }
            });
        }
        let key = |k| ctx.input(|i| i.key_pressed(k));
        if chord(Key::F5).is_some_and(|m| m.shift) {
            for id in self.selection_ids() {
                self.live.refresh(t.path(id));
            }
        } else if chord(Key::F5).is_some() {
            self.refresh()
        } else if key(Key::Backspace) {
            self.navigate(t.node(self.folder).parent)
        } else if chord(Key::H).is_some_and(|m| m.is_none()) {
            self.hide(t, self.selected)
        } else if chord(Key::Enter).is_some_and(|m| m.alt) {
            self.properties(t, self.selected)
        } else if shift_delete || chord(Key::Delete).is_some_and(|m| m.shift) {
            #[cfg(windows)]
            if self.review_bin(t, &self.selection_ids()) {
                return;
            }
            if !self.extra.is_empty() {
                self.batch_action(t, batch::Action::Permanent);
            } else if let Some(reason) = actions::blocked(t, self.selected) {
                self.dialog = Some(Dialog::Error(reason.into()))
            } else {
                self.dialog = Some(Dialog::Permanent(self.selected, false))
            }
        } else if chord(Key::Delete).is_some_and(|m| m.is_none()) {
            self.request_trash(t, self.selected)
        } else if key(Key::Enter) && t.node(self.selected).is_dir() {
            self.navigate(self.selected)
        } else if key(Key::Escape) {
            if self.extra.is_empty() {
                self.filter = Filter::default();
            }
            self.clear_selection()
        } else if chord(Key::ArrowLeft).is_some_and(|m| m.alt)
            || history_click(ctx, eframe::egui::PointerButton::Middle)
            || history_click(ctx, eframe::egui::PointerButton::Extra1)
        {
            self.previous()
        } else if chord(Key::ArrowRight).is_some_and(|m| m.alt)
            || history_click(ctx, eframe::egui::PointerButton::Extra2)
        {
            self.next()
        }
    }
}

fn history_click(ctx: &Context, button: eframe::egui::PointerButton) -> bool {
    // Keep clicks inside floating windows (e.g. Operations) local to them.
    let pos = ctx.input(|i| {
        i.pointer
            .button_clicked(button)
            .then(|| i.pointer.interact_pos())
            .flatten()
    });
    pos.is_some_and(|pos| {
        ctx.layer_id_at(pos)
            .is_none_or(|layer| layer.order == eframe::egui::Order::Background)
    })
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.update_tasks(ctx);
        self.live_tick(ctx);
        if !self.home
            && let Some(t) = self.tree.clone()
        {
            self.shortcuts(ctx, &t)
        }
        self.toolbar(ctx);
        if self.job.is_some() {
            self.scanning(ctx)
        } else if !self.home
            && let Some(t) = self.tree.clone()
        {
            self.explorer(ctx, &t)
        } else {
            self.welcome(ctx)
        }
        self.operations.show(ctx);
        self.dialogs(ctx);
        if self.live.manual_pending() && self.job.is_none() && self.dialog.is_none() {
            ctx.request_repaint_after(Duration::from_millis(60))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, RawInput};

    #[test]
    fn mouse_history_respects_dialogs_and_moves_one_step_per_click() {
        use eframe::egui::{PointerButton, pos2};
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("first/deeper")).unwrap();
        let tree = scan::scan(dir.path(), &Control::default()).unwrap();
        let first = tree.children(0)[0];
        let deeper = tree.children(first)[0];
        let ctx = Context::default();
        let mut app = App::default();
        app.navigate(first);
        app.navigate(deeper);
        let click = |app: &mut App, button| {
            let pos = pos2(60., 90.);
            for pressed in [true, false] {
                let input = RawInput {
                    events: vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button,
                            pressed,
                            modifiers: Modifiers::NONE,
                        },
                    ],
                    ..Default::default()
                };
                let _ = ctx.run(input, |ctx| {
                    app.shortcuts(ctx, &tree);
                    eframe::egui::CentralPanel::default().show(ctx, |_| {});
                });
            }
        };
        app.dialog = Some(Dialog::Skipped);
        click(&mut app, PointerButton::Middle);
        assert_eq!(app.folder, deeper);
        app.dialog = None;
        click(&mut app, PointerButton::Middle);
        assert_eq!(app.folder, first);
        click(&mut app, PointerButton::Extra1);
        assert_eq!(app.folder, 0);
        click(&mut app, PointerButton::Middle);
        assert_eq!(app.folder, 0);
        click(&mut app, PointerButton::Extra2);
        assert_eq!(app.folder, first);
    }

    #[cfg(windows)]
    #[test]
    fn windows_cut_requires_a_matching_delete_release() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("example.txt"), "test").unwrap();
        let tree = scan::scan(dir.path(), &Control::default()).unwrap();
        let id = tree.children(0)[0];
        let ctx = Context::default();
        let mut app = App {
            selected: id,
            ..Default::default()
        };
        let release = |key| Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::default(),
        };
        let frame = |app: &mut App, events| {
            let _ = ctx.run(
                RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| app.shortcuts(ctx, &tree),
            );
        };
        frame(&mut app, vec![Event::Cut, release(Key::X)]);
        frame(&mut app, vec![release(Key::Delete)]);
        assert!(app.dialog.is_none());
        frame(&mut app, vec![Event::Cut]);
        assert!(app.dialog.is_none());
        frame(&mut app, vec![release(Key::Delete)]);
        assert!(matches!(app.dialog, Some(Dialog::Permanent(i, false)) if i == id));
        assert_eq!(app.operations.active(), 0);
    }

    #[test]
    fn delete_shortcuts_require_distinct_confirmations() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("example.txt");
        std::fs::write(&path, "test content").unwrap();
        let tree = scan::scan(dir.path(), &Control::default()).unwrap();
        let id = tree.children(0)[0];
        for shift in [false, true] {
            let ctx = Context::default();
            let mut app = App {
                selected: id,
                ..Default::default()
            };
            let modifiers = Modifiers {
                shift,
                ..Default::default()
            };
            let input = RawInput {
                events: vec![Event::Key {
                    key: Key::Delete,
                    physical_key: Some(Key::Delete),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| app.shortcuts(ctx, &tree));
            if shift {
                assert!(matches!(app.dialog, Some(Dialog::Permanent(i, false)) if i == id));
            } else {
                assert!(matches!(app.dialog, Some(Dialog::Trash(i)) if i == id));
            }
            assert_eq!(app.operations.active(), 0);
            assert!(path.is_file());
        }
    }
}
