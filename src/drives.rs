use super::*;
use eframe::egui::*;
use egui_phosphor::regular as icon;
use std::path::Path;
use theme::*;

struct Drive {
    path: PathBuf,
    name: String,
    capacity: Option<(u64, u64)>,
    pending: bool,
}
#[derive(Default)]
pub struct Drives {
    list: Vec<Drive>,
    last: Option<Instant>,
    results: Option<Receiver<Drive>>,
}
#[cfg(windows)]
fn name(path: &Path) -> String {
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::null_mut;
    let root: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut label = [0u16; 262];
    // SAFETY: a drive root terminated by NUL, a writable label buffer and
    // null pointers for the remaining optional outputs.
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW(
            root.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            null_mut(),
            null_mut(),
            null_mut(),
            null_mut(),
            0,
        )
    };
    let n = label.iter().position(|&x| x == 0).unwrap_or(label.len());
    if ok != 0 && n > 0 {
        String::from_utf16_lossy(&label[..n])
    } else {
        "Local drive".into()
    }
}
#[cfg(not(windows))]
fn name(path: &Path) -> String {
    path.file_name().map_or_else(
        || "System volume".into(),
        |n| n.to_string_lossy().into_owned(),
    )
}
impl Drives {
    fn refresh(&mut self) {
        self.last = Some(Instant::now());
        let (tx, rx) = mpsc::channel();
        let mut next = Vec::new();
        for path in actions::drives() {
            let old = self.list.iter().find(|d| d.path == path);
            next.push(Drive {
                path: path.clone(),
                capacity: old.and_then(|d| d.capacity),
                name: old.map_or_else(|| "Drive".into(), |d| d.name.clone()),
                pending: true,
            });
            let tx = tx.clone();
            thread::spawn(move || {
                let capacity = fs2::available_space(&path)
                    .ok()
                    .zip(fs2::total_space(&path).ok())
                    .filter(|&(_, total)| total > 0);
                let name = if capacity.is_some() {
                    name(&path)
                } else {
                    "Unavailable".into()
                };
                let _ = tx.send(Drive {
                    path,
                    name,
                    capacity,
                    pending: false,
                });
            });
        }
        self.list = next;
        self.results = Some(rx);
    }
    fn update(&mut self, ctx: &Context) {
        if self
            .last
            .is_none_or(|t| t.elapsed() > Duration::from_secs(15))
            && !self.list.iter().any(|d| d.pending)
        {
            self.refresh()
        }
        if let Some(rx) = &self.results {
            for row in rx.try_iter() {
                if let Some(item) = self.list.iter_mut().find(|d| d.path == row.path) {
                    *item = row
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(
            if self.list.iter().any(|d| d.pending) {
                160
            } else {
                2000
            },
        ));
    }
}
fn ratio(free: u64, total: u64) -> f32 {
    (free as f64 / total.max(1) as f64).clamp(0., 1.) as f32
}
fn row(ui: &mut Ui, d: &Drive) -> bool {
    let ready = d.capacity.is_some();
    let sense = if ready {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 86.), sense);
    let hover = ready && response.hovered();
    let p = ui.painter_at(r);
    p.rect_filled(
        r,
        10.,
        if hover {
            blend(PAPER, MINT, 0.28)
        } else {
            PAPER
        },
    );
    p.rect_stroke(
        r,
        10.,
        Stroke::new(1f32, if hover { GREEN } else { LINE }),
        StrokeKind::Inside,
    );
    let mid = r.left_center();
    let end = r.right_center();
    let ic = mid + vec2(40., 0.);
    let fraction = d.capacity.map(|(free, total)| ratio(free, total));
    let (fg, bar) = match fraction {
        Some(x) if x < 0.1 => (RED, Color32::from_rgb(222, 89, 76)),
        Some(x) if x < 0.2 => (AMBER, Color32::from_rgb(230, 151, 47)),
        Some(_) => (GREEN, Color32::from_rgb(24, 158, 145)),
        None => (SECOND, LINE),
    };
    p.rect_filled(
        Rect::from_center_size(ic, Vec2::splat(43.)),
        10.,
        blend(fg, PAPER, 0.9),
    );
    p.text(
        ic,
        Align2::CENTER_CENTER,
        icon::HARD_DRIVE,
        FontId::proportional(24.),
        fg,
    );
    label(&p, mid + vec2(76., -11.), 164., &d.name, bold(17.), INK);
    label(
        &p,
        mid + vec2(76., 12.),
        164.,
        d.path.display().to_string(),
        FontId::proportional(14.),
        SECOND,
    );
    let from = mid + vec2(251., -12.);
    let to = end - vec2(259., 0.);
    let w = (to.x - from.x).max(30.);
    if let Some((available, total)) = d.capacity {
        let share = ratio(available, total);
        let meter = Rect::from_min_size(from, vec2(w, 9.));
        p.rect_filled(meter, 5., LINE);
        p.rect_filled(
            Rect::from_min_size(from, vec2(w * (1. - share), 9.)),
            5.,
            bar,
        );
        label(
            &p,
            from + vec2(0., 25.),
            w,
            format!("{} free of {}", scan::bytes(available), scan::bytes(total)),
            FontId::proportional(13.),
            SECOND,
        );
        p.text(
            end - vec2(128., 0.),
            Align2::RIGHT_CENTER,
            format!("{:.1}% free", share * 100.),
            bold(18.),
            fg,
        );
    } else {
        label(
            &p,
            from + vec2(0., 12.),
            w + 90.,
            if d.pending {
                "Checking capacity…"
            } else {
                "Free space unavailable"
            },
            FontId::proportional(14.),
            SECOND,
        );
        if d.pending {
            ui.put(
                Rect::from_center_size(end - vec2(62., 0.), Vec2::splat(18.)),
                Spinner::new(),
            );
        } else {
            p.text(
                end - vec2(20., 0.),
                Align2::RIGHT_CENTER,
                "Offline",
                bold(14.),
                SECOND,
            );
        }
        return false;
    }
    let button = Rect::from_center_size(end - vec2(62., 0.), vec2(88., 36.));
    p.rect_filled(button, 7., if hover { GREEN } else { MINT });
    p.text(
        button.center(),
        Align2::CENTER_CENTER,
        format!("Scan  {}", icon::ARROW_RIGHT),
        bold(14.),
        if hover { PAPER } else { GREEN },
    );
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(format!("Scan {}", d.path.display()))
        .clicked()
}
impl App {
    pub(super) fn welcome(&mut self, ctx: &Context) {
        self.drives.update(ctx);
        CentralPanel::default().frame(Frame::new().fill(BG)).show(ctx, |ui| {
            let w = (ui.available_width() - 54.).min(926.);
            let h = (212. + self.drives.list.len() as f32 * 96.).min(ui.available_height() - 28.);
            let rect = Rect::from_center_size(ui.max_rect().center(), vec2(w, h));
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                ui.horizontal(|ui| {
                    ui.label(title("Storage overview", 30.));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if btn(ui, format!("{}  Refresh drives", icon::ARROW_CLOCKWISE)).clicked() {
                            self.drives.refresh()
                        }
                    });
                });
                ui.label(note("Bars show used space. Select a drive to explore it, or scan a specific folder."));
                ui.add_space(12.);
                let mut chosen = None;
                ScrollArea::vertical().id_salt("drive-list").auto_shrink([false, true]).max_height(h - 178.).show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 10.;
                    for d in &self.drives.list {
                        if row(ui, d) {
                            chosen = Some(d.path.clone())
                        }
                    }
                });
                if let Some(p) = chosen {
                    self.start(p, false)
                }
                ui.add_space(14.);
                ui.horizontal(|ui| {
                    if primary(ui, format!("{}  Choose folder", icon::FOLDER_OPEN)).clicked() {
                        self.pick()
                    }
                    if let Some(home) = std::env::home_dir() {
                        if btn(ui, format!("{}  Downloads", icon::DOWNLOAD_SIMPLE)).clicked() {
                            self.start(home.join("Downloads"), false)
                        }
                        if btn(ui, format!("{}  Home folder", icon::HOUSE)).clicked() {
                            self.start(home, false)
                        }
                    }
                    if self.tree.is_some() && btn(ui, format!("{}  Back to scan", icon::ARROW_LEFT)).clicked() {
                        self.home = false
                    }
                });
                if !self.message.is_empty() {
                    ui.label(note(&self.message));
                }
            });
        });
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn free_percentage_is_bounded() {
        assert_eq!(super::ratio(4, 16), 0.25);
        assert_eq!(super::ratio(0, 0), 0.);
        assert_eq!(super::ratio(6, 4), 1.);
    }
}
