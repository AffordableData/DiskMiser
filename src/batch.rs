//! File selection is independent of the Git worktree review checkboxes.
use super::*;
use eframe::egui::{Align, Button, Label, Layout, Response, RichText, Ui};
use egui_phosphor::regular as icon;
use scan::bytes;
use theme::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Action {
    Trash,
    Permanent,
    Move,
    Archive,
}
pub(super) struct Batch {
    pub ids: Vec<Id>,
    action: Action,
    destination: Option<PathBuf>,
    mode: Compression,
    confirm: bool,
    originals: dialogs::Originals,
}
impl Batch {
    pub fn caption(&self) -> &'static str {
        match self.action {
            Action::Trash => "Move selected items to trash?",
            Action::Permanent => "Permanently delete selected items?",
            Action::Move => "Move selected items?",
            Action::Archive => "Create separate ZIP archives",
        }
    }
}
fn total(t: &Tree, ids: &[Id]) -> u64 {
    ids.iter()
        .fold(0u64, |sum, &id| sum.saturating_add(t.node(id).size))
}

impl App {
    pub(super) fn is_selected(&self, id: Id) -> bool {
        self.selected == id || self.extra.contains(&id)
    }
    pub(super) fn selection_ids(&self) -> Vec<Id> {
        let mut ids: Vec<_> = self.extra.iter().copied().collect();
        ids.sort_unstable();
        ids.push(self.selected);
        ids
    }
    pub(super) fn clear_selection(&mut self) {
        self.extra.clear();
        self.selected = self.folder;
    }
    pub(super) fn additive(response: &Response) -> bool {
        response.ctx.input(|i| {
            let modifiers = i
                .events
                .iter()
                .rev()
                .find_map(|event| match event {
                    Event::PointerButton {
                        button: eframe::egui::PointerButton::Primary,
                        pressed: false,
                        modifiers,
                        ..
                    } => Some(*modifiers),
                    _ => None,
                })
                .unwrap_or(i.modifiers);
            modifiers.command || modifiers.ctrl
        })
    }
    pub(super) fn select_click(&mut self, t: &Tree, id: Id, response: &Response, map: bool) {
        if response.secondary_clicked() && self.is_selected(id) {
            return;
        }
        if !response.secondary_clicked() && Self::additive(response) {
            self.toggle_selection(t, id);
        } else if map {
            self.extra.clear();
            self.selected = id;
        } else {
            self.select_result(t, id);
        }
    }
    fn toggle_selection(&mut self, t: &Tree, id: Id) {
        if self.extra.remove(&id) {
            return;
        }
        if self.selected == id {
            self.selected = self.extra.iter().copied().min().unwrap_or(self.folder);
            self.extra.remove(&self.selected);
            return;
        }
        if self.selected != self.folder && self.selected != 0 {
            self.extra.insert(self.selected);
        }
        // The newest pick replaces overlapping picks. A parent and child
        // must never contribute twice to totals or become competing jobs.
        let ancestors = t.ancestors(id);
        self.extra
            .retain(|&old| !ancestors.contains(&old) && !t.ancestors(old).contains(&id));
        self.selected = id;
    }
    fn copy_selection(&self, ui: &Ui, t: &Tree) {
        let paths = self
            .selection_ids()
            .into_iter()
            .map(|id| t.path(id).display().to_string())
            .collect::<Vec<_>>();
        ui.ctx().copy_text(paths.join("\n"));
    }

