//! Review whole entries returned by the current user's Windows Recycle Bin.
use super::*;
use diskmiser::{
    bin,
    scan::{Id, bytes, date},
};
use eframe::egui::*;
use egui_phosphor::regular as icon;
use std::{ffi::OsString, path::Path};
use theme::*;
use trash::TrashItem;

#[cfg(test)]
mod tests;

#[derive(PartialEq, Eq, Clone, Copy, Default)]
enum Sort {
    #[default]
    Largest,
    Newest,
    Name,
}

struct Row {
    entry: TrashItem,
    path: String,
    search: String,
    size: Option<u64>,
    folder: bool,
    checked: bool,
}

fn key(path: &Path) -> OsString {
    let mut key = path.as_os_str().to_owned();
    key.make_ascii_lowercase();
    key
}

// A drive scan already counted the deleted folders. Use its top-level
// payloads instead of recursing through millions of files again.
fn scanned(t: &Tree, bin: &Path) -> HashMap<OsString, (bool, Option<u64>)> {
    let mut sizes = HashMap::new();
    let users = if let Some(id) = t.locate(bin) {
        t.children(id)
    } else if t.root.parent() == Some(bin) {
        &[0][..]
    } else {
        return sizes;
    };
    for &user in users {
        let dir = t.path(user);
        for &id in t.children(user) {
            let n = t.node(id);
            if n.name.as_encoded_bytes().starts_with(b"$R") {
                sizes.insert(
                    key(&dir.join(&*n.name)),
                    (n.is_dir(), (!t.incomplete(id)).then_some(n.size)),
                );
            }
        }
    }
    sizes
}

fn load(bin: PathBuf, tree: Option<Arc<Tree>>) -> Receiver<Answer<Vec<Row>>> {
    background(move || {
        let sizes = tree.as_ref().map(|t| scanned(t, &bin)).unwrap_or_default();
        drop(tree);
        let items = bin::list(&bin)?;
        Ok(items
            .into_iter()
            .map(|entry| {
                let id = Path::new(&entry.id);
                let (folder, size) = sizes.get(&key(id)).copied().unwrap_or_else(|| {
                    std::fs::symlink_metadata(id).map_or((false, None), |m| {
                        (m.is_dir(), m.is_file().then_some(m.len()))
                    })
                });
                let path = entry.original_path().display().to_string();
                let search = path.to_lowercase();
                Row {
                    entry,
                    path,
                    search,
                    size,
                    folder,
                    checked: false,
                }
            })
            .collect())
    })
}

#[derive(Default)]
pub(super) struct Review {
    bin: PathBuf,
    pending: Option<Receiver<Answer<Vec<Row>>>>,
    targets: Vec<PathBuf>,
    rows: Vec<Row>,
    notice: String,
    filter: String,
    sort: Sort,
    confirming: bool,
    acknowledged: bool,
}

impl App {
    // A mixed selection must never silently turn into a partial deletion.
    pub(super) fn review_bin(&mut self, t: &Tree, ids: &[Id]) -> bool {
        let targets: Vec<_> = ids.iter().map(|&id| t.path(id)).collect();
        let Some(bin) = targets
            .iter()
            .find_map(|p| bin::containing(p))
            .map(Path::to_owned)
        else {
            return false;
        };
        if targets
            .iter()
            .any(|p| bin::containing(p) != Some(bin.as_path()))
        {
            self.dialog = Some(Dialog::Error(
                "Select recycled items from one drive at a time, separately from ordinary files."
                    .into(),
            ));
            return true;
        }
        self.dialog = Some(Dialog::Bin(Box::new(Review {
            pending: Some(load(bin.clone(), self.tree.clone())),
            bin,
            targets,
            ..Default::default()
        })));
        true
    }
}

