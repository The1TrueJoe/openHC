//! Look and feel: openComposer's tokens, the openHC green as accent, and the
//! few composite widgets every screen uses (cards, chips, buttons, banners).
//! The OS picks light or dark and the window follows it.

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, Response, RichText, Stroke, TextStyle, Theme, Ui, Vec2,
};

/// One theme's colours. Built from `ui.visuals().dark_mode`, so a widget never
/// carries a colour literal of its own.
#[derive(Clone, Copy)]
pub struct Pal {
    pub bg: Color32,
    pub side: Color32,
    pub card: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub field: Color32,
    pub btn: Color32,
}

pub const LIGHT: Pal = Pal {
    bg: Color32::from_rgb(0xf5, 0xf6, 0xf8),
    side: Color32::from_rgb(0xea, 0xec, 0xf0),
    card: Color32::from_rgb(0xff, 0xff, 0xff),
    line: Color32::from_rgb(0xda, 0xdd, 0xe3),
    text: Color32::from_rgb(0x1d, 0x21, 0x29),
    dim: Color32::from_rgb(0x5f, 0x66, 0x75),
    faint: Color32::from_rgb(0x8d, 0x94, 0xa1),
    accent: Color32::from_rgb(0x17, 0x80, 0x3d),
    on_accent: Color32::WHITE,
    warn: Color32::from_rgb(0xb4, 0x53, 0x09),
    bad: Color32::from_rgb(0xd1, 0x24, 0x2f),
    field: Color32::from_rgb(0xff, 0xff, 0xff),
    btn: Color32::from_rgb(0xff, 0xff, 0xff),
};

pub const DARK: Pal = Pal {
    bg: Color32::from_rgb(0x1e, 0x1f, 0x24),
    side: Color32::from_rgb(0x16, 0x17, 0x1b),
    card: Color32::from_rgb(0x25, 0x27, 0x2e),
    line: Color32::from_rgb(0x2c, 0x2f, 0x36),
    text: Color32::from_rgb(0xe7, 0xe9, 0xee),
    dim: Color32::from_rgb(0x8b, 0x91, 0xa0),
    faint: Color32::from_rgb(0x5d, 0x63, 0x71),
    accent: Color32::from_rgb(0x5a, 0xd1, 0x8e),
    on_accent: Color32::from_rgb(0x04, 0x10, 0x08),
    warn: Color32::from_rgb(0xff, 0xb0, 0x2e),
    bad: Color32::from_rgb(0xff, 0x6b, 0x6b),
    field: Color32::from_rgb(0x16, 0x17, 0x1b),
    btn: Color32::from_rgb(0x2e, 0x31, 0x3a),
};

pub fn pal(ui: &Ui) -> Pal {
    if ui.visuals().dark_mode { DARK } else { LIGHT }
}

/// `c` at `a` (0..1) opacity, for tints and washes.
pub fn alpha(c: Color32, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a * 255.0) as u8)
}

/// Install both themes and let the OS choose between them.
pub fn install(ctx: &egui::Context) {
    for (theme, p) in [(Theme::Light, LIGHT), (Theme::Dark, DARK)] {
        ctx.style_mut_of(theme, |s| style(s, p, theme == Theme::Dark));
    }
    ctx.set_theme(egui::ThemePreference::System);
}

fn style(s: &mut egui::Style, p: Pal, dark: bool) {
    s.text_styles = [
        (TextStyle::Heading, FontId::proportional(22.0)),
        (TextStyle::Body, FontId::proportional(14.0)),
        (TextStyle::Button, FontId::proportional(14.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    s.spacing.item_spacing = Vec2::new(8.0, 8.0);
    s.spacing.button_padding = Vec2::new(14.0, 7.0);
    s.spacing.interact_size.y = 32.0;
    s.spacing.text_edit_width = 260.0;

    let v = &mut s.visuals;
    *v = if dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.override_text_color = Some(p.text);
    v.panel_fill = p.bg;
    v.window_fill = p.card;
    v.extreme_bg_color = p.field;
    v.faint_bg_color = p.card;
    v.code_bg_color = alpha(p.text, 0.06);
    v.hyperlink_color = p.accent;
    v.warn_fg_color = p.warn;
    v.error_fg_color = p.bad;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(12);
    v.selection.bg_fill = alpha(p.accent, 0.28);
    v.selection.stroke = Stroke::new(1.5, p.accent);

    let r = CornerRadius::same(8);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.card;
    w.noninteractive.weak_bg_fill = p.card;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.line);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.text);
    for (st, fill, line) in [
        (&mut w.inactive, p.btn, p.line),
        (&mut w.hovered, mix(p.btn, p.text, 0.05), p.faint),
        (&mut w.active, mix(p.btn, p.text, 0.10), p.dim),
        (&mut w.open, mix(p.btn, p.text, 0.05), p.faint),
    ] {
        st.bg_fill = fill;
        st.weak_bg_fill = fill;
        st.bg_stroke = Stroke::new(1.0, line);
        st.fg_stroke = Stroke::new(1.0, p.text);
        st.corner_radius = r;
        st.expansion = 0.0;
    }
}

fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(l(a.r(), b.r()), l(a.g(), b.g()), l(a.b(), b.b()))
}

