use crate::theme::*;
use diskmiser::scan::{Hint, Id, Tree, bytes, date};
use eframe::egui::*;
use egui_phosphor::regular as icon;

// Lay each row along the short side while adding the next tile improves
// the worst aspect ratio. Input is descending by size.
fn squarify(mut rect: Rect, weights: &[u64]) -> Vec<Rect> {
    let mut out = Vec::with_capacity(weights.len());
    let mut sum = weights.iter().map(|v| *v as f64).sum::<f64>();
    let mut i = 0;
    while i < weights.len() && sum > 0. && rect.is_positive() {
        let vertical = rect.width() > rect.height();
        let side = rect.width().min(rect.height()) as f64;
        let ratio = side * side * sum / rect.area() as f64;
        let mut best = f64::INFINITY;
        let mut row = 0.;
        let mut end = i;
        for (k, w) in weights.iter().enumerate().skip(i) {
            if *w == 0 {
                break;
            }
            let next = row + *w as f64;
            let worst =
                (ratio * weights[i] as f64 / (next * next)).max(next * next / (ratio * *w as f64));
            if worst > best {
                break;
            }
            best = worst;
            row = next;
            end = k + 1;
        }
        if end == i {
            break;
        }
        let primary = if vertical { rect.left() } else { rect.top() };
        let edge = primary + rect.width().max(rect.height()) * (row / sum) as f32;
        let mut offset = if vertical { rect.top() } else { rect.left() };
        for w in &weights[i..end] {
            let next = offset + (side * *w as f64 / row) as f32;
            out.push(if vertical {
                Rect::from_min_max(pos2(primary, offset), pos2(edge, next))
            } else {
                Rect::from_min_max(pos2(offset, primary), pos2(next, edge))
            });
            offset = next;
        }
        if vertical {
            rect.min.x = edge
        } else {
            rect.min.y = edge
        }
        i = end;
        sum -= row;
    }
    out
}
struct Map<'a> {
    hidden: &'a crate::hidden::Hidden,
    live: &'a crate::live::Live,
    p: Painter,
    tree: &'a Tree,
    mouse: Option<Pos2>,
    selected: (Id, &'a std::collections::HashSet<Id>),
    highlight: Option<(Id, Rect)>,
    selection: Vec<Rect>,
    cleanup: bool,
}
impl Map<'_> {
    fn group(&mut self, parent: Id, r: Rect, depth: usize, base: Color32) {
        let ids = self.hidden.children(self.tree, parent);
        let total = self.hidden.size(self.tree, parent);
        if total == 0 || !r.is_positive() {
            return;
        }
        let mut weights = Vec::new();
        let mut remaining = total;
        // Group tiny entries in a single proportional tile. This also
        // bounds the per-frame work for directories with millions of files.
        for &id in ids.iter().take(600) {
            let size = self.hidden.size(self.tree, id);
            if size == 0 || size as f64 / total as f64 * (r.area() as f64) < 190. {
                break;
            }
            weights.push(size);
            remaining = remaining.saturating_sub(size);
        }
        let visible = weights.len();
        if remaining != 0 {
            weights.push(remaining)
        }
        let gap = if depth == 0 { 2. } else { 1. };
        for (idx, rect) in squarify(r, &weights).into_iter().enumerate() {
            let rect = rect.shrink(gap);
            if !rect.is_positive() {
                continue;
            }
            let hover = self.mouse.is_some_and(|pos| rect.contains(pos));
            if idx == visible {
                let c = if depth == 0 {
                    LINE
                } else {
                    blend(base, PAPER, 0.66)
                };
                self.p.rect_filled(rect, 4., c);
                if hover {
                    self.highlight = Some((parent, rect))
                }
                if rect.height() > 18. && rect.width() > 34. {
                    label(
                        &self.p,
                        rect.left_center() + vec2(6., 0.),
                        rect.width() - 12.,
                        format!("{} smaller   {}", ids.len() - visible, bytes(remaining)),
                        FontId::proportional(12.),
                        SECOND,
                    );
                }
                continue;
            }
            let id = ids[idx];
            let flash = self.live.flash(id);
            let n = self.tree.node(id);
            let c = if depth == 0 || r.area() > self.p.clip_rect().area() * 0.62 {
                COLORS[(idx + depth) % COLORS.len()]
            } else {
                blend(
                    base,
                    if idx % 4 == 1 { INK } else { PAPER },
                    [0.19, 0.06, 0.37, 0.09][idx % 4],
                )
            };
            let hinted = n.hint != Hint::None;
            let color = if self.cleanup && !hinted {
                blend(c, BG, 0.55)
            } else {
                c
            };
            let color = blend(color, Color32::from_rgb(255, 218, 74), flash * 0.8);
            let nested = n.is_dir()
                && depth < 4
                && rect.width() >= 97.
                && rect.height() >= 66.
                && self
                    .hidden
                    .children(self.tree, id)
                    .first()
                    .is_some_and(|&first| {
                        self.hidden.size(self.tree, first) as f32
                            / self.hidden.size(self.tree, id) as f32
                            * rect.area()
                            > 340.
                    });
            let radius = if depth == 0 { 7. } else { 3. };
            self.p.rect_filled(
                rect,
                radius,
                if nested {
                    blend(color, PAPER, 0.17)
                } else {
                    blend(color, PAPER, 0.30)
                },
            );
            self.p.rect_stroke(
                rect,
                radius,
                Stroke::new(1f32, blend(color, INK, 0.13)),
                StrokeKind::Inside,
            );
            if flash > 0. {
                self.p.rect_stroke(
                    rect,
                    radius,
                    Stroke::new(2.6f32, blend(color, Color32::from_rgb(211, 96, 0), flash)),
                    StrokeKind::Inside,
                );
            }
            if hover {
                self.highlight = Some((id, rect))
            }
            if id == self.selected.0 || self.selected.1.contains(&id) {
                self.selection.push(rect)
            }
            if hinted && rect.width().min(rect.height()) >= 17. {
                let a = rect.right_top() + vec2(-4., 4.);
                self.p.add(Shape::convex_polygon(
                    vec![a, a - vec2(9., 0.), a + vec2(0., 9.)],
                    AMBER,
                    Stroke::NONE,
                ));
            }
            let w = rect.width();
            if w < 23. || rect.height() < 16. {
                continue;
            }
            let text = n.name.to_string_lossy();
            let size = bytes(self.hidden.size(self.tree, id));
            let pad = if w > 100. { 8. } else { 4. };
            let center = rect.left_center() + vec2(pad, 0.);
            let ink = blend(INK, Color32::BLACK, 0.1);
            if nested {
                let h = if depth == 0 { 29. } else { 24. };
                let at = rect.min + vec2(pad, h * 0.5);
                let right = rect.right() - if hinted { 15. } else { pad };
                let mut width = right - at.x;
                let font = if depth == 0 { 14. } else { 13. };
                if w > 157. {
                    let s = self.p.layout_no_wrap(size, bold(12.), ink);
                    let x = right - s.size().x;
                    width = x - at.x - 6.;
                    self.p.galley(pos2(x, at.y - s.size().y * 0.5), s, ink);
                }
                self.p
                    .text(at, Align2::LEFT_CENTER, icon::FOLDER, bold(15.), ink);
                label(
                    &self.p,
                    at + vec2(19., 0.),
                    width - 19.,
                    text,
                    bold(font),
                    ink,
                );
                let inner =
                    Rect::from_min_max(rect.min + vec2(3., h - 1.), rect.max - vec2(3., 3.));
                self.group(id, inner, depth + 1, color);
            } else if rect.height() >= 40. && w > 54. {
                let large = rect.height() >= 86. && w >= 150.;
                let offset = if large { 12. } else { 9. };
                let left = center - vec2(0., offset);
                let shift = if w > 98. { 19. } else { 0. };
                if shift > 0. {
                    self.p.text(
                        left,
                        Align2::LEFT_CENTER,
                        file_icon(n.is_dir()),
                        FontId::proportional(16.),
                        ink,
                    );
                }
                label(
                    &self.p,
                    left + vec2(shift, 0.),
                    w - 2. * pad - shift,
                    text,
                    bold(if large { 16. } else { 13. }),
                    ink,
                );
                label(
                    &self.p,
                    center + vec2(shift, offset),
                    w - 2. * pad - shift,
                    size,
                    FontId::proportional(if large { 14. } else { 12. }),
                    ink,
                );
            } else {
                label(
                    &self.p,
                    center,
                    w - 2. * pad,
                    text,
                    FontId::proportional(12.),
                    ink,
                )
            }
        }
    }
}
pub fn draw(
    ui: &mut Ui,
    t: &Tree,
    parent: Id,
    selected: (Id, &std::collections::HashSet<Id>),
    cleanup: bool,
    live: &crate::live::Live,
    hidden: &crate::hidden::Hidden,
) -> (Response, Option<Id>) {
    let (r, res) = ui.allocate_exact_size(ui.available_size(), Sense::click());
    let p = ui.painter_at(r);
    if hidden.size(t, parent) == 0 {
        p.text(
            r.center(),
            Align2::CENTER_CENTER,
            "No file data in this folder",
            bold(17.),
            SECOND,
        );
        return (res, None);
    }
    let mut map = Map {
        hidden,
        live,
        p,
        tree: t,
        selected,
        mouse: res.hover_pos(),
        highlight: None,
        selection: Vec::new(),
        cleanup,
    };
    map.group(parent, r, 0, LINE);
    for rect in map.selection {
        let width: f32 = if selected.1.is_empty() { 1.5 } else { 2.5 };
        map.p.rect_stroke(
            rect,
            4.,
            Stroke::new(width + 1.5, PAPER),
            StrokeKind::Inside,
        );
        map.p
            .rect_stroke(rect, 4., Stroke::new(width, INK), StrokeKind::Inside);
    }
    if let Some((id, rect)) = map.highlight {
        map.p
            .rect_stroke(rect, 4., Stroke::new(1f32, GREEN), StrokeKind::Inside);
        let n = t.node(id);
        let res = res
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_ui(|ui| {
                ui.set_max_width(440.);
                ui.label(title(n.name.to_string_lossy(), 15.));
                let shown = hidden.size(t, id);
                let pct = shown as f64 / hidden.size(t, parent) as f64 * 100.;
                ui.label(format!(
                    "{}   •   {pct:.1}% of view   •   {}",
                    bytes(shown),
                    date(n.modified)
                ));
                if hidden.includes_hidden(id) {
                    ui.label(note(format!("{} including hidden items", bytes(n.size))));
                }
                if n.hint != Hint::None {
                    ui.label(RichText::new(n.hint.reason()).color(AMBER));
                }
                ui.label(note(t.path(id).display().to_string()));
            });
        return (res, Some(id));
    }
    (res, None)
}

