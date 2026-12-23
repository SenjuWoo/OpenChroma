//! Visual language of the studio: palette, typography, the light field, device
//! silhouettes and small vector icons. Everything is drawn with egui shapes; no images.

use chroma_core::{Kind, Rgb};
use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, Mesh, Painter, Pos2, Rect,
    Shadow, Shape, Stroke, TextStyle, Vec2,
    epaint::{PathShape, PathStroke, RectShape},
    pos2, vec2,
};
use std::{f32::consts::TAU, sync::Arc};

// ---------------------------------------------------------------------------------------
// Palette. One accent (mint); everything else is quiet layered slate.

pub const BG: Color32 = Color32::from_rgb(10, 13, 19);
pub const SURFACE: Color32 = Color32::from_rgb(17, 21, 29);
pub const RAISED: Color32 = Color32::from_rgb(23, 28, 38);
pub const CONTROL: Color32 = Color32::from_rgb(32, 38, 51);
pub const CONTROL_HI: Color32 = Color32::from_rgb(43, 51, 67);
pub const TEXT: Color32 = Color32::from_rgb(236, 241, 248);
pub const MUTED: Color32 = Color32::from_rgb(158, 170, 190);
pub const FAINT: Color32 = Color32::from_rgb(120, 133, 154);
pub const MINT: Color32 = Color32::from_rgb(140, 240, 215);
pub const MINT_DEEP: Color32 = Color32::from_rgb(28, 74, 66);
pub const AMBER: Color32 = Color32::from_rgb(246, 193, 104);
pub const CORAL: Color32 = Color32::from_rgb(244, 126, 118);
pub const SKY: Color32 = Color32::from_rgb(128, 172, 255);
pub const HAIRLINE: Color32 = Color32::from_rgba_premultiplied(15, 15, 15, 15);

const BODY_TOP: Color32 = Color32::from_rgb(34, 41, 54);
const BODY_BOTTOM: Color32 = Color32::from_rgb(22, 27, 37);
const INSET: Color32 = Color32::from_rgb(12, 15, 21);
const CAP: Color32 = Color32::from_rgb(30, 36, 48);

/// Stroke helper with an explicitly typed width.
pub fn line(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

pub fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let (a, b) = (a.to_array(), b.to_array());
    let c: [u8; 4] = std::array::from_fn(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) as u8);
    Color32::from_rgba_premultiplied(c[0], c[1], c[2], c[3])
}

/// Same colour with an unmultiplied alpha factor.
pub fn alpha(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a.clamp(0.0, 1.0))
}

/// Additive light: premultiplied colour with zero alpha adds onto what is below.
pub fn light(c: Color32, k: f32) -> Color32 {
    let k = k.clamp(0.0, 1.0);
    Color32::from_rgba_premultiplied(
        (c.r() as f32 * k) as u8,
        (c.g() as f32 * k) as u8,
        (c.b() as f32 * k) as u8,
        0,
    )
}

/// The brand gradient around a ring, `t` in 0..1 (cyclic).
pub fn ring_color(t: f32) -> Color32 {
    const STOPS: [[f32; 3]; 4] = [
        [64.0, 214.0, 193.0],
        [137.0, 125.0, 241.0],
        [244.0, 126.0, 121.0],
        [64.0, 214.0, 193.0],
    ];
    let t = t.rem_euclid(1.0) * 3.0;
    let i = (t.floor() as usize).min(2);
    let k = t - i as f32;
    let k = k * k * (3.0 - 2.0 * k);
    let c: [u8; 3] =
        std::array::from_fn(|j| (STOPS[i][j] + (STOPS[i + 1][j] - STOPS[i][j]) * k) as u8);
    Color32::from_rgb(c[0], c[1], c[2])
}

// ---------------------------------------------------------------------------------------
// Typography and widget style.

pub const STRONG: &str = "strong";

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(STRONG.into()))
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

/// Loads Segoe UI Variable (or Segoe UI) and Segoe UI Semibold from the Windows font
/// folder when present. Nothing is bundled; egui's default fonts remain as fallback.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("Fonts");
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut proportional = fallback.clone();
    if let Some(bytes) = ["SegUIVar.ttf", "segoeui.ttf"]
        .iter()
        .find_map(|f| std::fs::read(dir.join(f)).ok())
    {
        fonts
            .font_data
            .insert("ui".into(), Arc::new(FontData::from_owned(bytes)));
        proportional.insert(0, "ui".into());
    }
    let mut strong_list = proportional.clone();
    if let Ok(bytes) = std::fs::read(dir.join("seguisb.ttf")) {
        fonts
            .font_data
            .insert("ui-semibold".into(), Arc::new(FontData::from_owned(bytes)));
        strong_list.insert(0, "ui-semibold".into());
    }
    fonts
        .families
        .insert(FontFamily::Proportional, proportional);
    fonts
        .families
        .insert(FontFamily::Name(STRONG.into()), strong_list);
    ctx.set_fonts(fonts);
}