    pub(super) fn batch_inspector(&mut self, ui: &mut Ui, t: &Tree) {
        let ids = self.selection_ids();
        ui.horizontal(|ui| {
            ui.label(title(
                format!("{}   {} items selected", icon::STACK, ids.len()),
                17.,
            ));
            ui.label(title(bytes(total(t, &ids)), 17.).color(GREEN));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.link("Clear selection").clicked() {
                    self.clear_selection();
                }
            });
        });
        let mut summary = ids
            .iter()
            .take(4)
            .map(|&id| t.node(id).name.to_string_lossy())
            .collect::<Vec<_>>()
            .join("   •   ");
        if ids.len() > 4 {
            summary.push_str(&format!("   +{} more", ids.len() - 4));
        }
        ui.add(Label::new(note(summary)).truncate());
        ui.horizontal_wrapped(|ui| {
            #[cfg(windows)]
            if ids
                .iter()
                .any(|&id| diskmiser::bin::containing(&t.path(id)).is_some())
            {
                if primary(ui, format!("{}  Review Recycle Bin", icon::TRASH)).clicked() {
                    self.review_bin(t, &ids);
                }
                return;
            }
            if btn(ui, format!("{}  Compress", icon::STACK)).clicked() {
                self.batch_action(t, Action::Archive)
            }
            if btn(ui, format!("{}  Move", icon::EXPORT)).clicked() {
                self.batch_action(t, Action::Move)
            }
            if warning(ui, format!("{}  Trash", icon::TRASH)).clicked() {
                self.batch_action(t, Action::Trash)
            }
            if btn(ui, format!("{}  Hide", icon::EYE_SLASH)).clicked() {
                self.hide(t, self.selected)
            }
            if tool(ui, icon::COPY, "Copy paths", true).clicked() {
                self.copy_selection(ui, t)
            }
        });
        ui.label(note(
            "Ctrl+click to add or remove an item. Esc clears the selection.",
        ));
    }

    pub(super) fn batch_menu(&mut self, ui: &mut Ui, t: &Tree) {
        ui.set_min_width(244.);
        ui.spacing_mut().item_spacing.y = 2.;
        ui.label(title(
            format!(
                "{} selected   •   {}",
                self.extra.len() + 1,
                bytes(total(t, &self.selection_ids()))
            ),
            14.,
        ));
        ui.separator();
        let item = |ui: &mut Ui, ic: &str, name: &str, keys: &str| {
            let clicked = ui
                .add(Button::new(format!("{ic}   {name}")).shortcut_text(keys.to_owned()))
                .clicked();
            if clicked {
                ui.close();
            }
            clicked
        };
        if item(ui, icon::ARROW_CLOCKWISE, "Refresh selected", "Shift+F5") {
            for id in self.selection_ids() {
                self.live.refresh(t.path(id));
            }
        }
        if item(ui, icon::COPY, "Copy paths", "") {
            self.copy_selection(ui, t);
        }
        if item(ui, icon::EYE_SLASH, "Hide selected", "H") {
            self.hide(t, self.selected);
        }
        ui.separator();
        #[cfg(windows)]
        if self
            .selection_ids()
            .iter()
            .any(|&id| diskmiser::bin::containing(&t.path(id)).is_some())
        {
            if item(ui, icon::TRASH, "Review Recycle Bin…", "Del") {
                self.review_bin(t, &self.selection_ids());
            }
            return;
        }
        if item(ui, icon::STACK, "Compress separately…", "") {
            self.batch_action(t, Action::Archive);
        }
        if item(ui, icon::EXPORT, "Move selected…", "") {
            self.batch_action(t, Action::Move);
        }
        if item(ui, icon::TRASH, "Move to trash…", "Del") {
            self.batch_action(t, Action::Trash);
        }
        if item(ui, icon::TRASH, "Delete permanently…", "Shift+Del") {
            self.batch_action(t, Action::Permanent);
        }
    }
    pub(super) fn batch_action(&mut self, t: &Tree, action: Action) {
        let ids = self.selection_ids();
        #[cfg(windows)]
        if matches!(action, Action::Trash | Action::Permanent) && self.review_bin(t, &ids) {
            return;
        }
        for &id in &ids {
            let path = t.path(id);
            if let Some(reason) = actions::blocked(t, id)
                && (action != Action::Archive
                    || id == 0
                    || t.incomplete(id)
                    || actions::bin_root(&path).is_some())
            {
                self.dialog = Some(Dialog::Error(format!(
                    "{}\n{reason} Deselect this item to continue.",
                    path.display()
                )));
                return;
            }
            if action == Action::Archive && archive_exists(&path) {
                self.dialog = Some(Dialog::Error(format!(
                    "Cannot create a ZIP beside {}. Check for an existing archive or access restrictions.",
                    path.display()
                )));
                return;
            }
        }
        let destination = if action == Action::Move {
            let Some(folder) = rfd::FileDialog::new()
                .set_title("Move selected items to folder")
                .pick_folder()
            else {
                return;
            };
            let folder = match dunce::canonicalize(folder) {
                Ok(p) => p,
                Err(e) => {
                    self.dialog = Some(Dialog::Error(e.to_string()));
                    return;
                }
            };
            let mut targets = HashSet::new();
            for &id in &ids {
                let path = folder.join(&*t.node(id).name);
                let key = if cfg!(any(windows, target_os = "macos")) {
                    PathBuf::from(path.to_string_lossy().to_lowercase())
                } else {
                    path.clone()
                };
                if !targets.insert(key)
                    || folder.starts_with(t.path(id))
                    || path.try_exists().unwrap_or(true)
                {
                    self.dialog = Some(Dialog::Error(format!(
                        "Cannot move to {}. Choose a different folder or remove duplicate names from the selection.",
                        path.display()
                    )));
                    return;
                }
            }
            Some(folder)
        } else {
            None
        };
        self.dialog = Some(Dialog::Batch(Batch {
            originals: if action == Action::Archive {
                dialogs::Originals::new(t, &ids)
            } else {
                Default::default()
            },
            ids,
            action,
            destination,
            mode: Compression::Fast,
            confirm: false,
        }));
    }
    pub(super) fn batch_dialog(&mut self, ui: &mut Ui, t: Arc<Tree>, b: &mut Batch) -> bool {
        ui.label(title(
            format!("{} items   •   {}", b.ids.len(), bytes(total(&t, &b.ids))),
            16.,
        ));
        for &id in &b.ids {
            ui.add(Label::new(note(t.path(id).display().to_string())).wrap());
        }
        ui.separator();
        let label = match b.action {
            Action::Permanent => {
                ui.label(
                    RichText::new(
                        "Files and folders will bypass the trash. This cannot be undone.",
                    )
                    .color(RED),
                );
                ui.checkbox(
                    &mut b.confirm,
                    "I reviewed these paths and want to delete them permanently.",
                );
                "Permanently delete"
            }
            Action::Trash => {
                ui.label("All listed items and their contents will be sent to the system trash.");
                "Move to trash"
            }
            Action::Move => {
                ui.label(title("Destination", 15.));
                ui.label(b.destination.as_ref().unwrap().display().to_string());
                ui.label(note(
                    "Each item must be on the destination drive. Existing files will be kept.",
                ));
                "Move selected"
            }
            Action::Archive => {
                ui.label("Save one verified ZIP beside each original.");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut b.mode, Compression::Fast, "Fast ZIP");
                    ui.selectable_value(
                        &mut b.mode,
                        Compression::CompressAll,
                        "Compress all files",
                    );
                });
                b.originals.show(ui, true);
                if b.originals.recycle {
                    "Compress and trash originals"
                } else {
                    "Create ZIPs"
                }
            }
        };
        ui.label(note(
            "Each item runs independently. If one fails, the others can still finish.",
        ));
        ui.horizontal(|ui| {
            if btn(ui, "Cancel").clicked() {
                return true;
            }
            let apply = ui
                .add_enabled_ui(b.action != Action::Permanent || b.confirm, |ui| {
                    if matches!(b.action, Action::Permanent | Action::Trash) {
                        warning(ui, label).clicked()
                    } else {
                        primary(ui, label).clicked()
                    }
                })
                .inner;
            if apply {
                for &id in &b.ids {
                    match b.action {
                        Action::Permanent => self.operations.permanent(t.clone(), id),
                        Action::Trash => self.operations.trash(t.clone(), id),
                        Action::Move => {
                            self.operations
                                .move_to(t.clone(), id, b.destination.clone().unwrap())
                        }
                        Action::Archive => self.operations.archive(
                            t.clone(),
                            id,
                            b.mode,
                            b.originals.recycle,
                            diskmiser::archive::destination(&t.path(id))
                                .expect("validated ZIP destination"),
                        ),
                    }
                }
                self.clear_selection();
            }
            apply
        })
        .inner
    }
}