pub fn preview(ui: &mut Ui, top: &[(String, u64)]) {
    let (r, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let weights: Vec<_> = top.iter().map(|v| v.1).collect();
    let p = ui.painter_at(r);
    for (i, r) in squarify(r, &weights).into_iter().enumerate() {
        let r = r.shrink(2.);
        if !r.is_positive() {
            continue;
        }
        p.rect_filled(r, 6., blend(COLORS[i % COLORS.len()], PAPER, 0.30));
        if r.height() > 26. && r.width() > 52. {
            label(
                &p,
                r.left_center() + vec2(8., 0.),
                r.width() - 16.,
                format!("{}   {}", top[i].0, bytes(top[i].1)),
                bold(14.),
                INK,
            )
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proportional_and_nonoverlapping() {
        for size in [vec2(1100., 400.), vec2(440., 850.), vec2(400., 400.)] {
            let outer = Rect::from_min_size(pos2(31., 17.), size);
            let weights = [62, 15, 9, 7, 3, 2, 1, 1, 0];
            let results = squarify(outer, &weights);
            assert_eq!(results.len(), 8);
            for (i, r) in results.iter().enumerate() {
                assert!(outer.expand(0.1).contains_rect(*r));
                assert!((r.area() / outer.area() - weights[i] as f32 / 100.).abs() < 0.0001);
                for b in &results[..i] {
                    assert!(!r.shrink(0.001).intersects(*b));
                }
            }
        }
    }
}
