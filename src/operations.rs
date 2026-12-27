//! Background operations outlive the current view and scan. All reservations
//! and completion notifications use paths, never IDs into a mutable scan.
use super::*;
use diskmiser::archive::{self, Progress, Stage};
use std::{path::Path, sync::atomic::Ordering::Relaxed};

#[cfg(test)]
mod tests;
mod window;

const MAX_RUNNING: usize = 3;
const MAX_ARCHIVES: usize = 2;
const HISTORY: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Zip {
        recycle: bool,
    },
    Move,
    Trash,
    Permanent,
    Empty,
    #[cfg(windows)]
    Purge,
    Worktrees,
}
impl Kind {
    fn changes_bin(self) -> bool {
        #[cfg(windows)]
        if self == Self::Purge {
            return true;
        }
        self == Self::Empty
    }
    fn recycles(self) -> bool {
        matches!(self, Self::Trash | Self::Zip { recycle: true })
    }
}

type Work = Box<dyn FnOnce() -> Answer<String> + Send>;
enum State {
    Preparing(Receiver<Answer<Work>>),
    Queued(Work),
    Running(Receiver<Answer<String>>),
    Finished(Answer<String>),
    Canceled(String),
}

struct Operation {
    number: u64,
    kind: Kind,
    source: PathBuf,
    locks: Vec<PathBuf>,
    changes: Vec<PathBuf>,
    state: State,
    archive: Option<Arc<Progress>>,
    deletion: Option<Arc<actions::DeleteProgress>>,
    started: Instant,
    duration: Duration,
}

fn key(path: &Path) -> PathBuf {
    #[cfg(any(windows, target_os = "macos"))]
    {
        PathBuf::from(dunce::simplified(path).to_string_lossy().to_lowercase())
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        path.to_owned()
    }
}
fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

impl Operation {
    fn active(&self) -> bool {
        !matches!(self.state, State::Finished(_) | State::Canceled(_))
    }
    fn failed(&self) -> bool {
        matches!(self.state, State::Finished(Err(_)))
    }
    fn running(&self) -> bool {
        matches!(self.state, State::Running(_))
    }
    fn conflicts(&self, kind: Kind, paths: &[PathBuf]) -> bool {
        if !self.active() {
            return false;
        }
        // A bin cleanup must not race another operation recycling into the same bin.
        if ((kind.changes_bin() && self.kind.recycles())
            || (self.kind.changes_bin() && kind.recycles()))
            && self.locks[0].components().next() == paths[0].components().next()
        {
            return true;
        }
        if let Some(p) = &self.archive
            && let Some(temp) = p.temp_path.lock().unwrap().as_deref()
            && paths.iter().any(|b| overlap(&key(temp), b))
        {
            return true;
        }
        self.locks
            .iter()
            .any(|a| paths.iter().any(|b| overlap(a, b)))
    }
    fn can_cancel(&self) -> bool {
        match &self.state {
            State::Preparing(_) | State::Queued(_) => true,
            State::Running(_) => self.archive.as_ref().is_some_and(|p| {
                !p.cancel.load(Relaxed) && *p.phase.lock().unwrap() != Stage::Recycling
            }),
            _ => false,
        }
    }
    fn cancel(&mut self) {
        if !self.can_cancel() {
            return;
        }
        if let Some(p) = &self.archive {
            p.cancel.store(true, Relaxed);
        }
        if !self.running() {
            let old = std::mem::replace(
                &mut self.state,
                State::Canceled("Canceled before starting.".into()),
            );
            // A queued snapshot may hold millions of file names.
            thread::spawn(move || drop(old));
            self.duration = self.started.elapsed();
        }
    }
    fn finish(&mut self, result: Answer<String>) {
        self.duration = self.started.elapsed();
        self.state = match result {
            Err(s)
                if self
                    .archive
                    .as_ref()
                    .is_some_and(|p| p.cancel.load(Relaxed))
                    && s.contains("Archive canceled") =>
            {
                State::Canceled(s)
            }
            other => State::Finished(other),
        };
        self.locks.clear();
    }
}

#[derive(Default)]
pub(super) struct Operations {
    jobs: Vec<Operation>,
    next: u64,
    visible: bool,
    close_pending: bool,
    scroll_to_latest: bool,
    refresh: HashSet<PathBuf>,
}

impl Operations {
    pub fn active(&self) -> usize {
        self.jobs.iter().filter(|j| j.active()).count()
    }

