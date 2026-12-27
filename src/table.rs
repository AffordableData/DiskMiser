use super::*;
use diskmiser::scan::{Id, bytes};
use eframe::egui::*;
use egui_phosphor::regular as icon;
use theme::*;
impl App {
    pub(super) fn check_controls(&mut self, ui: &mut Ui, t: &Tree) {
        ui.add_space(8.);
        let ids = self.rows(t);
        let ready = ids.iter().filter(|&&id| self.git.ready(id)).count();
        let done = ids
            .iter()
            .filter(|id| self.git.done.contains_key(id))
            .count();
        let total = ids.len();
        ui.label(note(format!("{done} checked   •   {ready} eligible")));
        ui.label(note(
            "Git checks run locally. Review each checkout before marking it for removal.",
        ));
        if self.git.busy() {
            ui.horizontal(|ui| {
                ui.spinner();
                if btn(ui, "Stop after this check").clicked() {
                    self.git.pending.clear()
                }
            });
        } else if total != 0
            && !self.filter.eligible
            && primary(ui, format!("{}  Check {total} with Git", icon::GIT_BRANCH)).clicked()
        {
            for id in self.rows(t).to_vec() {
                self.git.enqueue(id)
            }
        }
        if !self.git.chosen.is_empty() {
            ui.separator();
            let mut chosen: Vec<Id> = self.git.chosen.iter().copied().collect();
            chosen.sort_unstable();
            let size = chosen.iter().map(|id| t.node(*id).size).sum();
            ui.label(title(
                format!("{} marked   •   {}", chosen.len(), bytes(size)),
                15.,
            ));
            if warning(ui, "Review removal…").clicked() {
                self.dialog = Some(Dialog::Remove(chosen, false))
            }
            if ui.link("Clear selection").clicked() {
                self.git.chosen.clear()
            }
        }
    }
    pub(super) fn table_view(&mut self, ui: &mut Ui, t: &Tree) {
        let work = self.view == View::Worktrees;
        let len = self.rows(t).len();
        let width = ui.available_width() - 14.;
        let status = width - if work { 166. } else { 150. };
        let size = status - 99.;
        let left = if work { 38. } else { 12. };
        let (header, res) = ui.allocate_exact_size(vec2(width, 27.), Sense::click());
        let text = |x: f32, w: f32, s: &str| {
            label(
                ui.painter(),
                header.left_center() + vec2(x, 0.),
                w,
                s,
                bold(13.),
                SECOND,
            )
        };
        text(left, size - left, "Name");
        text(
            size,
            92.,
            if self.filter.oldest {
                "Size"
            } else if self.small_first {
                "Size  ↑"
            } else {
                "Size  ↓"
            },
        );
        text(status, 148., if work { "Git review" } else { "Modified" });
        if res.on_hover_text("Reverse size order").clicked() {
            if self.filter.oldest {
                self.filter.oldest = false;
                self.filter.invalidate();
                self.small_first = false;
                return;
            }
            self.small_first = !self.small_first
        }
        if len == 0 {
            ui.add_space(20.);
            ui.label(note(if work {
                "No matching Git checkout markers. Scan a directory containing linked worktrees."
            } else {
                "No matching items."
            }));
            return;
        }
        let salt = (
            "table",
            self.folder,
            self.view as u8,
            self.small_first,
            self.filter.text.clone(),
        );
        let mut action = None;
        ui.spacing_mut().item_spacing.y = 1.;
        ScrollArea::vertical()
            .id_salt(salt)
            .auto_shrink([false, false])
            .show_rows(ui, 50., len, |ui, range| {
                for i in range {
                    let idx = if self.small_first { len - 1 - i } else { i };
                    let Some(&id) = self.rows(t).get(idx) else {
                        break;
                    };
                    let n = t.node(id);
                    let (r, _) = ui.allocate_exact_size(vec2(width, 50.), Sense::hover());
                    let main = Rect::from_min_max(
                        r.min + vec2(if work { 33. } else { 0. }, 0.),
                        pos2(if work { r.left() + status } else { r.right() }, r.bottom()),
                    );
                    let res = ui.interact(main, ui.id().with(("row", id)), Sense::click());
                    let p = ui.painter().clone();
                    p.rect_filled(
                        r,
                        4.,
                        if self.live.flash(id) > 0. {
                            blend(PAPER, Color32::from_rgb(255, 222, 102), self.live.flash(id))
                        } else if self.is_selected(id) {
                            MINT
                        } else if res.hovered() {
                            blend(LINE, PAPER, 0.45)
                        } else {
                            PAPER
                        },
                    );
                    if work && self.git.ready(id) && id != 0 && !t.incomplete(id) {
                        let mut tick = self.git.chosen.contains(&id);
                        let check =
                            Rect::from_min_size(r.left_center() + vec2(9., -12.), vec2(22., 24.));
                        if ui
                            .place(check, Checkbox::without_text(&mut tick))
                            .on_hover_text("Mark for removal")
                            .changed()
                        {
                            if tick {
                                self.git.chosen.insert(id);
                            } else {
                                self.git.chosen.remove(&id);
                            }
                        }
                    }
                    let at = r.left_center();
                    let name = at + vec2(left, -9.);
                    p.text(
                        name,
                        Align2::LEFT_CENTER,
                        if work {
                            icon::GIT_BRANCH
                        } else {
                            file_icon(n.is_dir())
                        },
                        FontId::proportional(17.),
                        GREEN,
                    );
                    label(
                        &p,
                        name + vec2(23., 0.),
                        size - left - 32.,
                        n.name.to_string_lossy(),
                        bold(14.),
                        INK,
                    );
                    let check = self.git.done.get(&id);
                    let subtitle = if let Some(Ok(rv)) = check {
                        format!("{}   •   {}", rv.branch, rv.summary)
                    } else if work {
                        format!("Folder modified {}", scan::date(n.modified))
                    } else if self.view == View::Cleanup {
                        n.hint.reason().into()
                    } else {
                        t.path(n.parent).display().to_string()
                    };
                    label(
                        &p,
                        at + vec2(left + 23., 10.),
                        size - left - 32.,
                        subtitle,
                        FontId::proportional(12.),
                        SECOND,
                    );
                    label(
                        &p,
                        at + vec2(size, 0.),
                        91.,
                        bytes(self.hidden.size(t, id)),
                        bold(13.),
                        INK,
                    );
                    if work {
                        let running = self.git.running.as_ref().is_some_and(|v| v.0 == id);
                        let (s, color) = if running {
                            ("Checking…", SECOND)
                        } else if self.git.ready(id) {
                            ("Review eligible", GREEN)
                        } else if check.is_some() {
                            ("View blockers", AMBER)
                        } else if self.git.pending.contains(&id) {
                            ("Queued", SECOND)
                        } else {
                            ("Check with Git", INK)
                        };
                        let b = Rect::from_min_size(at + vec2(status, -16.), vec2(144., 32.));
                        if ui
                            .place(b, Button::new(title(s, 13.).color(color)))
                            .clicked()
                        {
                            self.extra.clear();
                            self.selected = id;
                            self.inspect(id);
                        }
                    } else {
                        label(
                            &p,
                            at + vec2(status, 0.),
                            146.,
                            scan::date(n.modified),
                            FontId::proportional(13.),
                            SECOND,
                        )
                    }
                    if res.clicked() || res.secondary_clicked() {
                        action = Some((
                            id,
                            res.double_clicked() && !Self::additive(&res) && n.is_dir(),
                            res.clone(),
                        ))
                    }
                    res.on_hover_text(t.path(id).display().to_string())
                        .context_menu(|ui| self.context(ui, t, id));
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
}
