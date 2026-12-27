use super::*;
use diskmiser::scan::{Id, bytes};
use eframe::egui::*;
use egui_phosphor::regular as icon;
use theme::*;

// Compute Git eligibility once on opening the modal. The worker checks the
// snapshot again and compares it to a fresh scan before calling the OS.
#[derive(Default)]
pub(super) struct Originals {
    blocked: Option<String>,
    git: bool,
    pub recycle: bool,
}
impl Originals {
    pub fn new(t: &Tree, ids: &[Id]) -> Self {
        let blocked = ids.iter().find_map(|&id| {
            actions::archive_recycle_blocked(t, id).map(|reason| {
                if ids.len() == 1 {
                    format!("The original will be kept. {reason}")
                } else {
                    format!(
                        "All originals will be kept. {} — {reason}",
                        t.path(id).display()
                    )
                }
            })
        });
        Self {
            blocked,
            git: ids.iter().any(|&id| t.has_git(id)),
            recycle: false,
        }
    }
    pub fn show(&mut self, ui: &mut Ui, multiple: bool) {
        if let Some(reason) = &self.blocked {
            self.recycle = false;
            ui.label(RichText::new(reason).color(AMBER));
            return;
        }
        if self.git {
            ui.label(RichText::new("Includes Git history. Before moving the original to trash, check that no other checkout depends on it.").color(AMBER));
        }
        ui.checkbox(
            &mut self.recycle,
            if multiple {
                "Move each original to trash after its ZIP verifies"
            } else {
                "Move original to trash after successful verification"
            },
        );
        if self.recycle {
            ui.label(RichText::new("ZIP omits permissions, alternate streams and extended attributes. Empty the trash separately to release storage.").color(AMBER));
        }
    }
}