fn archive_exists(path: &std::path::Path) -> bool {
    diskmiser::archive::destination(path).map_or(true, |dest| dest.try_exists().unwrap_or(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn control_click_across_sidebar_map_and_table_and_right_click() {
        use eframe::egui::{Modifiers, PointerButton, RawInput, Rect, pos2, vec2};
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        fs::write(root.join("first"), [0; 100]).unwrap();
        fs::create_dir(root.join("second")).unwrap();
        fs::write(root.join("second/nested"), [0; 90]).unwrap();
        let tree = Arc::new(scan::scan(&root, &Default::default()).unwrap());
        let a = tree.locate(&root.join("first")).unwrap();
        let b = tree.locate(&root.join("second")).unwrap();
        let ctx = Context::default();
        theme::configure(&ctx);
        let mut app = App {
            tree: Some(tree.clone()),
            paused: true,
            ..Default::default()
        };
        let frame = |app: &mut App, events: Vec<Event>| {
            let input = RawInput {
                events,
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(1350., 850.))),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                app.toolbar(ctx);
                app.explorer(ctx, &tree);
            });
        };
        let click = |app: &mut App, x: f32, y: f32, ctrl: bool, button: PointerButton| {
            let pos = pos2(x, y);
            let modifiers = Modifiers {
                ctrl,
                command: ctrl,
                ..Default::default()
            };
            frame(app, vec![Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(
                    app,
                    vec![Event::PointerButton {
                        pos,
                        button,
                        pressed,
                        modifiers,
                    }],
                );
            }
            frame(app, vec![]);
        };
        for _ in 0..3 {
            frame(&mut app, vec![]);
        }
        click(&mut app, 80., 352., false, PointerButton::Primary);
        assert_eq!(app.selection_ids(), [a]);
        click(&mut app, 1090., 119., true, PointerButton::Primary);
        assert!(app.is_selected(a) && app.is_selected(b));
        click(&mut app, 80., 392., true, PointerButton::Primary);
        assert_eq!(app.selection_ids(), [a]);
        app.table = true;
        for _ in 0..3 {
            frame(&mut app, vec![]);
        }
        click(&mut app, 380., 215., true, PointerButton::Primary);
        assert!(app.is_selected(a) && app.is_selected(b));
        click(&mut app, 380., 165., false, PointerButton::Secondary);
        assert!(app.is_selected(a) && app.is_selected(b));
        assert!(eframe::egui::Popup::is_any_open(&ctx));
    }
    #[test]
    fn toggle_replaces_overlaps_and_batch_uses_all_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(tmp.path()).unwrap();
        fs::create_dir(root.join("a")).unwrap();
        fs::write(root.join("a/child"), "abc").unwrap();
        fs::write(root.join("b"), "abcd").unwrap();
        let t = scan::scan(&root, &Default::default()).unwrap();
        let id = |name: &str| t.locate(&root.join(name)).unwrap();
        let mut app = App::default();
        app.toggle_selection(&t, id("b"));
        app.toggle_selection(&t, id("a/child"));
        app.toggle_selection(&t, id("a"));
        assert!(app.is_selected(id("b")) && app.is_selected(id("a")));
        assert!(!app.is_selected(id("a/child")));
        assert_eq!(total(&t, &app.selection_ids()), 7);
        app.toggle_selection(&t, id("a/child"));
        assert!(!app.is_selected(id("a")));
        app.batch_action(&t, Action::Permanent);
        assert!(
            matches!(&app.dialog,Some(Dialog::Batch(b)) if b.ids.len()==2 && !b.confirm && b.ids.contains(&id("a/child")))
        );
        assert_eq!(app.operations.active(), 0);
        app.dialog = None;
        app.toggle_selection(&t, id("a/child"));
        assert_eq!(app.selection_ids(), [id("b")]);
        app.toggle_selection(&t, id("a"));
        app.hide(&t, app.selected);
        assert!(app.rows(&t).is_empty());
        assert!(app.extra.is_empty());
        assert!(root.join("a/child").exists() && root.join("b").exists());
    }

    #[test]
    fn protected_item_blocks_batch_before_any_job_runs() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("repo/.git")).unwrap();
        fs::write(dir.path().join("keep"), "original").unwrap();
        let t = scan::scan(dir.path(), &Default::default()).unwrap();
        let mut app = App::default();
        for &id in t.children(0) {
            app.toggle_selection(&t, id);
        }
        for action in [Action::Trash, Action::Permanent] {
            app.batch_action(&t, action);
            assert!(matches!(app.dialog, Some(Dialog::Error(_))));
            assert_eq!(app.operations.active(), 0);
        }
    }
}