pub fn configure(ctx: &egui::Context) {
    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, strong(20.0)),
        (TextStyle::Body, regular(13.5)),
        (TextStyle::Button, regular(13.5)),
        (TextStyle::Small, regular(11.5)),
        (TextStyle::Monospace, FontId::monospace(12.5)),
    ]
    .into();
    style.spacing.item_spacing = vec2(8.0, 8.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size.y = 28.0;
    style.spacing.menu_margin = 8.into();
    style.spacing.window_margin = 12.into();
    style.interaction.selectable_labels = false;
    style.interaction.tooltip_delay = 0.35;

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.panel_fill = BG;
    v.window_fill = RAISED;
    v.window_stroke = line(1.0, HAIRLINE);
    v.window_corner_radius = 14.into();
    v.menu_corner_radius = 12.into();
    v.window_shadow = Shadow {
        offset: [0, 10],
        blur: 32,
        spread: 0,
        color: Color32::from_black_alpha(130),
    };
    v.popup_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: Color32::from_black_alpha(120),
    };
    v.faint_bg_color = SURFACE;
    v.extreme_bg_color = Color32::from_rgb(12, 15, 21);
    v.selection.bg_fill = MINT_DEEP;
    v.selection.stroke = line(1.0, MINT);
    v.hyperlink_color = MINT;
    v.text_cursor.stroke = line(1.5, MINT);
    v.slider_trailing_fill = true;
    v.widgets.noninteractive.bg_stroke = Stroke::NONE;
    v.widgets.noninteractive.fg_stroke.color = MUTED;
    v.widgets.noninteractive.corner_radius = 10.into();
    for (w, bg) in [
        (&mut v.widgets.inactive, CONTROL),
        (&mut v.widgets.hovered, CONTROL_HI),
        (&mut v.widgets.active, CONTROL_HI),
        (&mut v.widgets.open, CONTROL),
    ] {
        w.bg_fill = bg;
        w.weak_bg_fill = bg;
        w.bg_stroke = Stroke::NONE;
        w.fg_stroke.color = TEXT;
        w.corner_radius = 10.into();
        w.expansion = 0.0;
    }
    ctx.set_global_style(style);
}

// ---------------------------------------------------------------------------------------
// Brand mark and window icon.

/// Window icon: a soft gradient ring, drawn procedurally (RGBA, unmultiplied).
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    let c = size as f32 / 2.0;
    let (inner, outer) = (0.50 * c, 0.90 * c);
    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - c;
            let dy = y as f32 + 0.5 - c;
            let r = (dx * dx + dy * dy).sqrt();
            let coverage = (r - inner + 0.5).clamp(0.0, 1.0) * (outer - r + 0.5).clamp(0.0, 1.0);
            let t = (dy.atan2(dx) / TAU + 0.25).rem_euclid(1.0);
            let col = ring_color(t);
            let core = (1.0 - r / inner).clamp(0.0, 1.0).powi(2) * 0.35;
            let (a, glow) = if coverage > 0.0 {
                (coverage, 0.0)
            } else {
                (core, 1.0)
            };
            let mixc = mix(col, Color32::WHITE, glow * 0.2);
            out.extend_from_slice(&[mixc.r(), mixc.g(), mixc.b(), (a * 255.0) as u8]);
        }
    }
    out
}

/// The brand ring at `center` (anti-aliased gradient stroke).
pub fn logo(painter: &Painter, center: Pos2, radius: f32) {
    let points: Vec<Pos2> = (0..64)
        .map(|i| {
            let a = i as f32 / 64.0 * TAU;
            center + vec2(a.cos(), a.sin()) * radius
        })
        .collect();
    glow(painter, center, radius * 2.2, ring_color(0.4), 0.22);
    painter.add(PathShape::closed_line(
        points,
        PathStroke::new_uv(radius * 0.42, move |rect, p| {
            let d = p - rect.center();
            ring_color((d.y.atan2(d.x) / TAU + 0.25).rem_euclid(1.0))
        }),
    ));
}

// ---------------------------------------------------------------------------------------
// Light primitives.