fn modal(name: &'static str) -> Modal {
    let id = eframe::egui::Id::new(name);
    Modal::new(id)
        .area(Modal::default_area(id).default_size(vec2(576., 730.)))
        .frame(Frame::new().fill(PAPER).corner_radius(14).inner_margin(22))
}
pub(super) fn danger(ui: &mut Ui, text: &str) -> bool {
    ui.add(
        Button::new(title(text, 14.).color(PAPER))
            .fill(RED)
            .min_size(vec2(0., 34.)),
    )
    .clicked()
}
fn location(ui: &mut Ui, t: &Tree, id: Id) {
    ui.label(title(t.node(id).name.to_string_lossy(), 17.));
    ui.label(note(t.path(id).display().to_string()));
    let n = t.node(id);
    let (files, dirs) = t.counts(id);
    if n.is_dir() {
        let file_label = if files == 1 { "file" } else { "files" };
        let dir_label = if dirs == 1 { "folder" } else { "folders" };
        ui.label(format!(
            "{}   •   {files} {file_label}   •   {dirs} {dir_label}",
            bytes(n.size)
        ));
    } else {
        ui.label(format!(
            "{}   •   Modified {}",
            bytes(n.size),
            scan::date(n.modified)
        ));
    }
}
impl App {
    pub(super) fn dialogs(&mut self, ctx: &Context) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let tree = self.tree.clone();
        let mut close = false;
        let h = ctx.content_rect().height();
        let kind = match &dialog {
            #[cfg(windows)]
            Dialog::Bin(_) => "bin-review",
            Dialog::Batch(_) => "batch",
            Dialog::Move(..) => "move",
            Dialog::Properties(_) => "properties",
            Dialog::Empty(_) => "empty",
            Dialog::Permanent(..) => "permanent",
            Dialog::Archive(..) => "archive",
            Dialog::Trash(_) => "trash",
            Dialog::Skipped => "details",
            Dialog::Error(_) => "error",
            Dialog::Ask => "ask",
            Dialog::Remove(..) => "remove",
            Dialog::Inspect(_) => "git",
        };
        let response = modal(kind).show(ctx, |ui| {
            let width = 530.;
            #[cfg(windows)]
            let width = if matches!(dialog, Dialog::Bin(_)) {
                (ctx.content_rect().width() - 72.).clamp(450., 750.)
            } else { width };
            ui.set_width(width);
            // The previous frame might only contain a spinner. Allow the
            // scroll area to expand when a Git check or AI answer arrives.
            ui.set_max_height(h - 82.);
            let caption = match &dialog {
                #[cfg(windows)]
                Dialog::Bin(review) => review.title(),
                Dialog::Batch(b) => b.caption(),
                Dialog::Trash(_) => "Move to trash?",
                Dialog::Move(..) => "Move this item?",
                Dialog::Inspect(_) => "Git worktree review",
                Dialog::Remove(..) => "Remove worktrees permanently?",
                Dialog::Ask => "Open an AI terminal",
                Dialog::Properties(_) => "Properties",
                Dialog::Empty(_) => "Empty Recycle Bin?",
                Dialog::Permanent(..) => "Permanently delete this item?",
                Dialog::Archive(..) => "Compress to ZIP",
                Dialog::Skipped => "Scan details",
                Dialog::Error(_) => "Couldn’t complete that action",
            };
            ui.horizontal(|ui| {
                ui.label(title(caption, 21.));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if tool(ui, icon::X, "Close", true).clicked() {
                        close = true
                    }
                });
            });
            ui.separator();
            #[cfg(windows)]
            if let Dialog::Bin(review) = &mut dialog {
                close |= review.show(ui, self, h);
                return;
            }
            ScrollArea::vertical().max_height((h - 152.).max(210.)).auto_shrink([false, true]).show(ui, |ui| {
                if let Dialog::Error(s) = &dialog {
                    ui.label(s);
                    if primary(ui, "Close").clicked() {
                        close = true
                    }
                    return;
                }
                let Some(t) = tree else {
                    close = true;
                    return;
                };
                let includes_hidden = match &dialog {
                    Dialog::Trash(id) | Dialog::Move(id, _) | Dialog::Permanent(id, _) | Dialog::Archive(id, ..) => self.hidden.includes_hidden(*id),
                    Dialog::Batch(b) => b.ids.iter().any(|id| self.hidden.includes_hidden(*id)),
                    Dialog::Remove(ids, _) => ids.iter().any(|id| self.hidden.includes_hidden(*id)),
                    _ => false,
                };
                if includes_hidden {
                    ui.label(RichText::new("This action includes items hidden from the map. Show hidden items to review them first.").color(AMBER));
                }
                match &mut dialog {
                    #[cfg(windows)]
                    Dialog::Bin(_) => unreachable!("bin review has its own scroll area"),
                    Dialog::Batch(b) => {close |= self.batch_dialog(ui, t, b);}
                    Dialog::Properties(id) => {
                        location(ui, &t, *id);
                        ui.label(format!("{} bytes", t.node(*id).size));
                        if t.node(*id).is_dir() {
                            ui.label(format!("Modified {}", scan::date(t.node(*id).modified)));
                        }
                        if let Ok(meta) = std::fs::symlink_metadata(t.path(*id)) {
                            ui.label(if meta.permissions().readonly() { "Read-only" } else { "Read and write attributes" });
                        }
                    }
                    Dialog::Archive(id, mode, originals) => {
                        let id = *id;
                        location(ui, &t, id);
                        ui.add_space(6.);
                        let dest = match diskmiser::archive::destination(&t.path(id)) {
                            Ok(p) => p,
                            Err(e) => {
                                ui.label(e);
                                return;
                            }
                        };
                        ui.label(title("Save beside the original", 15.));
                        ui.label(dest.display().to_string());
                        if dest.try_exists().unwrap_or(true) {
                            ui.label(RichText::new("The archive already exists or is inaccessible. Move it or rename it before retrying.").color(RED));
                            return;
                        }
                        ui.add_space(5.);
                        ui.horizontal(|ui| {
                            ui.selectable_value(mode, Compression::Fast, title("Fast ZIP", 14.));
                            ui.selectable_value(mode, Compression::CompressAll, title("Compress all files", 14.));
                        });
                        ui.label(note(match mode {
                            Compression::Fast => "Copies existing ZIPs and common compressed formats into the archive as-is. Compresses PDFs and other files in parallel when possible.",
                            Compression::CompressAll => "Tries to compress every file, including existing archives and media. This can take longer with little extra space saved.",
                        }));
                        ui.label(note("Both modes verify every file against the original. Keep enough space for the new ZIP."));
                        ui.add_space(4.);
                        originals.show(ui, false);
                        ui.horizontal(|ui| {
                            if btn(ui, "Cancel").clicked() {
                                close = true
                            }
                            if primary(ui, if originals.recycle { "Compress and trash original" } else { "Create ZIP" }).clicked() {
                                self.operations.archive(t, id, *mode, originals.recycle, dest);
                                close = true;
                            }
                        });
                    }
                    Dialog::Empty(id) => {
                        let path = t.path(*id);
                        let Some(drive) = actions::bin_root(&path) else {
                            close = true;
                            return;
                        };
                        ui.label(title(format!("Recycle Bin on {}", drive.display()), 17.));
                        ui.label(RichText::new("Windows will permanently delete your recycled items on this drive. You cannot undo this.").color(RED));
                        ui.horizontal(|ui| {
                            if btn(ui, "Cancel").clicked() {
                                close = true
                            }
                            if danger(ui, "Empty Recycle Bin") {
                                self.operations.empty(path, drive);
                                close = true;
                            }
                        });
                    }
                    Dialog::Permanent(id, confirm) => {
                        let id = *id;
                        location(ui, &t, id);
                        ui.label(RichText::new("This will permanently delete the selection and all its contents. It bypasses the trash and cannot be undone.").color(RED));
                        ui.checkbox(confirm, "I understand that these files cannot be restored from the trash.");
                        ui.horizontal(|ui| {
                            if btn(ui, "Cancel").clicked() {
                                close = true
                            }
                            ui.add_enabled_ui(*confirm, |ui| {
                                if danger(ui, "Permanently delete") {
                                    self.operations.permanent(t, id);
                                    close = true;
                                }
                            });
                        });
                    }
                    Dialog::Trash(id) => {
                        let id = *id;
                        location(ui, &t, id);
                        ui.add_space(6.);
                        ui.label("This sends the selection and everything inside it to the system trash. Space may stay in use until you empty it.");
                        ui.horizontal(|ui| {
                            if btn(ui, "Cancel").clicked() {
                                close = true
                            }
                            if danger(ui, "Move to trash") {
                                self.operations.trash(t, id);
                                close = true
                            }
                        });
                    }
                    Dialog::Move(id, dest) => {
                        let id = *id;
                        location(ui, &t, id);
                        ui.add_space(6.);
                        ui.label(title("Destination", 15.));
                        ui.label(dest.join(&*t.node(id).name).display().to_string());
                        ui.label(note("Existing files will never be overwritten. Choose a folder on the same drive."));
                        ui.horizontal(|ui| {
                            if btn(ui, "Cancel").clicked() {
                                close = true
                            }
                            if primary(ui, "Move item").clicked() {
                                self.operations.move_to(t, id, dest.clone());
                                close = true
                            }
                        });
                    }
                    Dialog::Inspect(id) => {
                        let id = *id;
                        location(ui, &t, id);
                        ui.add_space(5.);
                        if let Some(review) = self.git.done.get(&id) {
                            match review {
                                Ok(r) => {
                                    ui.label(title(format!("{}  {}   •   {}", icon::GIT_BRANCH, r.branch, &r.head[..10]), 15.));
                                    ui.label(note(format!("Main checkout   {}", r.main.display())));
                                    ui.label(&r.summary);
                                    for b in &r.blockers {
                                        ui.label(RichText::new(b).color(RED));
                                    }
                                    if !r.ignored.is_empty() {
                                        ui.label(RichText::new(format!("Removal also erases these ignored folders and their contents\n{}", r.ignored.join("\n"))).color(AMBER));
                                    }
                                    if id == 0 {
                                        ui.label("The scan root is protected. Scan the parent folder to review removal.");
                                    } else if t.incomplete(id) {
                                        ui.label("Some files could not be checked. Removal is disabled.");
                                    } else if r.blockers.is_empty() {
                                        ui.label(note("Check whether another task is using this checkout. Git status cannot tell you if an agent still needs it."));
                                        if warning(ui, "Review removal…").clicked() {
                                            self.dialog = Some(Dialog::Remove(vec![id], false))
                                        }
                                    }
                                }
                                Err(e) => {
                                    ui.label(RichText::new(e).color(RED));
                                }
                            }
                            ui.horizontal(|ui| {
                                if btn(ui, "Check again").clicked() {
                                    self.git.enqueue(id)
                                }
                                if btn(ui, format!("{}  Ask AI", icon::SPARKLE)).clicked() {
                                    self.ask(&t, id)
                                }
                            });
                        } else {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Checking registration, locks, local changes and merge history…");
                            });
                        }
                    }
                    Dialog::Remove(ids, ack) => {
                        ui.label(RichText::new("Git will permanently remove these checkouts, including all contents of the ignored folders listed below. This bypasses the trash. Branches are kept.").color(RED));
                        ui.label(note("Close active tools and confirm no agent still needs these paths. Each checkout is checked again before removal."));
                        let mut jobs = Vec::new();
                        for &id in ids.iter() {
                            ui.separator();
                            location(ui, &t, id);
                            if let Some(Ok(r)) = self.git.done.get(&id)
                                && r.blockers.is_empty()
                                && id != 0
                                && !t.incomplete(id)
                            {
                                ui.label(format!("{}   •   {}", r.branch, r.summary));
                                for dir in &r.ignored {
                                    ui.label(RichText::new(format!("Ignored folder   {dir}")).color(AMBER));
                                }
                                jobs.push((t.path(id), r.clone()));
                            }
                        }
                        ui.separator();
                        ui.checkbox(ack, "I reviewed these paths and any ignored contents. Permanently remove them.");
                        ui.horizontal(|ui| {
                            if btn(ui, "Cancel").clicked() {
                                close = true
                            }
                            ui.add_enabled_ui(*ack && jobs.len() == ids.len() && !jobs.is_empty(), |ui| {
                                if danger(ui, &format!("Remove {} permanently", jobs.len())) {
                                    self.git.pending.clear();
                                    self.operations.remove_worktrees(jobs);
                                    close = true
                                }
                            });
                        });
                    }
                    Dialog::Skipped => {
                        ui.label(format!("{} links, special files or reparse points skipped.", t.links));
                        ui.label(format!("{} inaccessible items. Up to 24 examples are shown.", t.skipped));
                        for msg in &t.errors {
                            ui.label(note(msg));
                        }
                        ui.label(note("The map uses logical lengths. Sparse files, compression and shared hard links can change the space actually freed."));
                    }
                    Dialog::Ask => {
                        if self.assistant.show(ui) {
                            close = true
                        }
                    }
                    Dialog::Error(_) => {}
                }
            });
        });
        if close {
            ctx.request_repaint();
        }
        let closed = close || response.should_close();
        if self.dialog.is_none() && !closed {
            self.dialog = Some(dialog)
        }
    }
}
impl Assistant {
    fn show(&mut self, ui: &mut Ui) -> bool {
        ui.horizontal(|ui| {
            for tool in [Provider::Codex, Provider::Claude, Provider::Copilot] {
                if ui
                    .selectable_value(&mut self.provider, tool, title(tool.name(), 14.))
                    .changed()
                {
                    self.error = None
                }
            }
        });
        let exe = self.provider.executable();
        if let Some(p) = &exe {
            ui.label(note(p.display().to_string()));
        } else {
            ui.label(
                RichText::new(
                    "CLI executable unavailable. Install it on PATH and reopen DiskMiser.",
                )
                .color(RED),
            );
        }
        ui.label(title("Working folder", 15.));
        ui.label(note(self.dir.display().to_string()));
        ui.label(title("Selection context", 15.));
        ui.add(
            TextEdit::multiline(&mut self.context)
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.label(title("Question or task", 15.));
        ui.add(
            TextEdit::multiline(&mut self.question)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("Investigate this folder and suggest what I can safely archive."),
        );
        ui.label(note(
            "This starts an interactive session with the selected CLI. It may read or change files under its own permissions. Review its prompts in the terminal. Only use trusted folders.",
        ));
        if let Some(e) = &self.error {
            ui.label(RichText::new(e).color(RED));
        }
        let mut close = false;
        ui.add_enabled_ui(exe.is_some() && !self.question.trim().is_empty(), |ui| {
            if primary(
                ui,
                format!("{}  Open {} terminal", icon::TERMINAL, self.provider.name()),
            )
            .clicked()
            {
                let prompt = format!("{}\n\n{}", self.question.trim(), self.context.trim());
                match ai::launch(self.provider, &self.dir, &prompt) {
                    Ok(()) => close = true,
                    Err(e) => self.error = Some(e),
                }
            }
        });
        close
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_dialog_checkbox_toggles_for_plain_and_nested_git_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        let git = root.join("collection/project/.git");
        std::fs::create_dir_all(git.join("objects")).unwrap();
        std::fs::write(git.join("HEAD"), "ref: refs/heads/main").unwrap();
        std::fs::create_dir(root.join("plain")).unwrap();
        std::fs::create_dir(root.join("linked")).unwrap();
        std::fs::write(root.join("linked/.git"), "gitdir: elsewhere").unwrap();
        let t = Arc::new(scan::scan(&root, &Control::default()).unwrap());
        let plain = t.locate(&root.join("plain")).unwrap();
        for (name, multiple) in [
            ("plain", false),
            ("collection", false),
            ("linked", false),
            ("collection", true),
            ("linked", true),
        ] {
            let id = t.locate(&root.join(name)).unwrap();
            let mut app = App {
                tree: Some(t.clone()),
                ..Default::default()
            };
            if multiple {
                app.selected = id;
                app.extra.insert(plain);
                app.batch_action(&t, batch::Action::Archive);
            } else {
                app.dialog = Some(Dialog::Archive(
                    id,
                    Compression::Fast,
                    Originals::new(&t, &[id]),
                ));
            }
            let ctx = Context::default();
            theme::configure(&ctx);
            let frame = |app: &mut App, events| {
                let input = RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1350., 850.))),
                    ..Default::default()
                };
                ctx.run(input, |ctx| app.dialogs(ctx))
            };
            for state in 0..=2 {
                for _ in 0..3 {
                    frame(&mut app, vec![]);
                }
                let output = frame(&mut app, vec![]);
                let find = |label: &str| {
                    output.shapes.iter().find_map(|shape| match &shape.shape {
                        Shape::Text(text) if text.galley.text().contains(label) => {
                            Some(text.pos + text.galley.size() * 0.5)
                        }
                        _ => None,
                    })
                };
                let checkbox = find(if multiple {
                    "Move each original to trash"
                } else {
                    "Move original to trash"
                });
                if name == "linked" {
                    assert!(checkbox.is_none());
                    assert!(find("will be kept").is_some());
                    break;
                }
                assert_eq!(find("Includes Git history").is_some(), name == "collection");
                assert!(
                    find(if state == 1 {
                        "Compress and trash original"
                    } else {
                        "Create ZIP"
                    })
                    .is_some()
                );
                if state == 2 {
                    break;
                }
                let pos = checkbox.unwrap();
                frame(&mut app, vec![Event::PointerMoved(pos)]);
                for pressed in [true, false] {
                    frame(
                        &mut app,
                        vec![Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Modifiers::default(),
                        }],
                    );
                }
                assert_eq!(app.operations.active(), 0);
            }
        }
    }

    #[test]
    fn local_operations_only_refresh_affected_parents_while_paused() {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        let src = root.join("source");
        let dst = root.join("destination");
        let other = root.join("other");
        for dir in [&src, &dst, &other] {
            std::fs::create_dir(dir).unwrap();
        }
        let path = src.join("demo.txt");
        std::fs::write(&path, b"hello").unwrap();
        let t = scan::scan(&root, &Control::default()).unwrap();
        let id = t.locate(&path).unwrap();
        let mut app = App {
            paused: true,
            selected: id,
            tree: Some(Arc::new(t)),
            ..Default::default()
        };
        let ctx = Context::default();
        let update = |app: &mut App| {
            let start = Instant::now();
            while app.operations.active() > 0 || app.live.manual_pending() {
                assert!(start.elapsed() < Duration::from_secs(6));
                let _ = ctx.run(Default::default(), |ctx| {
                    app.poll_operations(ctx);
                    app.live_tick(ctx);
                });
                thread::sleep(Duration::from_millis(10));
            }
            assert_eq!(app.live.status(), "Paused");
            assert!(app.message.is_empty(), "{}", app.message);
        };

        let unseen = other.join("new.txt");
        std::fs::write(&unseen, b"unrelated").unwrap();
        app.operations
            .move_to(app.tree.as_ref().unwrap().clone(), id, dst.clone());
        update(&mut app);
        let t = app.tree.as_ref().unwrap();
        assert!(t.locate(&path).is_none());
        let moved = t.locate(&dst.join("demo.txt")).unwrap();
        app.operations.archive(
            t.clone(),
            moved,
            Compression::Fast,
            false,
            dst.join("demo.txt.zip"),
        );
        update(&mut app);
        let t = app.tree.as_ref().unwrap();
        assert!(t.locate(&dst.join("demo.txt.zip")).is_some());
        assert!(t.locate(&unseen).is_none());
        assert!(app.job.is_none());
    }
}