impl Review {
    pub(super) fn title(&self) -> &'static str {
        if self.confirming {
            "Permanently delete selected items?"
        } else {
            "Review Recycle Bin"
        }
    }

    fn sort(&mut self) {
        let sort = self.sort;
        self.rows.sort_unstable_by(|a, b| {
            let order = match sort {
                Sort::Largest => b.size.cmp(&a.size),
                Sort::Newest => b.entry.time_deleted.cmp(&a.entry.time_deleted),
                Sort::Name => a.entry.name.cmp(&b.entry.name),
            };
            order
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.entry.id.cmp(&b.entry.id))
        });
    }

    fn loaded(&mut self, result: Answer<Vec<Row>>) {
        self.pending = None;
        self.notice.clear();
        self.filter.clear();
        self.rows.clear();
        self.rows = match result {
            Ok(items) => items,
            Err(e) => {
                self.notice = e;
                return;
            }
        };
        self.sort();
        let targets = std::mem::take(&mut self.targets);
        if targets.is_empty() || targets == [self.bin.clone()] {
            return;
        }
        let mut selected: HashSet<_> = targets.iter().map(|p| key(p)).collect();
        let hits: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| selected.remove(&key(Path::new(&r.entry.id))))
            .map(|(i, _)| i)
            .collect();
        // Exact matches only. Never promote a file inside a recycled folder
        // to a request to permanently delete the entire folder.
        if hits.len() != targets.len() || !selected.is_empty() {
            self.notice = "Only whole Recycle Bin entries can be deleted. No exact match for the full selection. Choose items below.".into();
            return;
        }
        for index in hits {
            self.rows[index].checked = true;
        }
        self.rows.sort_by_key(|r| !r.checked);
    }

    pub(super) fn show(&mut self, ui: &mut Ui, app: &mut App, height: f32) -> bool {
        if let Some(rx) = self.pending.as_ref() {
            if let Some(result) = poll(rx) {
                self.loaded(result);
            } else {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Reading {}…", self.bin.display()));
                });
                ui.ctx().request_repaint_after(Duration::from_millis(75));
                return btn(ui, "Cancel").clicked();
            }
        }
        if self.confirming {
            return self.confirm(ui, app, height);
        }
        ui.horizontal(|ui| {
            ui.label(title(
                format!("{}   •   {} items", self.bin.display(), self.rows.len()),
                15.,
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tool(
                    ui,
                    icon::ARROW_CLOCKWISE,
                    "Refresh and clear selection",
                    true,
                )
                .clicked()
                {
                    self.pending = Some(load(self.bin.clone(), app.tree.clone()));
                    ui.ctx().request_repaint();
                }
                let old = self.sort;
                ui.selectable_value(&mut self.sort, Sort::Name, "Name");
                ui.selectable_value(&mut self.sort, Sort::Newest, "Newest");
                ui.selectable_value(&mut self.sort, Sort::Largest, "Largest");
                if old != self.sort {
                    self.sort();
                }
            });
        });
        if !self.notice.is_empty() {
            ui.label(note(&self.notice).color(AMBER));
        }
        ui.add(
            TextEdit::singleline(&mut self.filter)
                .hint_text("Search original name or location")
                .desired_width(f32::INFINITY),
        );
        let filter = self.filter.trim().to_lowercase();
        let indices: Vec<_> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| r.search.contains(&filter))
            .map(|(i, _)| i)
            .collect();
        if indices.is_empty() {
            ui.label(note(if self.rows.is_empty() {
                "No available entries for this account on this drive."
            } else {
                "No matching entries."
            }));
        }
        ScrollArea::vertical()
            .id_salt("recycled")
            .auto_shrink([false, true])
            .max_height((height - 342.).clamp(100., 410.))
            .show_rows(ui, 51., indices.len(), |ui, range| {
                for index in range {
                    self.rows[indices[index]].draw(ui);
                }
            });
        ui.separator();
        let count = self.rows.iter().filter(|row| row.checked).count();
        let shown = indices.iter().filter(|&&i| self.rows[i].checked).count();
        let size: Option<u64> = self.rows.iter().filter(|r| r.checked).map(|r| r.size).sum();
        ui.horizontal_wrapped(|ui| {
            let amount = size
                .filter(|_| count > 0)
                .map(|s| format!("   •   {}", bytes(s)))
                .unwrap_or_default();
            ui.label(title(format!("{count} selected{amount}"), 15.).color(GREEN));
            if shown < count {
                ui.label(note(format!("{} hidden by search", count - shown)).color(AMBER));
            }
            if count > 0 && ui.link("Clear selection").clicked() {
                for row in &mut self.rows {
                    row.checked = false;
                }
            }
        });
        ui.horizontal(|ui| {
            let cancel = btn(ui, "Cancel").clicked();
            ui.add_enabled_ui(count > 0, |ui| {
                if primary(ui, "Review deletion…").clicked() {
                    self.confirming = true;
                    self.acknowledged = false;
                }
            });
            cancel
        })
        .inner
    }

    fn confirm(&mut self, ui: &mut Ui, app: &mut App, height: f32) -> bool {
        let items: Vec<_> = self.rows.iter().filter(|r| r.checked).collect();
        let count = items.len();
        ui.label(title(
            format!("{}   •   {count} selected", self.bin.display()),
            15.,
        ));
        ui.label(RichText::new("This permanently removes the entries below, including all contents of selected folders. You cannot undo this.").color(RED));
        ScrollArea::vertical()
            .id_salt("recycled-confirm")
            .max_height((height - 345.).clamp(90., 390.))
            .show(ui, |ui| {
                for item in items {
                    ui.label(title(&item.path, 15.));
                    ui.label(note(format!(
                        "{}   •   {}",
                        item.details(),
                        item.identifier()
                    )));
                }
            });
        ui.separator();
        ui.checkbox(
            &mut self.acknowledged,
            "I reviewed these items and want to delete them permanently.",
        );
        ui.horizontal(|ui| {
            if btn(ui, "Back").clicked() {
                self.confirming = false;
                self.acknowledged = false;
            }
            ui.add_enabled_ui(self.acknowledged && count > 0, |ui| {
                if dialogs::danger(ui, "Delete permanently") {
                    let selected = self
                        .rows
                        .iter()
                        .filter(|r| r.checked)
                        .map(|r| r.entry.clone())
                        .collect();
                    app.operations.purge(self.bin.clone(), selected);
                    return true;
                }
                false
            })
            .inner
        })
        .inner
    }
}

