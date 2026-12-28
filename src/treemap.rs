use crate::theme::*;
use diskmiser::scan::{Hint, Id, Tree, bytes, date};
use eframe::egui::{Id as TileKey, *};
use egui_phosphor::regular as icon;
use std::ffi::OsStr;

// Keep only colors encountered in this view. A live patch can reuse scan IDs,
// so derive each key from its parent's key and its original filesystem name.
#[derive(Default)]
pub struct Palette {
    view: Option<TileKey>,
    groups: IdMap<IdMap<Color32>>,
}

impl Palette {
    pub fn view(&mut self, tree: &Tree, mut folder: Id) -> TileKey {
        let mut key = TileKey::new(&tree.root);
        while folder != 0 {
            let node = tree.node(folder);
            key = key.with(&node.name);
            folder = node.parent;
        }
        if self.view != Some(key) {
            self.view = Some(key);
            self.groups.clear();
        }
        key
    }

    pub fn color(
        &mut self,
        parent: TileKey,
        name: &OsStr,
        depth: usize,
        base: Option<Color32>,
    ) -> (TileKey, Color32) {
        let key = parent.with(name);
        let siblings = self.groups.entry(parent).or_default();
        let slot = siblings.len();
        let color = *siblings.entry(key).or_insert_with(|| match base {
            None => COLORS[(slot + depth) % COLORS.len()],
            Some(base) => blend(
                base,
                if slot % 4 == 1 { INK } else { PAPER },
                [0.19, 0.06, 0.37, 0.09][slot % 4],
            ),
        });
        (key, color)
    }
}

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
    live: &'a mut crate::live::Live,
    p: Painter,
    tree: &'a Tree,
    mouse: Option<Pos2>,
    selected: (Id, &'a std::collections::HashSet<Id>),
    highlight: Option<(Id, Rect)>,
    selection: Vec<Rect>,
    cleanup: bool,
}
impl Map<'_> {
    fn group(&mut self, parent: Id, parent_key: TileKey, r: Rect, depth: usize, base: Color32) {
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
            let tint = depth != 0 && r.area() <= self.p.clip_rect().area() * 0.62;
            let (key, c) =
                self.live
                    .palette
                    .color(parent_key, &n.name, depth, tint.then_some(base));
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
                if n.is_dir() {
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
                // Never bake the temporary flash or cleanup overlay into a child's color.
                self.group(id, key, inner, depth + 1, c);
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
    live: &mut crate::live::Live,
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
    let view = live.palette.view(t, parent);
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
    map.group(parent, view, r, 0, LINE);
    for &rect in &map.selection {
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
    let anchor = tip_anchor(&res, map.highlight);
    if let Some((id, rect)) = map.highlight {
        map.p
            .rect_stroke(rect, 4., Stroke::new(1f32, GREEN), StrokeKind::Inside);
        if let Some(anchor) = anchor {
            let bounds = r.intersect(map.p.clip_rect());
            // Paint above the map without adding a widget that intercepts clicks.
            let painter = ui
                .ctx()
                .layer_painter(LayerId::new(Order::Tooltip, res.id))
                .with_clip_rect(bounds);
            let frame = Frame::popup(ui.style());
            let room = bounds.shrink(6.) - frame.total_margin();
            if room.width() > 24. && room.height() >= 22. {
                let text = map.tip_text(parent, id, room.size());
                let content = tip_rect(room, anchor, text.size());
                painter.add(frame.paint(content));
                painter.galley(content.min, text, INK);
            }
        }
        return (res.on_hover_cursor(CursorIcon::PointingHand), Some(id));
    }
    (res, None)
}

// Keep a click anchored on its tile until the pointer leaves it. A plain
// hover still uses egui's normal delay, including after scrolling.
fn tip_anchor(res: &Response, hit: Option<(Id, Rect)>) -> Option<Pos2> {
    let key = res.id.with("tile-click");
    if hit.is_none()
        || res.secondary_clicked()
        || res.double_clicked()
        || Popup::is_any_open(&res.ctx)
    {
        res.ctx.data_mut(|d| d.remove::<(Id, Pos2)>(key));
        return None;
    }
    let (id, tile) = hit?;
    if res.clicked()
        && let Some(pos) = res.interact_pointer_pos()
    {
        res.ctx.data_mut(|d| d.insert_temp(key, (id, pos)));
        return Some(pos);
    }
    if let Some((old, pos)) = res.ctx.data(|d| d.get_temp::<(Id, Pos2)>(key)) {
        if old == id && tile.contains(pos) {
            return Some(pos);
        }
        res.ctx.data_mut(|d| d.remove::<(Id, Pos2)>(key));
    }
    res.hover_pos()
        .filter(|_| Tooltip::should_show_tooltip(res, false))
}

fn tip_rect(room: Rect, anchor: Pos2, size: Vec2) -> Rect {
    let mut origin = anchor + vec2(20., 26.);
    for axis in 0..2 {
        if origin[axis] + size[axis] > room.max[axis] {
            origin[axis] = anchor[axis] - 20. - size[axis];
        }
        origin[axis] = origin[axis].clamp(
            room.min[axis],
            (room.max[axis] - size[axis]).max(room.min[axis]),
        );
    }
    Rect::from_min_size(origin, size)
}

impl Map<'_> {
    fn tip_text(&self, parent: Id, id: Id, room: Vec2) -> std::sync::Arc<Galley> {
        let n = self.tree.node(id);
        let shown = self.hidden.size(self.tree, id);
        let pct = shown as f64 / self.hidden.size(self.tree, parent) as f64 * 100.;
        let mut job = text::LayoutJob::default();
        job.wrap.max_width = room.x.min(440.);
        job.wrap.max_rows = (room.y / 22.).floor() as usize;
        let mut line = |s: &str, font, color| {
            let mut format = TextFormat::simple(font, color);
            format.line_height = Some(22.);
            job.append(s, 0., format);
        };
        line(&n.name.to_string_lossy(), bold(15.), INK);
        line(
            &format!(
                "\n{}   •   {pct:.1}% of view   •   {}",
                bytes(shown),
                date(n.modified)
            ),
            FontId::proportional(14.),
            INK,
        );
        if self.hidden.includes_hidden(id) {
            line(
                &format!("\n{} including hidden items", bytes(n.size)),
                FontId::proportional(13.),
                SECOND,
            );
        }
        if n.hint != Hint::None {
            line(
                &format!("\n{}", n.hint.reason()),
                FontId::proportional(14.),
                AMBER,
            );
        }
        line(
            &format!("\n{}", self.tree.path(id).display()),
            FontId::proportional(13.),
            SECOND,
        );
        self.p.layout_job(job)
    }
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
    fn live_reordering_preserves_folder_and_nested_colors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(dir.path()).unwrap();
        let folder = root.join("album");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("song"), [0; 800]).unwrap();
        std::fs::write(folder.join("cover"), [0; 400]).unwrap();
        std::fs::write(root.join("intro"), [0; 200]).unwrap();
        let ctl = diskmiser::scan::Control::default();
        let mut tree = diskmiser::scan::scan(&root, &ctl).unwrap();
        let mut live = crate::live::Live::default();
        let ctx = Context::default();
        crate::theme::configure(&ctx);
        let render = |tree: &Tree, live: &mut crate::live::Live| {
            let frame = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1200., 700.))),
                    ..Default::default()
                },
                |ctx| {
                    CentralPanel::default().show(ctx, |ui| {
                        draw(
                            ui,
                            tree,
                            0,
                            (0, &Default::default()),
                            false,
                            live,
                            &Default::default(),
                        );
                    });
                },
            );
            let mut fill = Color32::TRANSPARENT;
            let mut colors = std::collections::HashMap::new();
            for shape in frame.shapes {
                match shape.shape {
                    Shape::Rect(r) if r.fill != Color32::TRANSPARENT => fill = r.fill,
                    Shape::Text(t) => {
                        colors.insert(t.galley.job.text.clone(), fill);
                    }
                    _ => {}
                }
            }
            ["album", "song", "cover"].map(|name| colors[name])
        };
        let before = render(&tree, &mut live);
        assert_ne!(before[1], before[2]);
        // Replace the subtree, reverse both size rankings and cross the
        // threshold where children would normally switch to tinted colors.
        std::fs::remove_file(root.join("intro")).unwrap();
        std::fs::write(root.join("movie"), [0; 3000]).unwrap();
        std::fs::write(folder.join("cover"), [0; 1200]).unwrap();
        let patch = tree.prepare(&[folder], true, &ctl).unwrap();
        tree.apply(patch);
        assert_eq!(tree.node(tree.children(0)[0]).size, 3000);
        assert_eq!(before, render(&tree, &mut live));
        live.pause();
        assert_eq!(before, render(&tree, &mut live));
        let key = live.palette.view(&tree, 0);
        let accent = live.palette.color(key, OsStr::new("album"), 0, None).1;
        assert_eq!(before[0], blend(accent, PAPER, 0.17));
    }

    #[test]
    fn tile_tip_stays_inside_map_on_click_and_hover() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("a-long-file-name-".repeat(7)), b"data").unwrap();
        let tree = diskmiser::scan::scan(tmp.path(), &Default::default()).unwrap();
        let ctx = Context::default();
        crate::theme::configure(&ctx);
        let mut time = 0.;
        let mut render = |size, events: Vec<Event>| {
            // Wait for the hover delay, but release the mouse within a normal click.
            time += if events.is_empty() { 1. } else { 0.05 };
            let input = RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                events,
                ..Default::default()
            };
            let mut map = Rect::NOTHING;
            let output = ctx.run(input, |ctx| {
                CentralPanel::default()
                    .frame(Frame::NONE.inner_margin(50))
                    .show(ctx, |ui| {
                        map = draw(
                            ui,
                            &tree,
                            0,
                            (0, &Default::default()),
                            false,
                            &mut Default::default(),
                            &Default::default(),
                        )
                        .0
                        .rect;
                    });
            });
            let tip = output.shapes.iter().find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.job.text.contains("% of view") => {
                    let text = Rect::from_min_size(t.pos, t.galley.size());
                    let card = Frame::popup(&ctx.style()).outer_rect(text);
                    assert!(map.contains_rect(card), "{map:?} {card:?}");
                    assert!(s.clip_rect.contains_rect(card));
                    Some(card)
                }
                _ => None,
            });
            (map, tip)
        };
        for size in [vec2(1350., 850.), vec2(493., 282.)] {
            let (map, _) = render(size, vec![Event::PointerGone]);
            let inset = map.shrink(8.);
            for pos in [
                inset.left_top(),
                inset.right_top(),
                inset.left_bottom(),
                inset.right_bottom(),
                inset.center(),
            ] {
                render(size, vec![Event::PointerMoved(pos)]);
                let hover = render(size, vec![]).1.expect("hover preview");
                let button = |pressed| Event::PointerButton {
                    pos,
                    pressed,
                    button: PointerButton::Primary,
                    modifiers: Modifiers::NONE,
                };
                render(size, vec![button(true)]);
                let tip = render(size, vec![button(false)]).1.expect("click preview");
                assert_eq!(tip, hover);
                assert!(tip.distance_to_pos(pos) < 36.);
                assert_eq!(
                    render(size, vec![Event::PointerMoved(pos + vec2(2., 1.))]).1,
                    Some(tip)
                );
                assert!(render(size, vec![Event::PointerGone]).1.is_none());
            }
        }
    }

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