// ---------------------------------------------------------------- widgets

/// A raised surface holding one idea.
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = pal(ui);
    egui::Frame::new()
        .fill(p.card)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(18))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A coloured banner: `tone` is the edge and tint colour.
pub fn banner<R>(ui: &mut Ui, tone: Color32, add: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(alpha(tone, 0.10))
        .stroke(Stroke::new(1.0, alpha(tone, 0.55)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

/// A small rounded label: status, version, model. Painted by hand so it
/// keeps its own height in any row.
pub fn chip(ui: &mut Ui, text: impl Into<String>, tone: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.into(), FontId::proportional(12.0), tone);
    let pad = Vec2::new(9.0, 3.5);
    let (rect, r) = ui.allocate_exact_size(galley.size() + pad * 2.0, egui::Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(99), alpha(tone, 0.13));
    ui.painter().galley(rect.min + pad, galley, tone);
    r
}

/// The one thing the screen wants the user to do.
pub fn primary(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let p = pal(ui);
    let (fill, fg) = if enabled { (p.accent, p.on_accent) } else { (alpha(p.dim, 0.25), p.dim) };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).strong().color(fg))
            .fill(fill)
            .stroke(Stroke::NONE)
            .min_size(Vec2::new(120.0, 36.0)),
    )
}

pub fn secondary(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    ui.add_enabled(enabled, egui::Button::new(text).min_size(Vec2::new(0.0, 36.0)))
}

/// A whole card that acts as one selectable choice.
pub fn choice_card(ui: &mut Ui, selected: bool, enabled: bool, add: impl FnOnce(&mut Ui)) -> Response {
    let p = pal(ui);
    let id = ui.next_auto_id();
    let hovered = ui.ctx().read_response(id).is_some_and(|r| r.hovered()) && enabled;
    let (fill, line, w) = if selected {
        (alpha(p.accent, 0.08), p.accent, 2.0)
    } else if hovered {
        (p.card, p.faint, 1.0)
    } else {
        (p.card, p.line, 1.0)
    };
    let inner = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(w, line))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !enabled {
                ui.multiply_opacity(0.5);
            }
            add(ui);
        });
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let r = ui.interact(inner.response.rect, id, sense);
    if enabled {
        r.clone().on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    r
}

/// Page title and the sentence under it.
pub fn title(ui: &mut Ui, head: &str, sub: &str) {
    let p = pal(ui);
    ui.label(RichText::new(head).heading().strong());
    if !sub.is_empty() {
        ui.label(RichText::new(sub).color(p.dim));
    }
    ui.add_space(10.0);
}

/// A small dim caption over a group.
pub fn caption(ui: &mut Ui, text: &str) {
    let p = pal(ui);
    ui.label(RichText::new(text.to_uppercase()).size(11.0).strong().color(p.faint));
}

/// Two-column key/value rows inside a card.
pub fn kv(ui: &mut Ui, id: &str, rows: &[(&str, String)]) {
    let p = pal(ui);
    egui::Grid::new(id).num_columns(2).spacing([24.0, 8.0]).show(ui, |ui| {
        for (k, v) in rows {
            ui.label(RichText::new(*k).color(p.dim));
            ui.label(v);
            ui.end_row();
        }
    });
}

/// A filled circle with a glyph or number, for the step list and checklists.
pub fn dot(ui: &mut Ui, glyph: &str, fill: Color32, fg: Color32, size: f32) -> Response {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), egui::Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), size / 2.0, fill);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(size * 0.52),
        fg,
    );
    r
}

/// A thin progress track. `None` animates a sliding segment.
pub fn progress(ui: &mut Ui, frac: Option<f32>, width: f32) {
    let p = pal(ui);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 6.0), egui::Sense::hover());
    let r = CornerRadius::same(3);
    ui.painter().rect_filled(rect, r, alpha(p.dim, 0.18));
    let fill = match frac {
        Some(f) => egui::Rect::from_min_size(rect.min, Vec2::new(width * f.clamp(0.0, 1.0), 6.0)),
        None => {
            ui.ctx().request_repaint();
            let t = ui.input(|i| i.time) as f32;
            let seg = width * 0.3;
            let x = (t * 0.6).fract() * (width + seg) - seg;
            egui::Rect::from_min_max(
                egui::pos2(rect.left() + x.max(0.0), rect.top()),
                egui::pos2(rect.left() + (x + seg).min(width), rect.bottom()),
            )
        }
    };
    if fill.width() > 0.0 {
        ui.painter().rect_filled(fill, r, p.accent);
    }
}
