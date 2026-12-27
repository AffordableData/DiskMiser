use super::*;
use crate::theme::*;
use eframe::egui::{
    self, Align, Button, Label, Layout, ProgressBar, RichText, ScrollArea, Ui, Window, pos2, vec2,
};
use egui_phosphor::regular as icon;
use scan::bytes;

impl Operations {
    pub(crate) fn toggle_button(&mut self, ui: &mut Ui) {
        let active = self.active();
        let failed = self.jobs.iter().filter(|j| j.failed()).count();
        let (text, color) = if active > 0 {
            (
                format!("{}  Operations  {active}", icon::LIST_CHECKS),
                GREEN,
            )
        } else if failed > 0 {
            (
                format!("{}  Operations  {failed}", icon::WARNING_CIRCLE),
                RED,
            )
        } else {
            (format!("{}  Operations", icon::LIST_CHECKS), INK)
        };
        let mut button = Button::new(title(text, 14.).color(color)).min_size(vec2(0., 33.));
        if self.visible || active > 0 {
            button = button.fill(MINT);
        }
        if ui.add(button).on_hover_text(format!(
            "Show or hide file operations  •  {active} active, {failed} failed\nHiding this window keeps operations running."
        )).clicked() {
            self.visible = !self.visible;
        }
    }

    pub(crate) fn show(&mut self, ctx: &Context) {
        if !self.visible {
            return;
        }
        let area = ctx.content_rect();
        let mut open = true;
        Window::new("Operations")
            .id(egui::Id::new("file_operations"))
            .default_pos(pos2((area.right() - 456.).max(12.), area.top() + 72.))
            .default_width(416.)
            .collapsible(false)
            .resizable(false)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.set_width(416.);
                ui.spacing_mut().item_spacing.y = 4.;
                if self.close_pending {
                    ui.horizontal(|ui| {
                        ui.label(
                            note("DiskMiser will exit when all operations finish.").color(AMBER),
                        );
                        if btn(ui, "Keep open").clicked() {
                            self.close_pending = false;
                        }
                    });
                }
                if self.jobs.is_empty() {
                    ui.label(note(
                        "No operations yet. File changes and ZIP progress appear here.",
                    ));
                    return;
                }
                let active = self.active();
                let running = self.jobs.iter().filter(|job| job.running()).count();
                let finished = self.jobs.len() - active;
                ui.horizontal(|ui| {
                    let status = if active == 0 {
                        format!("{finished} finished")
                    } else {
                        format!("{running} running   •   {} waiting", active - running)
                    };
                    ui.label(title(status, 14.).color(if active > 0 { GREEN } else { SECOND }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if finished > 0 && btn(ui, "Clear finished").clicked() {
                            self.jobs.retain(Operation::active);
                        }
                        if btn(ui, "Hide")
                            .on_hover_text("Keep working in the background")
                            .clicked()
                        {
                            self.visible = false;
                        }
                    });
                });
                let mut list = ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height((area.height() - 230.).clamp(160., 530.));
                if std::mem::take(&mut self.scroll_to_latest) {
                    list = list.vertical_scroll_offset(0.);
                }
                let mut dismiss = None;
                list.show(ui, |ui| {
                    // Keep the ongoing operations in view as short jobs finish.
                    // Show the most recent refusal immediately, even with a long queue.
                    let latest = self.next;
                    let mut rows = self.jobs.iter_mut().rev().collect::<Vec<_>>();
                    rows.sort_by_key(|job| !(job.active() || job.number == latest && job.failed()));
                    for job in rows {
                        ui.push_id(job.number, |ui| {
                            ui.separator();
                            if job.row(ui) {
                                dismiss = Some(job.number);
                            }
                        });
                    }
                });
                if let Some(n) = dismiss {
                    self.jobs.retain(|j| j.number != n);
                }
            });
        self.visible &= open;
    }
}