/// Radial additive glow; cheap mesh with a soft falloff.
pub fn glow(painter: &Painter, center: Pos2, radius: f32, color: Color32, strength: f32) {
    if strength <= 0.003
        || radius < 1.0
        || color.r() as u16 + color.g() as u16 + color.b() as u16 == 0
    {
        return;
    }
    const SEG: u32 = 24;
    const RINGS: [(f32, f32); 3] = [(0.3, 0.62), (0.62, 0.22), (1.0, 0.0)];
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(1 + 3 * SEG as usize);
    mesh.colored_vertex(center, light(color, strength));
    for (r, k) in RINGS {
        for i in 0..SEG {
            let a = i as f32 / SEG as f32 * TAU;
            mesh.colored_vertex(
                center + vec2(a.cos(), a.sin()) * radius * r,
                light(color, strength * k),
            );
        }
    }
    for i in 0..SEG {
        let j = (i + 1) % SEG;
        mesh.add_triangle(0, 1 + i, 1 + j);
        for ring in 0..2 {
            let a = 1 + ring * SEG;
            let b = a + SEG;
            mesh.add_triangle(a + i, a + j, b + i);
            mesh.add_triangle(a + j, b + j, b + i);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Soft drop shadow under a rounded rectangle.
pub fn shadow(painter: &Painter, rect: Rect, radius: f32, blur: f32, strength: u8) {
    painter.add(
        RectShape::filled(
            rect.translate(vec2(0.0, blur * 0.35)),
            radius.min(255.0) as u8,
            Color32::from_black_alpha(strength),
        )
        .with_blur_width(blur),
    );
}

/// The live light field: a smooth vertex-coloured mesh sampled from the effect, with a
/// gentle vignette and rounded corners masked in `outside`.
pub fn field(
    painter: &Painter,
    rect: Rect,
    radius: f32,
    outside: Color32,
    sample: impl Fn(f32, f32) -> Color32,
) {
    const COLS: u32 = 32;
    const ROWS: u32 = 18;
    let base = Color32::from_rgb(15, 19, 27);
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(((COLS + 1) * (ROWS + 1)) as usize);
    for y in 0..=ROWS {
        for x in 0..=COLS {
            let u = x as f32 / COLS as f32;
            let v = y as f32 / ROWS as f32;
            let d = ((u - 0.5) * 1.5).powi(2) + ((v - 0.48) * 1.3).powi(2);
            let k = 0.34 * (1.0 - d).clamp(0.12, 1.0);
            mesh.colored_vertex(
                rect.min + vec2(u * rect.width(), v * rect.height()),
                mix(base, sample(u, v), k),
            );
        }
    }
    let w = COLS + 1;
    for y in 0..ROWS {
        for x in 0..COLS {
            let i = y * w + x;
            mesh.add_triangle(i, i + 1, i + w);
            mesh.add_triangle(i + 1, i + w + 1, i + w);
        }
    }
    painter.add(Shape::mesh(mesh));
    corner_masks(painter, rect, radius, outside);
}

/// Fills the area between each square corner and its rounded arc.
pub fn corner_masks(painter: &Painter, rect: Rect, radius: f32, color: Color32) {
    let mut mesh = Mesh::default();
    const STEPS: u32 = 10;
    for (corner, center, start) in [
        (rect.left_top(), rect.left_top() + vec2(radius, radius), 0.5),
        (
            rect.right_top(),
            rect.right_top() + vec2(-radius, radius),
            0.75,
        ),
        (
            rect.right_bottom(),
            rect.right_bottom() + vec2(-radius, -radius),
            0.0,
        ),
        (
            rect.left_bottom(),
            rect.left_bottom() + vec2(radius, -radius),
            0.25,
        ),
    ] {
        let base = mesh.vertices.len() as u32;
        mesh.colored_vertex(corner, color);
        for s in 0..=STEPS {
            let a = (start + 0.25 * s as f32 / STEPS as f32) * TAU;
            mesh.colored_vertex(center + vec2(a.cos(), a.sin()) * radius, color);
        }
        for s in 0..STEPS {
            mesh.add_triangle(base, base + 1 + s, base + 2 + s);
        }
    }
    painter.add(Shape::mesh(mesh));
}

/// Subtle dot grid that gives the desk a surface.
pub fn dot_grid(painter: &Painter, rect: Rect, step: f32) {
    let mut mesh = Mesh::default();
    let color = Color32::from_white_alpha(13);
    let cols = (rect.width() / step) as i32;
    let rows = (rect.height() / step) as i32;
    let origin = rect.center() - vec2(cols as f32 * step / 2.0, rows as f32 * step / 2.0);
    for y in 0..=rows {
        for x in 0..=cols {
            let p = origin + vec2(x as f32 * step, y as f32 * step);
            mesh.add_colored_rect(Rect::from_center_size(p, Vec2::splat(1.6)), color);
        }
    }
    painter.add(Shape::mesh(mesh));
}

// ---------------------------------------------------------------------------------------
// Device silhouettes.

/// One placed part, already transformed to screen pixels.
pub struct PartPaint<'a> {
    pub kind: Kind,
    pub center: Pos2,
    /// Size in pixels at the current scale.
    pub size: Vec2,
    /// Rotation in radians.
    pub angle: f32,
    pub points: &'a [[f32; 2]],
    pub colors: &'a [Rgb],
    pub enabled: bool,
    pub hover: f32,
    pub select: f32,
}

impl PartPaint<'_> {
    pub fn at(&self, [u, v]: [f32; 2]) -> Pos2 {
        let d = vec2((u - 0.5) * self.size.x, (v - 0.5) * self.size.y);
        let (s, c) = self.angle.sin_cos();
        self.center + vec2(c * d.x - s * d.y, s * d.x + c * d.y)
    }

    fn rotate(&self, d: Vec2) -> Vec2 {
        let (s, c) = self.angle.sin_cos();
        vec2(c * d.x - s * d.y, s * d.x + c * d.y)
    }

    /// Rounded rectangle outline in local coordinates; `area` is `[x, y, w, h]` in local
    /// units and `radius` in pixels.
    fn outline(&self, area: [f32; 4], radius: f32, grow: f32) -> Vec<[f32; 2]> {
        let [x, y, w, h] = area;
        let gx = grow / self.size.x.max(1.0);
        let gy = grow / self.size.y.max(1.0);
        let (x, y, w, h) = (x - gx, y - gy, w + 2.0 * gx, h + 2.0 * gy);
        let r = (radius + grow)
            .min(0.5 * (w * self.size.x).min(h * self.size.y))
            .max(0.0);
        let rx = r / self.size.x.max(1.0);
        let ry = r / self.size.y.max(1.0);
        let centers = [
            [x + w - rx, y + h - ry],
            [x + rx, y + h - ry],
            [x + rx, y + ry],
            [x + w - rx, y + ry],
        ];
        let steps = if r > 6.0 { 8 } else { 3 };
        let mut out = Vec::with_capacity(4 * (steps + 1));
        for (corner, [cx, cy]) in centers.into_iter().enumerate() {
            for s in 0..=steps {
                let a = (corner as f32 + s as f32 / steps as f32) * TAU / 4.0;
                out.push([cx + a.cos() * rx, cy + a.sin() * ry]);
            }
        }
        out
    }

    fn polygon(&self, local: &[[f32; 2]]) -> Vec<Pos2> {
        local.iter().map(|&p| self.at(p)).collect()
    }

    /// Body with a vertical gradient and a hairline edge.
    fn body(&self, painter: &Painter, area: [f32; 4], radius: f32, top: Color32, bottom: Color32) {
        let local = self.outline(area, radius, 0.0);
        let mut mesh = Mesh::default();
        let fade = if self.enabled { 1.0 } else { 0.55 };
        let shade = |v: f32| alpha(mix(top, bottom, (v - area[1]) / area[3].max(1e-3)), fade);
        let center = [area[0] + area[2] / 2.0, area[1] + area[3] / 2.0];
        mesh.colored_vertex(self.at(center), shade(center[1]));
        for &p in &local {
            mesh.colored_vertex(self.at(p), shade(p[1]));
        }
        let n = local.len() as u32;
        for i in 0..n {
            mesh.add_triangle(0, 1 + i, 1 + (i + 1) % n);
        }
        painter.add(Shape::mesh(mesh));
        painter.add(PathShape::closed_line(
            self.polygon(&local),
            line(1.0, Color32::from_white_alpha(18)),
        ));
    }

    fn fill(&self, painter: &Painter, area: [f32; 4], radius: f32, color: Color32) {
        let local = self.outline(area, radius, 0.0);
        painter.add(Shape::convex_polygon(
            self.polygon(&local),
            color,
            Stroke::NONE,
        ));
    }

    fn led(&self, i: usize) -> Color32 {
        let c = self
            .colors
            .get(i)
            .copied()
            .map(rgb)
            .unwrap_or(Color32::BLACK);
        if self.enabled {
            c
        } else {
            mix(c, Color32::BLACK, 0.7)
        }
    }

    fn unit(&self) -> f32 {
        self.size.x.min(self.size.y)
    }

    /// Shadow and light spilled onto the desk; drawn before every body so it never covers
    /// a neighbour.
    pub fn paint_under(&self, painter: &Painter) {
        let (s, c) = self.angle.sin_cos();
        let bb = vec2(
            c.abs() * self.size.x + s.abs() * self.size.y,
            s.abs() * self.size.x + c.abs() * self.size.y,
        );
        let radius = match self.kind {
            Kind::Mouse | Kind::Strip => bb.min_elem() / 2.0,
            _ => 14.0,
        };
        shadow(
            painter,
            Rect::from_center_size(self.center, bb * 0.94),
            radius,
            (self.unit() * 0.35).clamp(8.0, 26.0),
            110,
        );
        let n = self.points.len();
        if n == 0 {
            return;
        }
        let budget = 12usize;
        let stride = n.div_ceil(budget).max(1);
        let reach = match self.kind {
            Kind::Keyboard => self.size.y * 1.1,
            Kind::Strip if self.ringed() => self.size.y * 0.9,
            Kind::Strip => (self.size.x / n.min(budget) as f32).max(self.size.y * 3.0) * 1.4,
            _ => self.unit() * 1.15,
        }
        .clamp(18.0, 140.0);
        let strength =
            if self.enabled { 0.5 } else { 0.12 } / (n.min(budget) as f32).sqrt().max(1.0);
        for i in (0..n).step_by(stride) {
            glow(
                painter,
                self.at(self.points[i]),
                reach,
                self.led(i),
                strength.max(0.12),
            );
        }
    }

    pub fn paint(&self, painter: &Painter) {
        match self.kind {
            Kind::Keyboard => self.keyboard(painter),
            Kind::Mouse => self.mouse(painter),
            Kind::Speaker => self.speaker(painter),
            Kind::Motherboard => self.motherboard(painter),
            Kind::Strip => self.strip(painter),
            _ => {
                self.body(painter, [0.0, 0.0, 1.0, 1.0], 12.0, BODY_TOP, BODY_BOTTOM);
                self.dots(painter, 0..self.points.len());
            }
        }
        self.outline_state(painter);
    }

    fn outline_state(&self, painter: &Painter) {
        let radius = match self.kind {
            Kind::Mouse | Kind::Strip => self.unit() / 2.0,
            Kind::Speaker => self.size.x * 0.22,
            _ => 12.0,
        };
        if self.select > 0.01 {
            let local = self.outline([0.0, 0.0, 1.0, 1.0], radius, 6.0);
            painter.add(PathShape::closed_line(
                self.polygon(&local),
                line(1.6, alpha(MINT, self.select)),
            ));
        } else if self.hover > 0.01 {
            let local = self.outline([0.0, 0.0, 1.0, 1.0], radius, 4.0);
            painter.add(PathShape::closed_line(
                self.polygon(&local),
                line(1.0, Color32::from_white_alpha((60.0 * self.hover) as u8)),
            ));
        }
    }

    fn dots(&self, painter: &Painter, range: std::ops::Range<usize>) {
        let r = (self.unit() / (self.points.len() as f32).sqrt().max(1.0) * 0.12).clamp(2.0, 6.0);
        for i in range {
            let p = self.at(self.points[i]);
            let c = self.led(i);
            glow(painter, p, r * 4.0, c, 0.55);
            painter.circle_filled(p, r, mix(c, Color32::WHITE, 0.12));
        }
    }

    fn keyboard(&self, painter: &Painter) {
        self.body(painter, [0.0, 0.0, 1.0, 1.0], 12.0, BODY_TOP, BODY_BOTTOM);
        let pts = self.points;
        if pts.is_empty() {
            return;
        }
        // Row pitch and key pitch from the layout itself, so any keyboard draws sensibly.
        let row_tol = 0.25 / pts.len().max(1) as f32 + 0.02;
        let mut unit = f32::MAX;
        for (i, a) in pts.iter().enumerate() {
            for b in &pts[i + 1..] {
                if (a[1] - b[1]).abs() < row_tol {
                    let d = (a[0] - b[0]).abs();
                    if d > 1e-4 {
                        unit = unit.min(d);
                    }
                }
            }
        }
        if unit == f32::MAX {
            unit = 0.05;
        }
        let mut rows: Vec<f32> = Vec::new();
        for p in pts {
            if !rows.iter().any(|r| (r - p[1]).abs() < row_tol) {
                rows.push(p[1]);
            }
        }
        rows.sort_by(f32::total_cmp);
        let row_pitch = rows
            .windows(2)
            .map(|w| w[1] - w[0])
            .fold(f32::MAX, f32::min)
            .min(0.25);
        let row_pitch = if row_pitch == f32::MAX {
            0.2
        } else {
            row_pitch
        };
        let cap_h = row_pitch * 0.82;
        let gap_px = 2.0;
        for (i, &p) in pts.iter().enumerate() {
            let (mut left, mut right) = (f32::MAX, f32::MAX);
            for q in pts {
                if (q[1] - p[1]).abs() < row_tol {
                    let d = q[0] - p[0];
                    if d > 1e-4 {
                        right = right.min(d);
                    } else if d < -1e-4 {
                        left = left.min(-d);
                    }
                }
            }
            let width = match (left < f32::MAX, right < f32::MAX) {
                (true, true) => {
                    let w = left.min(right);
                    if w > unit * 1.35 && !(left > unit * 1.5 && right > unit * 1.5) {
                        unit
                    } else {
                        w
                    }
                }
                (true, false) => left.min(unit * 1.35),
                (false, true) => right.min(unit * 1.35),
                _ => unit,
            };
            let w = (width - gap_px / self.size.x).max(unit * 0.3);
            let h = cap_h - gap_px / self.size.y;
            let c = self.led(i);
            let area = [p[0] - w / 2.0, p[1] - h / 2.0, w, h];
            self.fill(painter, area, 2.5, mix(CAP, c, 0.68));
            // A lighter top face gives the cap some depth.
            let top = [area[0] + w * 0.12, area[1] + h * 0.1, w * 0.76, h * 0.56];
            self.fill(
                painter,
                top,
                1.5,
                mix(mix(CAP, c, 0.68), Color32::WHITE, 0.08),
            );
        }
    }

    fn mouse(&self, painter: &Painter) {
        let r = self.size.x * 0.48;
        self.body(painter, [0.0, 0.0, 1.0, 1.0], r, BODY_TOP, BODY_BOTTOM);
        // Button split.
        painter.line_segment(
            [self.at([0.5, 0.04]), self.at([0.5, 0.42])],
            line(1.0, Color32::from_black_alpha(140)),
        );
        painter.line_segment(
            [self.at([0.08, 0.43]), self.at([0.92, 0.43])],
            line(1.0, Color32::from_black_alpha(90)),
        );
        let n = self.points.len();
        if n > 0 {
            let c = self.led(0);
            let p = self.points[0];
            glow(painter, self.at(p), self.size.x * 0.5, c, 0.6);
            self.fill(
                painter,
                [p[0] - 0.07, p[1] - 0.075, 0.14, 0.15],
                3.0,
                mix(INSET, c, 0.85),
            );
        }
        if n > 1 {
            let c = self.led(1);
            let center = self.at(self.points[1]);
            let rr = self.size.x * 0.17;
            glow(painter, center, rr * 3.2, c, 0.55);
            painter.circle(center, rr, INSET, line(2.2, c));
            painter.circle_filled(center, rr * 0.42, alpha(c, 0.9));
        }
        if n > 2 {
            self.dots(painter, 2..n);
        }
    }

    fn speaker(&self, painter: &Painter) {
        self.body(
            painter,
            [0.0, 0.0, 1.0, 1.0],
            self.size.x * 0.22,
            BODY_TOP,
            BODY_BOTTOM,
        );
        for (i, &p) in self.points.iter().enumerate() {
            let c = self.led(i);
            if i == 0 {
                let center = self.at(p);
                let r = self.size.x * 0.33;
                glow(painter, center, r * 2.6, c, 0.5);
                painter.circle_filled(center, r, INSET);
                painter.circle_stroke(center, r, line(3.0, c));
                painter.circle_filled(center, r * 0.55, Color32::from_rgb(19, 23, 31));
                painter.circle_filled(center, r * 0.2, Color32::from_rgb(28, 34, 45));
                painter.circle_filled(self.at([0.5, 0.25]), self.size.x * 0.06, INSET);
            } else {
                glow(painter, self.at(p), self.size.x * 0.7, c, 0.5);
                self.fill(
                    painter,
                    [0.22, p[1] - 0.012, 0.56, 0.024],
                    3.0,
                    mix(INSET, c, 0.9),
                );
            }
        }
    }

    fn motherboard(&self, painter: &Painter) {
        self.body(
            painter,
            [0.0, 0.0, 1.0, 1.0],
            10.0,
            Color32::from_rgb(27, 35, 42),
            Color32::from_rgb(18, 24, 30),
        );
        let faint = line(1.0, Color32::from_white_alpha(14));
        // I/O shroud, socket, memory slots and expansion slots.
        self.fill(
            painter,
            [0.05, 0.03, 0.2, 0.25],
            4.0,
            Color32::from_rgb(33, 41, 52),
        );
        let socket = self.outline([0.33, 0.1, 0.36, 0.2], 3.0, 0.0);
        painter.add(PathShape::closed_line(self.polygon(&socket), faint));
        self.fill(
            painter,
            [0.4, 0.14, 0.22, 0.12],
            2.0,
            Color32::from_rgb(30, 37, 47),
        );
        for k in 0..4 {
            let x = 0.78 + k as f32 * 0.045;
            self.fill(
                painter,
                [x, 0.07, 0.022, 0.3],
                1.0,
                Color32::from_rgb(32, 39, 50),
            );
        }
        for (k, y) in [0.5, 0.63, 0.76].into_iter().enumerate() {
            let w = if k == 0 { 0.68 } else { 0.52 };
            self.fill(
                painter,
                [0.1, y, w, 0.022],
                1.0,
                Color32::from_rgb(32, 39, 50),
            );
        }
        self.fill(
            painter,
            [0.62, 0.8, 0.22, 0.1],
            3.0,
            Color32::from_rgb(31, 38, 49),
        );
        self.dots(painter, 0..self.points.len());
    }

    /// Whether the strip's LEDs form fan rings (points off the centre line).
    fn ringed(&self) -> bool {
        self.points.iter().any(|p| (p[1] - 0.5).abs() > 0.05)
    }

    /// Fans on a header: a dark hub per ring, LEDs as dots with a tight glow.
    fn rings(&self, painter: &Painter) {
        let n = self.points.len();
        self.body(
            painter,
            [0.0, 0.0, 1.0, 1.0],
            self.size.y / 2.0,
            Color32::from_rgb(24, 29, 38),
            INSET,
        );
        // Spacing between neighbouring LEDs sets dot and glow size.
        let mut pitch = f32::MAX;
        for w in self.points.windows(2) {
            let d = self.at(w[0]).distance(self.at(w[1]));
            if d > 0.5 {
                pitch = pitch.min(d);
            }
        }
        if pitch == f32::MAX {
            pitch = self.size.y * 0.3;
        }
        let dot = (pitch * 0.32).clamp(1.2, self.size.y * 0.08);
        let reach = (pitch * 1.8).clamp(4.0, self.size.y * 0.35);
        for i in 0..n {
            let p = self.at(self.points[i]);
            let c = self.led(i);
            glow(painter, p, reach, c, 0.4);
            painter.circle_filled(p, dot, mix(c, Color32::WHITE, 0.1));
        }
    }

    fn strip(&self, painter: &Painter) {
        let n = self.points.len();
        if n > 1 && self.ringed() {
            self.rings(painter);
            return;
        }
        let r = self.unit() / 2.0;
        if n == 0 {
            let local = self.outline([0.0, 0.0, 1.0, 1.0], r, 0.0);
            let mut pts = self.polygon(&local);
            pts.push(pts[0]);
            painter.extend(Shape::dashed_line(
                &pts,
                line(1.0, Color32::from_white_alpha(46)),
                5.0,
                4.0,
            ));
            return;
        }
        self.body(
            painter,
            [0.0, 0.0, 1.0, 1.0],
            r,
            Color32::from_rgb(30, 36, 47),
            INSET,
        );
        if n == 1 {
            let c = self.led(0);
            self.fill(painter, [0.02, 0.22, 0.96, 0.56], r, mix(INSET, c, 0.92));
            for k in 0..5 {
                let u = 0.1 + 0.2 * k as f32;
                glow(painter, self.at([u, 0.5]), self.size.x * 0.22, c, 0.22);
            }
            return;
        }
        let pitch = self.size.x / n as f32;
        let dot = (pitch * 0.3).min(self.size.y * 0.3).max(1.2);
        let reach = (pitch * 2.2).max(self.size.y * 1.6);
        for i in 0..n {
            let p = self.at(self.points[i]);
            let c = self.led(i);
            glow(painter, p, reach, c, 0.32);
            painter.circle_filled(p, dot, mix(c, Color32::WHITE, 0.1));
        }
    }

    /// Screen position just below the rotated part, for its label.
    pub fn label_anchor(&self) -> Pos2 {
        let half = self.rotate(vec2(0.0, self.size.y / 2.0));
        let side = self.rotate(vec2(self.size.x / 2.0, 0.0));
        let bottom = half.y.abs().max(side.y.abs());
        pos2(self.center.x, self.center.y + bottom + 8.0)
    }

    /// Position of the rotation handle (above the rotated top edge).
    pub fn rotate_handle(&self) -> Pos2 {
        self.center + self.rotate(vec2(0.0, -self.size.y / 2.0 - 22.0))
    }

    pub fn top_mid(&self) -> Pos2 {
        self.center + self.rotate(vec2(0.0, -self.size.y / 2.0 - 6.0))
    }
}

// ---------------------------------------------------------------------------------------
// Small vector icons (no icon font needed).

pub mod icon {
    use super::*;

    pub fn gear(p: &Painter, c: Pos2, s: f32, color: Color32) {
        let stroke = line(1.6, color);
        for k in 0..8 {
            let a = k as f32 / 8.0 * TAU;
            let d = vec2(a.cos(), a.sin());
            p.line_segment([c + d * s * 0.34, c + d * s * 0.48], line(2.4, color));
        }
        p.circle_stroke(c, s * 0.32, stroke);
        p.circle_stroke(c, s * 0.12, stroke);
    }

    pub fn shield(p: &Painter, c: Pos2, s: f32, color: Color32) {
        let pts = vec![
            c + vec2(0.0, -0.5) * s,
            c + vec2(0.42, -0.34) * s,
            c + vec2(0.38, 0.08) * s,
            c + vec2(0.0, 0.5) * s,
            c + vec2(-0.38, 0.08) * s,
            c + vec2(-0.42, -0.34) * s,
        ];
        p.add(Shape::convex_polygon(
            pts,
            alpha(color, 0.18),
            line(1.4, color),
        ));
    }

    pub fn close(p: &Painter, c: Pos2, s: f32, color: Color32) {
        let d = s * 0.3;
        let st = line(1.6, color);
        p.line_segment([c + vec2(-d, -d), c + vec2(d, d)], st);
        p.line_segment([c + vec2(-d, d), c + vec2(d, -d)], st);
    }

    pub fn plus(p: &Painter, c: Pos2, s: f32, color: Color32) {
        let d = s * 0.32;
        let st = line(1.7, color);
        p.line_segment([c + vec2(-d, 0.0), c + vec2(d, 0.0)], st);
        p.line_segment([c + vec2(0.0, -d), c + vec2(0.0, d)], st);
    }

    pub fn minus(p: &Painter, c: Pos2, s: f32, color: Color32) {
        let d = s * 0.32;
        p.line_segment([c + vec2(-d, 0.0), c + vec2(d, 0.0)], line(1.7, color));
    }

    pub fn chevron_down(p: &Painter, c: Pos2, s: f32, color: Color32) {
        let d = s * 0.25;
        p.add(PathShape::line(
            vec![
                c + vec2(-d, -d * 0.5),
                c + vec2(0.0, d * 0.5),
                c + vec2(d, -d * 0.5),
            ],
            line(1.6, color),
        ));
    }

    pub fn warning(p: &Painter, c: Pos2, s: f32, color: Color32) {
        let pts = vec![
            c + vec2(0.0, -0.46) * s,
            c + vec2(0.48, 0.4) * s,
            c + vec2(-0.48, 0.4) * s,
        ];
        p.add(Shape::convex_polygon(
            pts,
            alpha(color, 0.2),
            line(1.4, color),
        ));
        p.line_segment(
            [c + vec2(0.0, -0.14) * s, c + vec2(0.0, 0.12) * s],
            line(1.6, color),
        );
        p.circle_filled(c + vec2(0.0, 0.26) * s, 1.1, color);
    }

    pub fn check(p: &Painter, c: Pos2, s: f32, color: Color32) {
        p.add(PathShape::line(
            vec![
                c + vec2(-0.3, 0.0) * s,
                c + vec2(-0.08, 0.22) * s,
                c + vec2(0.32, -0.22) * s,
            ],
            line(1.8, color),
        ));
    }

    pub fn power(p: &Painter, c: Pos2, s: f32, color: Color32) {
        let r = s * 0.36;
        // Open arc with the gap at the top, plus the vertical bar through the gap.
        let pts: Vec<Pos2> = (0..=24)
            .map(|i| {
                let a = (-60.0 + 300.0 * i as f32 / 24.0).to_radians();
                c + vec2(a.cos(), a.sin()) * r
            })
            .collect();
        p.add(PathShape::line(pts, line(1.7, color)));
        p.line_segment(
            [c + vec2(0.0, -0.48) * s, c + vec2(0.0, -0.06) * s],
            line(1.7, color),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_a_ring_with_transparent_corners() {
        let px = icon_rgba(64);
        assert_eq!(px.len(), 64 * 64 * 4);
        assert_eq!(px[3], 0, "corner is transparent");
        let ring = ((32 * 64) + 4 + 32 - 28 + 2) * 4; // a pixel on the ring, left side
        assert!(px[ring + 3] > 200);
    }

    #[test]
    fn ring_gradient_is_cyclic() {
        assert_eq!(ring_color(0.0), ring_color(1.0));
        assert_ne!(ring_color(0.0), ring_color(0.5));
    }
}
