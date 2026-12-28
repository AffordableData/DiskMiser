use super::*;
use eframe::egui::*;
use egui_phosphor::regular as icon;
use scan::{Id, bytes, date};
use theme::*;

// Keep drive roots absolute everywhere except the breadcrumb label.
fn crumb(id: Id, name: &str) -> &str {
    if id == 0
        && matches!(name.as_bytes(), [letter, b':', b'\\' | b'/'] if letter.is_ascii_alphabetic())
    {
        &name[..2]
    } else {
        name
    }
}

#[test]
fn breadcrumb_shortens_only_drive_roots() {
    assert_eq!(crumb(0, r"D:\"), "D:");
    assert_eq!(crumb(0, "c:/"), "c:");
    assert_eq!(crumb(0, "/"), "/");
    assert_eq!(crumb(0, r"\\host\share\"), r"\\host\share\");
    assert_eq!(crumb(1, "Projects"), "Projects");
}

pub(super) fn count(n: u64) -> String {
    let text = n.to_string();
    let mut out = String::new();
    for (i, c) in text.chars().enumerate() {
        if i > 0 && (text.len() - i).is_multiple_of(3) {
            out.push(',')
        }
        out.push(c);
    }
    out
}
fn frame() -> Frame {
    Frame::new()
        .fill(PAPER)
        .inner_margin(Margin::symmetric(16, 10))
}
fn tab(ui: &mut Ui, selected: bool, ic: &str, name: &str, n: usize) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::click());
    let p = ui.painter();
    if selected || response.hovered() {
        p.rect_filled(rect, 6., if selected { MINT } else { BG });
    }
    let color = if selected { GREEN } else { INK };
    p.text(
        rect.left_center() + vec2(11., 0.),
        Align2::LEFT_CENTER,
        ic,
        FontId::proportional(19.),
        color,
    );
    p.text(
        rect.left_center() + vec2(40., 0.),
        Align2::LEFT_CENTER,
        name,
        bold(15.),
        color,
    );
    p.text(
        rect.right_center() - vec2(10., 0.),
        Align2::RIGHT_CENTER,
        count(n as u64),
        FontId::proportional(13.),
        color,
    );
    response.on_hover_cursor(CursorIcon::PointingHand).clicked()
}
impl App {
    pub(super) fn toolbar(&mut self, ctx: &Context) {
        TopBottomPanel::top("toolbar")
            .frame(frame().inner_margin(Margin::symmetric(18, 12)))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add_enabled_ui(self.job.is_none(), |ui| {
                        mark(ui, 34.);
                        ui.add_space(2.);
                        ui.label(title("DiskMiser", 22.));
                        if self.tree.is_some() {
                            let icon = if self.home {
                                icon::ARROW_LEFT
                            } else {
                                icon::HARD_DRIVE
                            };
                            if tool(
                                ui,
                                icon,
                                if self.home {
                                    "Back to scan"
                                } else {
                                    "Storage overview"
                                },
                                true,
                            )
                            .clicked()
                            {
                                self.home = !self.home
                            }
                        } else {
                            ui.add_space(17.);
                        }
                        let width = (ui.available_width() - 458.).max(140.);
                        let entry = ui.add_sized(
                            [width, 34.],
                            TextEdit::singleline(&mut self.input)
                                .margin(Margin::symmetric(10, 6))
                                .hint_text("Enter a folder or drive path"),
                        );
                        let enter = entry.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        if btn(ui, format!("{}  Scan", icon::ARROW_RIGHT)).clicked() || enter {
                            self.start(PathBuf::from(self.input.trim().trim_matches('"')), false)
                        }
                        if primary(ui, format!("{}  Choose folder", icon::FOLDER_OPEN)).clicked() {
                            self.pick()
                        }
                        if ui
                            .add_enabled(
                                self.tree.is_some(),
                                Button::new(title(
                                    format!("{}  Rescan", icon::ARROW_CLOCKWISE),
                                    14.,
                                ))
                                .min_size(vec2(0., 33.)),
                            )
                            .on_hover_text("Refresh the scan (F5)")
                            .clicked()
                        {
                            self.refresh()
                        }
                    });
                    self.operations.toggle_button(ui);
                });
            });
    }
    pub(super) fn scanning(&mut self, ctx: &Context) {
        let job = self.job.as_ref().unwrap();
        let p = job.ctl.progress.lock().unwrap().clone();
        CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(22))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(title(
                        if job.ctl.cancelled() {
                            "Canceling scan…"
                        } else {
                            "Scanning…"
                        },
                        22.,
                    ));
                    ui.label(note(format!("{:.1} s", job.start.elapsed().as_secs_f32())));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if btn(ui, "Cancel scan").clicked() {
                            job.ctl.cancel()
                        }
                    });
                });
                let speed = (p.files as f64 / job.start.elapsed().as_secs_f64().max(0.1)) as u64;
                ui.add(ProgressBar::new(p.estimate).fill(GREEN).desired_height(9.));
                ui.horizontal(|ui| {
                    ui.label(title(
                        if p.sorting {
                            "Sorting results…".into()
                        } else {
                            format!("About {:.0}% scanned", p.estimate * 100.)
                        },
                        15.,
                    ));
                    ui.label(note(format!(
                        "{} files/s    •    {} folders read    •    {} in queue",
                        count(speed),
                        count(p.processed),
                        count((p.dirs + 1).saturating_sub(p.processed))
                    )));
                });
                ui.label(title(
                    format!(
                        "{}     {} files     {} folders     {} unreadable",
                        bytes(p.bytes),
                        count(p.files),
                        count(p.dirs),
                        p.skipped
                    ),
                    16.,
                ));
                ui.add(Label::new(note(p.path.display().to_string())).truncate());
                ui.add_space(8.);
                treemap::preview(ui, &p.top);
            });
    }
    pub(super) fn explorer(&mut self, ctx: &Context, t: &Arc<Tree>) {
        TopBottomPanel::bottom("status").frame(frame().inner_margin(Margin::symmetric(16, 5)).fill(BG)).show(ctx, |ui| {
            let (files, dirs) = t.counts(0);
            ui.horizontal(|ui| {
                ui.spacing_mut().interact_size.y = 18.;
                ui.label(note(format!("{} files    •    {} folders    •    {:.2} s", count(files), count(dirs), t.elapsed.as_secs_f32())));
                if ui.link(format!("{} skipped", count(t.skipped + t.links))).clicked() {
                    self.dialog = Some(Dialog::Skipped)
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some((available, total)) = t.space {
                        ui.label(note(format!("{} free of {}", bytes(available), bytes(total))));
                        let (r, _) = ui.allocate_exact_size(vec2(80., 6.), Sense::hover());
                        ui.painter().rect_filled(r, 3., LINE);
                        ui.painter()
                            .rect_filled(Rect::from_min_size(r.min, vec2(r.width() * (1. - available as f32 / total.max(1) as f32).clamp(0., 1.), 6.)), 3., GREEN);
                    }
                    if let Some((label, _)) = &self.live.last_change {
                        ui.add(Label::new(title(label, 13.).color(AMBER)).truncate());
                    }
                    ui.label(note(format!("{} scanned", bytes(t.node(0).size))))
                        .on_hover_text("Logical file sizes. Hard links and sparse files can overstate recoverable space.");
                });
            });
        });
        if !self.message.is_empty() {
            TopBottomPanel::bottom("notice")
                .frame(frame().fill(MINT))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if tool(ui, icon::X, "Dismiss", true).clicked() {
                            self.message.clear()
                        }
                        ui.add(Label::new(&self.message).wrap());
                    });
                });
        }
        SidePanel::left("folders")
            .default_width(273.)
            .width_range(230.0..=430.0)
            .resizable(true)
            .frame(frame().inner_margin(Margin::symmetric(12, 14)))
            .show(ctx, |ui| {
                for (view, s, n) in [
                    (View::Contents, icon::FOLDER, self.hidden.children(t, self.folder).len()),
                    (View::Cleanup, icon::BROOM, self.hidden.candidates(t).len()),
                    (View::Worktrees, icon::GIT_BRANCH, self.hidden.worktrees(t).len()),
                ] {
                    if tab(ui, view == self.view, s, view.name(), n) {
                        self.set_view(t, view)
                    }
                }
                ui.add_space(6.);
                ui.separator();
                ui.add_space(4.);
                self.search_box(ui);
                if !self.hidden.paths.is_empty() && ui.link(format!("Show {} hidden", self.hidden.paths.len())).clicked() {
                    self.show_hidden()
                }
                let live = self.live.status();
                ui.horizontal(|ui| {
                    let mut active = !self.paused;
                    if ui
                        .checkbox(&mut active, title(live, 13.).color(if self.live.issue.is_some() { AMBER } else { GREEN }))
                        .on_hover_text(self.live.issue.as_deref().unwrap_or("Watch for file changes. Resume to catch up with a rescan."))
                        .changed()
                    {
                        self.paused = !active;
                        if active { self.refresh() } else { self.live.pause() }
                    }
                    if self.live.issue.is_some() && ui.link("Retry").clicked() {
                        self.refresh()
                    }
                });
                if self.table {
                    ui.add_space(8.);
                    ui.label(title("In this view", 15.));
                    ui.label(note(format!("{} items", count(self.rows(t).len() as u64))));
                    if self.view == View::Worktrees {
                        self.check_controls(ui, t);
                    } else if self.view == View::Cleanup {
                        ui.label(note("Hints include old files, downloads and likely caches. Check each one before removal. Items can overlap."));
                    } else {
                        ui.label(note("Double-click a folder to zoom in. Right-click any row for file actions."));
                    }
                } else {
                    self.sidebar(ui, t)
                }
            });
        TopBottomPanel::bottom("details")
            .frame(frame().inner_margin(Margin::symmetric(18, 12)))
            .show(ctx, |ui| self.inspector(ui, t));
        CentralPanel::default()
            .frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(12, 9)))
            .show(ctx, |ui| {
                self.navigation(ui, t);
                if self.table {
                    self.table_view(ui, t)
                } else {
                    let (response, hit) = treemap::draw(
                        ui,
                        t,
                        self.folder,
                        (self.selected, &self.extra),
                        self.view == View::Cleanup,
                        &mut self.live,
                        &self.hidden,
                    );
                    if let Some(id) = hit {
                        if response.clicked() || response.secondary_clicked() {
                            self.select_click(t, id, &response, true);
                        }
                        if response.double_clicked()
                            && !Self::additive(&response)
                            && t.node(id).is_dir()
                        {
                            self.navigate(id)
                        }
                    }
                    let id = self.selected;
                    response.context_menu(|ui| self.context(ui, t, id));
                }
            });
    }
    fn search_box(&mut self, ui: &mut Ui) {
        let f = &mut self.filter;
        ui.horizontal(|ui| {
            let empty = f.text.is_empty();
            let w = ui.available_width() - if empty { 0. } else { 37. };
            let hint = match self.view {
                View::Contents => "Search entire scan",
                View::Cleanup => "Filter cleanup items",
                View::Worktrees => "Filter worktrees",
            };
            let edit = ui.add_sized(
                [w, 34.],
                TextEdit::singleline(&mut f.text)
                    .hint_text(format!("{}   {hint}", icon::MAGNIFYING_GLASS))
                    .margin(Margin::symmetric(9, 6)),
            );
            if self.focus_search {
                edit.request_focus();
                self.focus_search = false
            }
            if edit.changed() {
                self.extra.clear();
                f.invalidate()
            }
            if !empty && tool(ui, icon::X, "Clear search", true).clicked() {
                self.extra.clear();
                f.text.clear();
                f.invalidate();
            }
        });
        if self.view == View::Cleanup {
            let old = f.category;
            let caption = if old == Hint::None {
                "All suggestions"
            } else {
                old.label()
            };
            ComboBox::from_id_salt("category")
                .width(ui.available_width())
                .selected_text(caption)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut f.category, Hint::None, "All suggestions");
                    for category in [
                        Hint::Download,
                        Hint::Old,
                        Hint::Build,
                        Hint::Cache,
                        Hint::Temp,
                        Hint::Worktree,
                    ] {
                        ui.selectable_value(&mut f.category, category, category.label());
                    }
                });
            if old != f.category {
                f.invalidate()
            }
        }
        if self.view == View::Worktrees && self.table {
            if ui.checkbox(&mut f.oldest, "Oldest folders first").changed() {
                self.small_first = false;
                f.invalidate()
            }
            if (f.eligible || !self.git.done.is_empty())
                && ui.checkbox(&mut f.eligible, "Eligible only").changed()
            {
                f.invalidate()
            }
        }
        if f.active() && f.hits.is_none() {
            ui.spinner();
        }
    }
    fn sidebar(&mut self, ui: &mut Ui, t: &Tree) {
        let len = self.rows(t).len();
        ui.horizontal(|ui| {
            let header = if !self.filter.text.is_empty() {
                "Matches"
            } else {
                match self.view {
                    View::Contents => "In this folder",
                    View::Cleanup => "Review suggestions",
                    View::Worktrees => "Git checkouts",
                }
            };
            ui.label(title(header, 14.));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tool(
                    ui,
                    if self.small_first {
                        icon::SORT_ASCENDING
                    } else {
                        icon::SORT_DESCENDING
                    },
                    "Reverse size order",
                    true,
                )
                .clicked()
                {
                    self.small_first = !self.small_first
                }
            });
        });
        if len == 0 {
            ui.label(note("No items here."));
            return;
        }
        let biggest = if self.filter.oldest {
            t.worktrees.first().map_or(1, |id| t.node(*id).size)
        } else {
            self.hidden.size(t, self.rows(t)[0])
        }
        .max(1) as f32;
        ui.spacing_mut().item_spacing.y = 2.;
        let height = if self.view == View::Contents && self.filter.text.is_empty() {
            38.
        } else {
            50.
        };
        let scroll_id = (
            "rows",
            self.folder,
            self.view as u8,
            self.small_first,
            self.filter.text.clone(),
        );
        let mut action = None;
        ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .show_rows(ui, height, len, |ui, range| {
                let view_key = self.live.palette.view(t, self.folder);
                let mut anchor = self.selected;
                while anchor != 0 && t.node(anchor).parent != self.folder {
                    anchor = t.node(anchor).parent
                }
                for i in range {
                    let idx = if self.small_first { len - 1 - i } else { i };
                    let Some(&id) = self.rows(t).get(idx) else {
                        break;
                    };
                    let n = t.node(id);
                    let (r, res) =
                        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
                    let p = ui.painter();
                    if self.is_selected(id)
                        || res.hovered()
                        || (id == anchor && self.view == View::Contents)
                    {
                        p.rect_filled(r, 5., if self.is_selected(id) { MINT } else { BG });
                    }
                    let flash = self.live.flash(id);
                    if flash > 0. {
                        p.rect_filled(r, 5., blend(PAPER, Color32::from_rgb(255, 222, 102), flash));
                    }
                    let color = if n.parent == self.folder {
                        self.live.palette.color(view_key, &n.name, 0, None).1
                    } else {
                        COLORS[idx % COLORS.len()]
                    };
                    let at = r.min + vec2(6., 14.);
                    p.text(
                        at,
                        Align2::LEFT_CENTER,
                        file_icon(n.is_dir()),
                        FontId::proportional(17.),
                        if n.hint != Hint::None { AMBER } else { SECOND },
                    );
                    let visible = self.hidden.size(t, id);
                    let size = p.layout_no_wrap(bytes(visible), bold(12.5), SECOND);
                    let x = r.right() - 6. - size.size().x;
                    p.galley(pos2(x, at.y - size.size().y / 2.), size, SECOND);
                    label(
                        p,
                        at + vec2(23., 0.),
                        x - at.x - 29.,
                        n.name.to_string_lossy(),
                        bold(13.5),
                        INK,
                    );
                    if height > 40. {
                        let hint = if self.view == View::Contents {
                            t.path(n.parent).display().to_string()
                        } else {
                            n.hint.label().into()
                        };
                        label(
                            p,
                            at + vec2(23., 16.),
                            r.width() - 33.,
                            hint,
                            FontId::proportional(12.),
                            if self.view == View::Contents {
                                SECOND
                            } else {
                                AMBER
                            },
                        );
                    }
                    let start = r.left_bottom() + vec2(29., -7.);
                    p.rect_filled(
                        Rect::from_min_size(
                            start,
                            vec2((r.width() - 37.) * visible as f32 / biggest, 3.),
                        ),
                        1.5,
                        color,
                    );
                    let res = res
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text(t.path(id).display().to_string());
                    if res.clicked() || res.secondary_clicked() {
                        action = Some((
                            id,
                            res.double_clicked() && !Self::additive(&res) && n.is_dir(),
                            res.clone(),
                        ))
                    }
                    res.context_menu(|ui| self.context(ui, t, id));
                }
            });
        if let Some((id, zoom, response)) = action {
            if zoom {
                self.navigate(id)
            } else {
                self.select_click(t, id, &response, false)
            }
        }
    }
    fn navigation(&mut self, ui: &mut Ui, t: &Tree) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            if tool(ui, icon::ARROW_LEFT, "Back", !self.back.is_empty()).clicked() {
                self.previous()
            }
            if tool(ui, icon::ARROW_RIGHT, "Forward", !self.forward.is_empty()).clicked() {
                self.next()
            }
            if tool(ui, icon::ARROW_UP, "Parent folder", self.folder != 0).clicked() {
                self.navigate(t.node(self.folder).parent)
            }
            let width = (ui.available_width() - 161.).max(100.);
            ui.allocate_ui_with_layout(
                vec2(width, 32.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    if self.table {
                        ui.label(title(
                            if self.filter.text.trim().is_empty() {
                                self.view.name()
                            } else {
                                "Search results"
                            },
                            18.,
                        ));
                    } else {
                        let ancestors = t.ancestors(self.folder);
                        let max = if width > 500. { 4 } else { 2 };
                        for (idx, &id) in ancestors.iter().enumerate() {
                            if idx > 0 && idx + max <= ancestors.len() {
                                continue;
                            }
                            if idx > 0 {
                                ui.label(note(if idx > 1 && idx + max == ancestors.len() + 1 {
                                    "…  /"
                                } else {
                                    "/"
                                }));
                            }
                            let w = (width - 68.) / (ancestors.len().min(max) as f32);
                            let name = t.node(id).name.to_string_lossy();
                            let s = crumb(id, &name);
                            let (r, res) = ui.allocate_exact_size(
                                vec2(
                                    ui.painter()
                                        .layout_no_wrap(s.to_string(), bold(15.), INK)
                                        .size()
                                        .x
                                        .min(w),
                                    30.,
                                ),
                                Sense::click(),
                            );
                            label(
                                ui.painter(),
                                r.left_center(),
                                r.width() + 1.,
                                s,
                                bold(15.),
                                if id == self.folder { INK } else { GREEN },
                            );
                            if res
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text(t.path(id).display().to_string())
                                .clicked()
                            {
                                self.navigate(id)
                            }
                        }
                    }
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if tool(ui, icon::LIST, "List view", !self.table).clicked() {
                    self.table = true
                }
                if tool(ui, icon::SQUARES_FOUR, "Treemap", self.table).clicked() {
                    self.table = false
                }
                if !self.table {
                    ui.label(title(bytes(self.hidden.size(t, self.folder)), 14.));
                }
            });
        });
    }
    pub(super) fn context(&mut self, ui: &mut Ui, t: &Tree, id: Id) {
        if !self.extra.is_empty() && self.is_selected(id) {
            return self.batch_menu(ui, t);
        }
        ui.set_min_width(236.);
        ui.spacing_mut().item_spacing.y = 2.;
        let n = t.node(id);
        let ok = actions::blocked(t, id).is_none();
        let item = |ui: &mut Ui, enabled: bool, s: &str, name: &str, shortcut: &str| {
            let mut button = Button::new(format!("{s}   {name}"));
            if !shortcut.is_empty() {
                button = button.shortcut_text(shortcut.to_owned())
            }
            let clicked = ui.add_enabled(enabled, button).clicked();
            if clicked {
                ui.close()
            }
            clicked
        };
        if item(ui, n.is_dir(), icon::CORNERS_OUT, "Zoom in", "Enter") {
            self.navigate(id)
        }
        if item(ui, true, icon::ARROW_CLOCKWISE, "Refresh", "Shift+F5") {
            self.live.refresh(t.path(id))
        }
        if item(ui, id != 0, icon::EYE_SLASH, "Hide", "H") {
            self.hide(t, id)
        }
        ui.separator();
        if item(ui, true, icon::ARROW_SQUARE_OUT, "Open", "") {
            self.result(actions::open_path(&t.path(id)))
        }
        if item(ui, true, icon::FOLDER_OPEN, "Show in folder", "") {
            self.result(actions::reveal(&t.path(id)))
        }
        if item(ui, true, icon::COPY, "Copy path", "") {
            ui.ctx().copy_text(t.path(id).display().to_string())
        }
        if item(ui, true, icon::INFO, "Properties", "Alt+Enter") {
            self.properties(t, id)
        }
        if item(ui, true, icon::SPARKLE, "Ask AI…", "") {
            self.ask(t, id)
        }
        let path = t.path(id);
        let at_bin = actions::bin_root(&path).is_some();
        #[cfg(windows)]
        let in_bin = diskmiser::bin::containing(&path).is_some();
        #[cfg(not(windows))]
        let in_bin = false;
        if at_bin || in_bin {
            ui.separator();
            #[cfg(windows)]
            if item(ui, true, icon::TRASH, "Review Recycle Bin…", "Del") {
                self.review_bin(t, &[id]);
            }
            if at_bin && item(ui, true, icon::TRASH, "Empty Recycle Bin…", "") {
                self.dialog = Some(Dialog::Empty(id))
            }
            return;
        }
        if n.hint == Hint::Worktree && item(ui, true, icon::GIT_BRANCH, "Check worktree", "") {
            self.inspect(id)
        }
        ui.separator();
        if item(
            ui,
            id != 0 && !t.incomplete(id),
            icon::STACK,
            "Compress to ZIP…",
            "",
        ) {
            self.dialog = Some(Dialog::Archive(
                id,
                Compression::Fast,
                dialogs::Originals::new(t, &[id]),
            ))
        }
        if item(ui, ok, icon::EXPORT, "Move…", "") {
            self.request_move(t, id)
        }
        if item(ui, ok, icon::TRASH, "Move to trash…", "Del") {
            self.request_trash(t, id)
        }
        if item(ui, ok, icon::TRASH, "Delete permanently…", "Shift+Del") {
            self.dialog = Some(Dialog::Permanent(id, false))
        }
    }
    fn inspector(&mut self, ui: &mut Ui, t: &Tree) {
        if !self.extra.is_empty() {
            return self.batch_inspector(ui, t);
        }
        let id = self.selected;
        let n = t.node(id);
        let path = t.path(id).display().to_string();
        let linked = n.hint == Hint::Worktree;
        let blocked = actions::blocked(t, id);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if linked {
                    icon::GIT_BRANCH
                } else {
                    file_icon(n.is_dir())
                })
                .size(21.)
                .color(GREEN),
            );
            let w = ui.available_width();
            let (r, _) = ui.allocate_exact_size(vec2((w - 340.).max(120.), 23.), Sense::hover());
            label(
                ui.painter(),
                r.left_center(),
                r.width(),
                n.name.to_string_lossy(),
                bold(17.),
                INK,
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 18.;
                let size = if self.hidden.includes_hidden(id) {
                    format!("{} total", bytes(n.size))
                } else {
                    bytes(n.size)
                };
                ui.label(title(size, 17.));
                ui.label(note(date(n.modified)));
                if n.is_dir() {
                    ui.label(note(format!("{} files", count(t.counts(id).0))));
                }
            });
        });
        ui.add(Label::new(note(&path)).truncate())
            .on_hover_text(&path);
        ui.horizontal_wrapped(|ui| {
            if n.is_dir()
                && id != self.folder
                && btn(ui, format!("{}  Zoom", icon::CORNERS_OUT)).clicked()
            {
                self.navigate(id)
            }
            if btn(ui, format!("{}  Open", icon::ARROW_SQUARE_OUT)).clicked() {
                self.result(actions::open_path(&t.path(id)))
            }
            if btn(ui, format!("{}  Reveal", icon::FOLDER_OPEN)).clicked() {
                self.result(actions::reveal(&t.path(id)))
            }
            if tool(ui, icon::COPY, "Copy path", true).clicked() {
                ui.ctx().copy_text(path)
            }
            #[cfg(windows)]
            if diskmiser::bin::containing(&t.path(id)).is_some() {
                if primary(ui, format!("{}  Review Recycle Bin", icon::TRASH)).clicked() {
                    self.review_bin(t, &[id]);
                }
                return;
            }
            if linked {
                if primary(ui, format!("{}  Git review", icon::GIT_BRANCH)).clicked() {
                    self.inspect(id)
                }
            } else {
                ui.add_enabled_ui(blocked.is_none(), |ui| {
                    if btn(ui, format!("{}  Move", icon::EXPORT)).clicked() {
                        self.request_move(t, id)
                    }
                    if warning(ui, format!("{}  Trash", icon::TRASH)).clicked() {
                        self.request_trash(t, id)
                    }
                })
                .response
                .on_disabled_hover_text(blocked.unwrap_or_default());
            }
            if btn(ui, format!("{}  Ask AI", icon::SPARKLE)).clicked() {
                self.ask(t, id)
            }
        });
        if n.hint != Hint::None {
            ui.label(
                RichText::new(format!("{}  {}", icon::LIGHTBULB, n.hint.reason()))
                    .color(AMBER)
                    .size(13.),
            );
        } else {
            ui.add(Label::new(note("Ctrl+click to select multiple items. Double-click a folder to zoom. Right-click for actions.")).truncate());
        }
    }
}