impl Row {
    fn identifier(&self) -> String {
        Path::new(&self.entry.id)
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    fn details(&self) -> String {
        let when = u64::try_from(self.entry.time_deleted)
            .map(date)
            .unwrap_or_else(|_| "Unknown".into());
        let size = self
            .size
            .map(bytes)
            .unwrap_or_else(|| "Size unknown".into());
        format!(
            "{}   •   {size}   •   Deleted {when}",
            if self.folder { "Folder" } else { "File" }
        )
    }
    fn draw(&mut self, ui: &mut Ui) {
        let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 51.), Sense::click());
        if response.clicked() {
            self.checked = !self.checked;
        }
        response.widget_info(|| {
            WidgetInfo::selected(WidgetType::Checkbox, true, self.checked, &self.path)
        });
        let p = ui.painter();
        let fill = if self.checked {
            MINT
        } else if response.hovered() || response.has_focus() {
            BG
        } else {
            PAPER
        };
        p.rect_filled(r, 6., fill);
        let check = Rect::from_center_size(r.left_center() + vec2(17., 0.), vec2(17., 17.));
        p.rect(
            check,
            4.,
            if self.checked { GREEN } else { PAPER },
            Stroke::new(1_f32, if self.checked { GREEN } else { SECOND }),
            StrokeKind::Inside,
        );
        if self.checked {
            p.text(
                check.center(),
                Align2::CENTER_CENTER,
                icon::CHECK,
                FontId::proportional(14.),
                PAPER,
            );
        }
        p.text(
            r.left_center() + vec2(46., 0.),
            Align2::CENTER_CENTER,
            file_icon(self.folder),
            FontId::proportional(20.),
            GREEN,
        );
        let x = r.left() + 65.;
        let right = r.right() - 9.;
        let amount = self.size.map(bytes).unwrap_or_else(|| "—".into());
        let when = u64::try_from(self.entry.time_deleted)
            .map(date)
            .unwrap_or_default();
        p.text(
            pos2(right, r.top() + 14.),
            Align2::RIGHT_CENTER,
            amount,
            bold(14.),
            INK,
        );
        p.text(
            pos2(right, r.top() + 36.),
            Align2::RIGHT_CENTER,
            format!("Deleted {when}"),
            FontId::proportional(12.),
            SECOND,
        );
        label(
            p,
            pos2(x, r.top() + 14.),
            r.width() - 180.,
            self.entry.name.to_string_lossy().into_owned(),
            bold(15.),
            INK,
        );
        label(
            p,
            pos2(x, r.top() + 36.),
            r.width() - 250.,
            self.entry.original_parent.display().to_string(),
            FontId::proportional(13.),
            SECOND,
        );
        response.on_hover_text(format!(
            "{}\n{}\n{}",
            self.path,
            self.details(),
            self.identifier()
        ));
    }
}