    // Reserve before capturing a snapshot. Conflicting destructive actions
    // never run automatically after the conflicting operation has finished.
    fn submit(
        &mut self,
        kind: Kind,
        source: PathBuf,
        changes: Vec<PathBuf>,
        extra_locks: Vec<PathBuf>,
        prepare: impl FnOnce(Option<Arc<Progress>>) -> Answer<Work> + Send + 'static,
    ) -> &mut Operation {
        let locks = std::iter::once(source.as_path())
            .chain(changes.iter().chain(&extra_locks).map(PathBuf::as_path))
            .map(key)
            .collect::<Vec<_>>();
        let archive = matches!(kind, Kind::Zip { .. }).then(|| Arc::new(Progress::default()));
        let state = if let Some(other) = self.jobs.iter().find(|job| job.conflicts(kind, &locks)) {
            State::Finished(Err(format!(
                "Not started. Operation #{} is using this selection or destination. Review it again when that operation finishes.",
                other.number
            )))
        } else {
            let progress = archive.clone();
            // A multi-selection can submit many jobs in one frame. Keep
            // snapshot preparation bounded as well as the actual file I/O.
            let (tx, rx) = mpsc::channel();
            rayon::spawn_fifo(move || {
                let _ = tx.send(prepare(progress));
            });
            State::Preparing(rx)
        };
        self.next += 1;
        self.jobs.push(Operation {
            number: self.next,
            kind,
            source,
            locks,
            changes,
            state,
            archive,
            deletion: None,
            started: Instant::now(),
            duration: Duration::ZERO,
        });
        self.visible = true;
        self.scroll_to_latest = true;
        self.close_pending = false;
        self.jobs.last_mut().unwrap()
    }

    fn selection(
        &mut self,
        tree: Arc<Tree>,
        id: Id,
        kind: Kind,
        changes: Vec<PathBuf>,
        action: impl FnOnce(&Tree, Id, Option<Arc<Progress>>) -> Answer<String> + Send + 'static,
    ) -> &mut Operation {
        self.submit(kind, tree.path(id), changes, vec![], move |progress| {
            // Release the shared scan before waiting for a slot or doing I/O.
            // A live update can now reuse the original node ID safely.
            let snapshot = tree.selection(id)?;
            drop(tree);
            Ok(Box::new(move || action(&snapshot, 1, progress)))
        })
    }

    pub fn archive(
        &mut self,
        tree: Arc<Tree>,
        id: Id,
        mode: Compression,
        recycle: bool,
        destination: PathBuf,
    ) {
        self.selection(
            tree,
            id,
            Kind::Zip { recycle },
            vec![destination],
            move |t, id, p| {
                archive::create_in_mode(t, id, recycle, mode, &p.expect("ZIP has progress"))
            },
        );
    }
    pub fn trash(&mut self, tree: Arc<Tree>, id: Id) {
        self.delete(tree, id, Kind::Trash);
    }
    pub fn permanent(&mut self, tree: Arc<Tree>, id: Id) {
        self.delete(tree, id, Kind::Permanent);
    }
    fn delete(&mut self, tree: Arc<Tree>, id: Id, kind: Kind) {
        let path = tree.path(id);
        let progress = Arc::new(actions::DeleteProgress::new(&tree, id));
        let worker = progress.clone();
        let job = self.selection(tree, id, kind, vec![path], move |t, id, _| {
            if kind == Kind::Trash {
                actions::recycle_with_progress(t, id, &worker)?;
                Ok("Moved to the system trash.".into())
            } else {
                if let Err(error) = actions::permanent_with_progress(t, id, &worker) {
                    let (stage, done, total) = worker.snapshot();
                    return Err(if stage == actions::DeleteStage::Deleting {
                        format!("Deleted {done} of {total} items. {error}")
                    } else {
                        error
                    });
                }
                let (_, done, _) = worker.snapshot();
                Ok(if done == 1 {
                    "Item permanently deleted.".into()
                } else {
                    format!("{done} items permanently deleted.")
                })
            }
        });
        job.deletion = Some(progress);
    }
    pub fn move_to(&mut self, tree: Arc<Tree>, id: Id, dest: PathBuf) {
        let paths = vec![tree.path(id), dest.join(&*tree.node(id).name)];
        self.selection(tree, id, Kind::Move, paths, move |t, id, _| {
            if dunce::canonicalize(&dest).ok().as_ref() != Some(&dest) {
                return Err("The destination changed. Choose it again.".into());
            }
            actions::move_to(t, id, &dest)?;
            Ok(format!("Moved to {}", dest.display()))
        });
    }
    #[cfg(windows)]
    pub fn purge(&mut self, path: PathBuf, items: Vec<trash::TrashItem>) {
        // Lock the bin against whole-bin and overlapping operations. Refresh
        // the user directory listings to pick up the removed payloads and metadata.
        // Retain the scan's casing for $Recycle.Bin. Shell parsing paths
        // can differ in case, and the scan index compares names exactly.
        let changes = items
            .iter()
            .filter_map(|item| {
                let id = Path::new(&item.id);
                Some(path.join(id.parent()?.file_name()?).join(id.file_name()?))
            })
            .collect();
        self.submit(Kind::Purge, path.clone(), changes, vec![], move |_| {
            Ok(Box::new(move || diskmiser::bin::purge(&path, &items)))
        });
    }
    pub fn empty(&mut self, path: PathBuf, drive: PathBuf) {
        self.submit(
            Kind::Empty,
            path.clone(),
            vec![path.clone()],
            vec![],
            move |_| {
                Ok(Box::new(move || {
                    actions::empty_bin(&path)?;
                    Ok(format!("Emptied Recycle Bin on {}", drive.display()))
                }))
            },
        );
    }
    pub fn remove_worktrees(&mut self, jobs: Vec<(PathBuf, Review)>) {
        let paths = jobs.iter().map(|(p, _)| p.clone()).collect();
        let git = jobs
            .iter()
            .map(|(_, review)| review.main.join(".git"))
            .collect();
        self.submit(Kind::Worktrees, jobs[0].0.clone(), paths, git, move |_| {
            Ok(Box::new(move || {
                let n = jobs.len();
                for (i, (path, review)) in jobs.into_iter().enumerate() {
                    if let Err(e) = worktree::remove(&path, &review) {
                        return Err(format!(
                            "Removed {i} of {n}. Stopped at {}. {e}",
                            path.display()
                        ));
                    }
                }
                Ok(format!("Removed {n} Git worktree(s). Branches were kept."))
            }))
        });
    }

