use eframe::egui::{self, *};
use egui_phosphor::regular as icon;
pub const INK: Color32 = Color32::from_rgb(24, 44, 62);
pub const SECOND: Color32 = Color32::from_rgb(81, 102, 120);
pub const LINE: Color32 = Color32::from_rgb(219, 227, 234);
pub const PAPER: Color32 = Color32::WHITE;
pub const BG: Color32 = Color32::from_rgb(245, 248, 251);
pub const GREEN: Color32 = Color32::from_rgb(0, 105, 103);
pub const MINT: Color32 = Color32::from_rgb(219, 242, 239);
pub const RED: Color32 = Color32::from_rgb(179, 46, 54);
pub const AMBER: Color32 = Color32::from_rgb(152, 85, 8);
pub const COLORS: [Color32; 10] = [
    Color32::from_rgb(85, 201, 188),
    Color32::from_rgb(119, 183, 244),
    Color32::from_rgb(252, 186, 100),
    Color32::from_rgb(170, 158, 239),
    Color32::from_rgb(243, 142, 135),
    Color32::from_rgb(125, 202, 149),
    Color32::from_rgb(112, 201, 229),
    Color32::from_rgb(236, 154, 194),
    Color32::from_rgb(212, 210, 108),
    Color32::from_rgb(139, 168, 220),
];
pub fn blend(c: Color32, b: Color32, a: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 * (1. - a) + y as f32 * a) as u8;
    Color32::from_rgb(f(c.r(), b.r()), f(c.g(), b.g()), f(c.b(), b.b()))
}
pub fn configure(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let heading = FontFamily::Name("Heading".into());
    for (name, family, paths) in [
        (
            "ui",
            FontFamily::Proportional,
            [
                r"C:\Windows\Fonts\segoeui.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ],
        ),
        (
            "heading",
            heading.clone(),
            [
                r"C:\Windows\Fonts\seguisb.ttf",
                "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            ],
        ),
    ] {
        let mut names = fonts.families[&FontFamily::Proportional].clone();
        if let Some(data) = paths.iter().find_map(|path| std::fs::read(path).ok()) {
            fonts
                .font_data
                .insert(name.to_owned(), FontData::from_owned(data).into());
            names.insert(0, name.to_owned());
        }
        fonts.families.insert(family, names);
    }
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    fonts
        .families
        .get_mut(&heading)
        .unwrap()
        .insert(1, "phosphor".into());
    ctx.set_fonts(fonts);
    ctx.set_visuals(egui::Visuals::light());
    ctx.style_mut(|s| {
        s.text_styles.insert(TextStyle::Heading, bold(20.));
        s.text_styles
            .insert(TextStyle::Body, FontId::proportional(14.));
        s.text_styles.insert(TextStyle::Button, bold(14.));
        s.text_styles
            .insert(TextStyle::Small, FontId::proportional(12.));
        s.spacing.item_spacing = vec2(7., 6.);
        s.spacing.interact_size.y = 30.;
        s.spacing.button_padding = vec2(10., 5.);
        let v = &mut s.visuals;
        v.override_text_color = Some(INK);
        v.panel_fill = PAPER;
        v.window_fill = PAPER;
        v.extreme_bg_color = BG;
        v.selection.bg_fill = Color32::from_rgb(176, 225, 223);
        v.selection.stroke = Stroke::new(1f32, GREEN);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1f32, LINE);
        v.widgets.inactive.weak_bg_fill = BG;
        v.widgets.inactive.bg_stroke = Stroke::new(1f32, LINE);
        v.widgets.hovered.weak_bg_fill = MINT;
        v.widgets.hovered.bg_stroke = Stroke::new(1f32, GREEN);
        v.widgets.active.weak_bg_fill = MINT;
        v.widgets.active.bg_stroke = Stroke::new(1f32, GREEN);
        v.window_corner_radius = 12.into();
        for widget in [
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
        ] {
            widget.corner_radius = 6.into();
            widget.expansion = 0.;
        }
    });
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("Heading".into()))
}
pub fn title(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).font(bold(size)).color(INK)
}
pub fn note(s: impl Into<String>) -> RichText {
    RichText::new(s).size(13.).color(SECOND)
}
pub fn btn(ui: &mut Ui, label: impl Into<String>) -> Response {
    ui.add(Button::new(title(label, 14.)).min_size(vec2(0., 32.)))
}
pub fn primary(ui: &mut Ui, label: impl Into<String>) -> Response {
    ui.add(
        Button::new(title(label, 14.).color(PAPER))
            .fill(GREEN)
            .min_size(vec2(0., 34.)),
    )
}
pub fn warning(ui: &mut Ui, label: impl Into<String>) -> Response {
    ui.add(
        Button::new(title(label, 14.).color(RED))
            .fill(Color32::from_rgb(255, 243, 243))
            .stroke(Stroke::new(1f32, Color32::from_rgb(245, 204, 204)))
            .min_size(vec2(0., 32.)),
    )
}
pub fn tool(ui: &mut Ui, s: &str, help: &str, enabled: bool) -> Response {
    ui.add_enabled(
        enabled,
        Button::new(RichText::new(s).size(18.).color(SECOND))
            .min_size(vec2(30., 30.))
            .frame_when_inactive(false),
    )
    .on_hover_text(help)
}
pub fn label(
    p: &Painter,
    at: Pos2,
    width: f32,
    text: impl Into<String>,
    font: FontId,
    color: Color32,
) {
    if width < 7. {
        return;
    }
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width);
    let galley = p.layout_job(job);
    p.galley(pos2(at.x, at.y - galley.size().y * 0.5), galley, color);
}
pub fn mark(ui: &mut Ui, size: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    p.rect_filled(r, size * 0.24, GREEN);
    for (x, y, w, h, c) in [
        (0.16, 0.16, 0.31, 0.68, PAPER),
        (0.55, 0.16, 0.29, 0.29, COLORS[2]),
        (0.55, 0.53, 0.29, 0.31, COLORS[0]),
    ] {
        p.rect_filled(
            Rect::from_min_size(r.min + vec2(x, y) * size, vec2(w, h) * size),
            size * 0.045,
            c,
        );
    }
}
pub fn app_icon() -> IconData {
    IconData {
        rgba: crate::logo::pixels(),
        width: 64,
        height: 64,
    }
}
pub fn file_icon(dir: bool) -> &'static str {
    if dir { icon::FOLDER } else { icon::FILE_TEXT }
}