impl Operation {
    fn row(&mut self, ui: &mut Ui) -> bool {
        let mut dismiss = false;
        let (symbol, action) = match self.kind {
            Kind::Zip { recycle: false } => (icon::FILE_ZIP, "ZIP"),
            Kind::Zip { recycle: true } => (icon::FILE_ZIP, "ZIP and trash"),
            Kind::Move => (icon::FOLDER_SIMPLE, "Move"),
            Kind::Permanent => (icon::TRASH, "Delete permanently"),
            Kind::Trash => (icon::TRASH, "Trash"),
            Kind::Empty => (icon::TRASH, "Empty Recycle Bin"),
            #[cfg(windows)]
            Kind::Purge => (icon::TRASH, "Delete selected recycled items"),
            Kind::Worktrees => (icon::GIT_BRANCH, "Remove worktrees"),
        };
        let name = self
            .source
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let path = self.source.display().to_string();
        ui.horizontal(|ui| {
            ui.label(RichText::new(symbol).size(20.).color(if self.failed() {
                RED
            } else {
                GREEN
            }));
            let width = (ui.available_width() - 90.).max(110.);
            ui.allocate_ui_with_layout(
                vec2(width, 26.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add(
                        Label::new(title(format!("#{}  {action}  ·  {name}", self.number), 15.))
                            .truncate(),
                    )
                    .on_hover_text(&path);
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if self.can_cancel() && btn(ui, "Cancel").clicked() {
                    self.cancel();
                } else if !self.active() {
                    dismiss = tool(ui, icon::X, "Dismiss this result", true).clicked();
                    if !self.duration.is_zero() {
                        ui.label(note(format!("{:.1} s", self.duration.as_secs_f32())));
                    }
                }
            });
        });
        ui.add(Label::new(note(&path)).truncate())
            .on_hover_text(&path);
        match &self.state {
            State::Preparing(_) => {
                ui.label(note("Preparing selection…"));
            }
            State::Queued(_) => {
                ui.label(note("Waiting for a free slot").color(AMBER));
            }
            State::Running(_) => {
                if let Some(p) = &self.archive {
                    self.progress(ui, p);
                } else if let Some(p) = &self.deletion {
                    self.delete_progress(ui, p);
                } else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(note(format!(
                            "Checking and applying changes…   {:.1} s",
                            self.started.elapsed().as_secs_f32()
                        )));
                    });
                }
            }
            State::Finished(Ok(msg)) => {
                ui.add(Label::new(note(msg).color(GREEN)).wrap());
            }
            State::Finished(Err(msg)) => {
                ui.add(Label::new(note(msg).color(RED)).wrap());
            }
            State::Canceled(msg) => {
                ui.add(Label::new(note(msg).color(AMBER)).wrap());
            }
        }
        ui.add_space(4.);
        dismiss
    }

    fn delete_progress(&self, ui: &mut Ui, progress: &actions::DeleteProgress) {
        use actions::DeleteStage;
        let (stage, done, total) = progress.snapshot();
        let elapsed = self.started.elapsed().as_secs_f64();
        let (pass, label) = match stage {
            DeleteStage::Verifying => (0, "Verifying selection"),
            DeleteStage::Checking => (1, "Checking contents"),
            DeleteStage::Deleting => (2, "Deleting permanently"),
            DeleteStage::Recycling => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(note(format!("Moving to trash…   {elapsed:.1} s")));
                });
                return;
            }
        };
        let permanent = self.kind == Kind::Permanent;
        let steps = if permanent { 3 } else { 1 };
        let work = pass * total + done;
        let all = steps * total.max(1);
        let fraction = work as f32 / all as f32;
        let suffix = if permanent { "overall" } else { "checked" };
        ui.horizontal(|ui| {
            ui.label(title(label, 14.));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(title(format!("{}% {suffix}", 100 * work / all), 14.).color(GREEN));
            });
        });
        ui.add(ProgressBar::new(fraction).desired_height(7.).fill(GREEN));
        let unit = if total == 1 { "item" } else { "items" };
        let prefix = if permanent {
            format!("Pass {} of 3   •   ", pass + 1)
        } else {
            String::new()
        };
        ui.label(note(format!(
            "{prefix}{} of {} {unit}   •   {elapsed:.1} s",
            crate::views::count(done),
            crate::views::count(total)
        )));
    }

    fn progress(&self, ui: &mut Ui, p: &Progress) {
        let stage = *p.phase.lock().unwrap();
        let status = match stage {
            _ if p.cancel.load(Relaxed) => "Canceling…",
            Stage::Preparing => "Preparing archive…",
            Stage::Creating => "Creating ZIP",
            Stage::Finishing => "Finishing ZIP",
            Stage::Verifying => "Verifying ZIP against source",
            Stage::Rechecking => "Rechecking source before trash…",
            Stage::Recycling => "Moving original to trash…",
        };
        if !matches!(stage, Stage::Creating | Stage::Finishing | Stage::Verifying) {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(title(status, 14.));
            });
            return;
        }
        let done = p.done.load(Relaxed);
        let total = p.total.load(Relaxed);
        let files = p.files.load(Relaxed);
        let total_files = p.total_files.load(Relaxed);
        let fraction = if total > 0 {
            done as f32 / total as f32
        } else {
            files as f32 / total_files.max(1) as f32
        };
        let pass = u64::from(stage == Stage::Verifying);
        let current = done.saturating_sub(pass * (total / 2)).min(total / 2);
        let count = files
            .saturating_sub(pass * (total_files / 2))
            .min(total_files / 2);
        let elapsed = self.started.elapsed().as_secs_f64();
        let rate = (done as f64 / elapsed.max(0.1)) as u64;
        ui.horizontal(|ui| {
            ui.label(title(status, 14.));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(title(format!("{:.0}% overall", fraction * 100.), 14.).color(GREEN));
            });
        });
        ui.add(ProgressBar::new(fraction).desired_height(7.).fill(GREEN));
        ui.label(note(format!(
            "Pass {} of 2   •   {} of {}   •   {count} of {} files",
            pass + 1,
            bytes(current),
            bytes(total / 2),
            total_files / 2
        )));
        ui.label(note(format!(
            "{}/s average   •   {elapsed:.1} s elapsed",
            bytes(rate)
        )));
    }
}