    pub(super) fn scan_control(&self) -> Arc<Control> {
        Arc::new(Control {
            temporary_files: self
                .jobs
                .iter()
                .filter(|job| job.active())
                .filter_map(|job| job.archive.as_ref().map(|p| p.temp_path.clone()))
                .collect(),
            ..Control::default()
        })
    }

    fn tick(&mut self) {
        for job in &mut self.jobs {
            match &job.state {
                State::Preparing(rx) => match poll(rx) {
                    Some(Ok(work)) => job.state = State::Queued(work),
                    Some(Err(e)) => job.finish(Err(e)),
                    None => {}
                },
                State::Running(rx) => {
                    if let Some(result) = poll(rx) {
                        // Failed operations can also change files, e.g. a partial Git batch.
                        self.refresh.extend(std::mem::take(&mut job.changes));
                        job.finish(result);
                    }
                }
                _ => {}
            }
        }
        let mut active = self.jobs.iter().filter(|j| j.running()).count();
        let mut archives = self
            .jobs
            .iter()
            .filter(|j| j.running() && j.archive.is_some())
            .count();
        for job in &mut self.jobs {
            if active >= MAX_RUNNING {
                break;
            }
            if !matches!(job.state, State::Queued(_))
                || (job.archive.is_some() && archives >= MAX_ARCHIVES)
            {
                continue;
            }
            let (tx, rx) = mpsc::channel();
            let State::Queued(work) = std::mem::replace(&mut job.state, State::Running(rx)) else {
                unreachable!()
            };
            job.started = Instant::now();
            thread::spawn(move || {
                let _ = tx.send(work());
            });
            active += 1;
            archives += usize::from(job.archive.is_some());
        }
        let mut excess = self
            .jobs
            .iter()
            .filter(|j| !j.active())
            .count()
            .saturating_sub(HISTORY);
        self.jobs.retain(|job| {
            if !job.active() && excess > 0 {
                excess -= 1;
                false
            } else {
                true
            }
        });
    }
}

impl App {
    pub(super) fn poll_operations(&mut self, ctx: &Context) {
        self.operations.tick();
        let deleting = self
            .operations
            .jobs
            .iter()
            .filter(|job| job.kind == Kind::Permanent && job.running())
            .map(|job| job.source.as_path())
            .collect::<Vec<_>>();
        if let Some(monitor) = &self.live.monitor {
            monitor.deleting(&deleting);
        }
        if let Some(monitor) = self.job.as_ref().and_then(|j| j.monitor.as_ref()) {
            monitor.deleting(&deleting);
        }
        if self.job.is_none()
            && let Some(t) = &self.tree
        {
            for path in self.operations.refresh.drain() {
                if path.starts_with(&t.root) {
                    self.live.refresh(path);
                } else if t.root.starts_with(&path) {
                    self.live.refresh(t.root.clone());
                }
            }
        }
        if self.operations.active() > 0 {
            ctx.request_repaint_after(Duration::from_millis(85));
            if ctx.input(|i| i.viewport().close_requested()) {
                use eframe::egui::ViewportCommand;
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.operations.visible = true;
                self.operations.close_pending = true;
            }
        } else if self.operations.close_pending {
            self.operations.close_pending = false;
            ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Close);
        }
    }
}
