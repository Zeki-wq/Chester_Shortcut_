use fontdue::{Font, FontSettings, Metrics};
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, Point, SpreadMode,
    Stroke, Transform,
};
use windows::Win32::Foundation::{HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub fn to_skia(self) -> Color {
        Color::from_rgba8(self.r, self.g, self.b, self.a)
    }

    pub fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }
}

pub mod theme {
    use super::Rgba;

    pub const BG_DEEP: Rgba = Rgba::new(11, 12, 17, 244);
    pub const BG_TOP: Rgba = Rgba::new(20, 22, 31, 246);
    pub const BG_CARD: Rgba = Rgba::new(26, 29, 41, 232);
    pub const BG_CARD_HOVER: Rgba = Rgba::new(38, 43, 60, 242);
    pub const BG_SELECTED: Rgba = Rgba::new(54, 72, 134, 235);
    pub const BORDER_SUBTLE: Rgba = Rgba::new(255, 255, 255, 30);
    pub const BORDER_BRIGHT: Rgba = Rgba::new(255, 255, 255, 58);
    pub const TEXT_PRIMARY: Rgba = Rgba::new(244, 246, 252, 255);
    pub const TEXT_SECONDARY: Rgba = Rgba::new(158, 166, 188, 255);
    pub const TEXT_MUTED: Rgba = Rgba::new(104, 112, 136, 255);
    pub const ACCENT: Rgba = Rgba::new(108, 148, 255, 255);
    pub const ACCENT_SOFT: Rgba = Rgba::new(108, 148, 255, 42);
    pub const EMERALD: Rgba = Rgba::new(62, 214, 148, 255);
    pub const EMERALD_SOFT: Rgba = Rgba::new(62, 214, 148, 42);
    pub const AMBER: Rgba = Rgba::new(250, 188, 72, 255);
    pub const AMBER_SOFT: Rgba = Rgba::new(250, 188, 72, 42);
    pub const ROSE: Rgba = Rgba::new(244, 96, 118, 255);
    pub const ROSE_SOFT: Rgba = Rgba::new(244, 96, 118, 42);
    pub const VIOLET: Rgba = Rgba::new(168, 128, 255, 255);
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Music,
    Clipboard,
    Folder,
    Cpu,
    Note,
    Search,
    Play,
    Pause,
    Prev,
    Next,
    VolumeHigh,
    VolumeMute,
    Pin,
    Trash,
    Copy,
    ExternalLink,
    Plus,
    Check,
    Lock,
    Clock,
    Calculator,
    Globe,
    App,
    File,
    Terminal,
    Power,
    Refresh,
    ChevronUp,
}

#[derive(Hash, Eq, PartialEq)]
struct GlyphKey {
    ch: char,
    px_tenths: u16,
    bold: bool,
}

pub struct FontBook {
    regular: Font,
    bold: Font,
    cache: HashMap<GlyphKey, (Metrics, Vec<u8>)>,
}

impl FontBook {
    pub fn load_system() -> Self {
        let regular_candidates = [
            "C:\\Windows\\Fonts\\segoeui.ttf",
            "C:\\Windows\\Fonts\\SegUIVar.ttf",
            "C:\\Windows\\Fonts\\arial.ttf",
        ];
        let bold_candidates = [
            "C:\\Windows\\Fonts\\segoeuib.ttf",
            "C:\\Windows\\Fonts\\seguisb.ttf",
            "C:\\Windows\\Fonts\\arialbd.ttf",
        ];

        let regular_bytes = regular_candidates
            .iter()
            .find_map(|p| fs::read(p).ok())
            .expect("Windows sistem fontu (Segoe UI / Arial) bulunamadı");
        let bold_bytes = bold_candidates
            .iter()
            .find_map(|p| fs::read(p).ok())
            .unwrap_or_else(|| regular_bytes.clone());

        let regular = Font::from_bytes(regular_bytes, FontSettings::default())
            .expect("Regular font yüklenemedi");
        let bold =
            Font::from_bytes(bold_bytes, FontSettings::default()).expect("Bold font yüklenemedi");

        Self {
            regular,
            bold,
            cache: HashMap::with_capacity(512),
        }
    }

    fn font(&self, bold: bool) -> &Font {
        if bold {
            &self.bold
        } else {
            &self.regular
        }
    }

    fn rasterize_cached(&mut self, ch: char, px: f32, bold: bool) -> &(Metrics, Vec<u8>) {
        let key = GlyphKey {
            ch,
            px_tenths: (px * 10.0).round().clamp(10.0, 2000.0) as u16,
            bold,
        };
        if !self.cache.contains_key(&key) {
            let font = if bold { &self.bold } else { &self.regular };
            let glyph = font.rasterize(ch, px);
            self.cache.insert(
                GlyphKey {
                    ch,
                    px_tenths: key.px_tenths,
                    bold,
                },
                glyph,
            );
        }
        self.cache.get(&key).unwrap()
    }

    pub fn measure(&mut self, text: &str, px: f32, bold: bool) -> f32 {
        let mut width = 0.0;
        for ch in text.chars() {
            let (m, _) = self.rasterize_cached(ch, px, bold);
            width += m.advance_width;
        }
        width
    }

    pub fn ascent(&self, px: f32, bold: bool) -> f32 {
        self.font(bold)
            .horizontal_line_metrics(px)
            .map(|m| m.ascent)
            .unwrap_or(px * 0.8)
    }

    pub fn line_height(&self, px: f32, bold: bool) -> f32 {
        self.font(bold)
            .horizontal_line_metrics(px)
            .map(|m| m.new_line_size)
            .unwrap_or(px * 1.25)
    }
}

pub struct Canvas<'a> {
    pub pixmap: &'a mut Pixmap,
    pub fonts: &'a mut FontBook,
    pub scale: f32,
}

impl<'a> Canvas<'a> {
    pub fn new(pixmap: &'a mut Pixmap, fonts: &'a mut FontBook, scale: f32) -> Self {
        Self {
            pixmap,
            fonts,
            scale,
        }
    }

    #[inline]
    fn s(&self, v: f32) -> f32 {
        v * self.scale
    }

    pub fn rounded_rect_path(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
        let x = self.s(x);
        let y = self.s(y);
        let w = self.s(w);
        let h = self.s(h);
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let r = self.s(r).min(w * 0.5).min(h * 0.5).max(0.0);
        let k = 0.55228475 * r;
        let mut pb = PathBuilder::new();
        pb.move_to(x + r, y);
        pb.line_to(x + w - r, y);
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
        pb.line_to(x + w, y + h - r);
        pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
        pb.line_to(x + r, y + h);
        pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
        pb.line_to(x, y + r);
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        pb.close();
        pb.finish()
    }

    pub fn fill_rounded_rect(&mut self, rect: Rect, r: f32, color: Rgba) {
        if let Some(path) = self.rounded_rect_path(rect.x, rect.y, rect.w, rect.h, r) {
            let mut paint = Paint::default();
            paint.set_color(color.to_skia());
            paint.anti_alias = true;
            self.pixmap
                .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    pub fn fill_rounded_gradient(&mut self, rect: Rect, r: f32, top: Rgba, bottom: Rgba) {
        if let Some(path) = self.rounded_rect_path(rect.x, rect.y, rect.w, rect.h, r) {
            if let Some(shader) = LinearGradient::new(
                Point::from_xy(self.s(rect.x), self.s(rect.y)),
                Point::from_xy(self.s(rect.x), self.s(rect.y + rect.h)),
                vec![
                    GradientStop::new(0.0, top.to_skia()),
                    GradientStop::new(1.0, bottom.to_skia()),
                ],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let mut paint = Paint::default();
                paint.shader = shader;
                paint.anti_alias = true;
                self.pixmap.fill_path(
                    &path,
                    &paint,
                    FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }

    pub fn stroke_rounded_rect(&mut self, rect: Rect, r: f32, width: f32, color: Rgba) {
        if let Some(path) = self.rounded_rect_path(rect.x, rect.y, rect.w, rect.h, r) {
            let mut paint = Paint::default();
            paint.set_color(color.to_skia());
            paint.anti_alias = true;
            let mut stroke = Stroke::default();
            stroke.width = self.s(width).max(1.0);
            self.pixmap
                .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    pub fn draw_shadow(&mut self, rect: Rect, r: f32) {
        for i in (1..=4).rev() {
            let spread = i as f32 * 2.5;
            let y_off = i as f32 * 1.8;
            let alpha = match i {
                4 => 14,
                3 => 22,
                2 => 32,
                _ => 46,
            };
            self.fill_rounded_rect(
                Rect::new(
                    rect.x - spread,
                    rect.y + y_off - spread * 0.4,
                    rect.w + spread * 2.0,
                    rect.h + spread * 1.4,
                ),
                r + spread * 0.6,
                Rgba::new(0, 0, 0, alpha),
            );
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, color: Rgba) {
        if let Some(path) = PathBuilder::from_circle(self.s(cx), self.s(cy), self.s(r)) {
            let mut paint = Paint::default();
            paint.set_color(color.to_skia());
            paint.anti_alias = true;
            self.pixmap
                .fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    pub fn draw_line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, width: f32, color: Rgba) {
        let mut pb = PathBuilder::new();
        pb.move_to(self.s(x1), self.s(y1));
        pb.line_to(self.s(x2), self.s(y2));
        if let Some(path) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(color.to_skia());
            paint.anti_alias = true;
            let mut stroke = Stroke::default();
            stroke.width = self.s(width).max(1.0);
            stroke.line_cap = tiny_skia::LineCap::Round;
            self.pixmap
                .stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }

    pub fn measure_text(&mut self, text: &str, size: f32, bold: bool) -> f32 {
        self.fonts.measure(text, self.s(size), bold) / self.scale
    }

    pub fn draw_text(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        bold: bool,
        color: Rgba,
        max_width: Option<f32>,
    ) -> f32 {
        let px = self.s(size);
        let max_px = max_width.map(|w| self.s(w));
        let display_text = if let Some(limit) = max_px {
            self.truncate_to_width(text, px, bold, limit)
        } else {
            text.to_string()
        };

        let ascent = self.fonts.ascent(px, bold);
        let base_y = self.s(y) + ascent;
        let mut pen_x = self.s(x);
        let pw = self.pixmap.width() as i32;
        let ph = self.pixmap.height() as i32;

        for ch in display_text.chars() {
            let (metrics, bitmap) = self.fonts.rasterize_cached(ch, px, bold);
            let gx = (pen_x + metrics.xmin as f32).round() as i32;
            let gy = (base_y - metrics.height as f32 - metrics.ymin as f32).round() as i32;

            if metrics.width > 0 && metrics.height > 0 {
                let data = self.pixmap.data_mut();
                for row in 0..metrics.height {
                    let dy = gy + row as i32;
                    if dy < 0 || dy >= ph {
                        continue;
                    }
                    let row_off = row * metrics.width;
                    for col in 0..metrics.width {
                        let dx = gx + col as i32;
                        if dx < 0 || dx >= pw {
                            continue;
                        }
                        let ga = bitmap[row_off + col] as u32;
                        if ga == 0 {
                            continue;
                        }
                        let sa = (ga * color.a as u32 + 127) / 255;
                        if sa == 0 {
                            continue;
                        }
                        let sr = (color.r as u32 * sa + 127) / 255;
                        let sg = (color.g as u32 * sa + 127) / 255;
                        let sb = (color.b as u32 * sa + 127) / 255;
                        let inv = 255 - sa;

                        let idx = ((dy * pw + dx) * 4) as usize;
                        let dr = data[idx] as u32;
                        let dg = data[idx + 1] as u32;
                        let db = data[idx + 2] as u32;
                        let da = data[idx + 3] as u32;

                        data[idx] = (sr + (dr * inv + 127) / 255).min(255) as u8;
                        data[idx + 1] = (sg + (dg * inv + 127) / 255).min(255) as u8;
                        data[idx + 2] = (sb + (db * inv + 127) / 255).min(255) as u8;
                        data[idx + 3] = (sa + (da * inv + 127) / 255).min(255) as u8;
                    }
                }
            }
            pen_x += metrics.advance_width;
        }
        (pen_x - self.s(x)) / self.scale
    }

    fn truncate_to_width(&mut self, text: &str, px: f32, bold: bool, max_px: f32) -> String {
        if self.fonts.measure(text, px, bold) <= max_px {
            return text.to_string();
        }
        let dots_w = self.fonts.measure("...", px, bold);
        let budget = (max_px - dots_w).max(0.0);
        let mut out = String::new();
        let mut acc = 0.0;
        for ch in text.chars() {
            let (m, _) = self.fonts.rasterize_cached(ch, px, bold);
            if acc + m.advance_width > budget {
                break;
            }
            out.push(ch);
            acc += m.advance_width;
        }
        out.push_str("...");
        out
    }

    pub fn draw_text_centered_y(
        &mut self,
        text: &str,
        x: f32,
        rect_y: f32,
        rect_h: f32,
        size: f32,
        bold: bool,
        color: Rgba,
        max_width: Option<f32>,
    ) -> f32 {
        let lh = self.fonts.line_height(self.s(size), bold) / self.scale;
        let y = rect_y + (rect_h - lh) * 0.5;
        self.draw_text(text, x, y, size, bold, color, max_width)
    }

    pub fn draw_text_centered(
        &mut self,
        text: &str,
        rect: Rect,
        size: f32,
        bold: bool,
        color: Rgba,
    ) {
        let w = self.measure_text(text, size, bold).min(rect.w - 4.0);
        let x = rect.x + (rect.w - w) * 0.5;
        self.draw_text_centered_y(text, x, rect.y, rect.h, size, bold, color, Some(rect.w - 4.0));
    }

    pub fn draw_wrapped_text(
        &mut self,
        text: &str,
        rect: Rect,
        size: f32,
        color: Rgba,
        show_cursor: bool,
    ) {
        let px = self.s(size);
        let line_h = (self.fonts.line_height(px, false) / self.scale) + 2.0;
        let max_lines = ((rect.h / line_h).floor() as usize).max(1);

        let mut lines: Vec<String> = Vec::new();
        for raw_line in text.split('\n') {
            if raw_line.is_empty() {
                lines.push(String::new());
                continue;
            }
            let mut current = String::new();
            let mut cur_w = 0.0;
            for ch in raw_line.chars() {
                let (m, _) = self.fonts.rasterize_cached(ch, px, false);
                let cw = m.advance_width / self.scale;
                if cur_w + cw > rect.w - 6.0 && !current.is_empty() {
                    lines.push(current);
                    current = String::new();
                    cur_w = 0.0;
                }
                current.push(ch);
                cur_w += cw;
            }
            lines.push(current);
        }
        if lines.is_empty() {
            lines.push(String::new());
        }

        let start = lines.len().saturating_sub(max_lines);
        let visible = &lines[start..];
        let mut last_x = rect.x;
        let mut last_y = rect.y;

        for (i, line) in visible.iter().enumerate() {
            let ly = rect.y + i as f32 * line_h;
            let w = self.draw_text(line, rect.x, ly, size, false, color, Some(rect.w));
            last_x = rect.x + w;
            last_y = ly;
        }

        if show_cursor {
            self.fill_rounded_rect(
                Rect::new(last_x + 1.5, last_y + 1.0, 1.8, size + 2.0),
                1.0,
                theme::ACCENT,
            );
        }
    }

    pub fn draw_icon(&mut self, icon: Icon, cx: f32, cy: f32, size: f32, color: Rgba) {
        let s = size * 0.5;
        let sw = (size * 0.12).max(1.3);
        let mut paint = Paint::default();
        paint.set_color(color.to_skia());
        paint.anti_alias = true;
        let mut stroke = Stroke::default();
        stroke.width = self.s(sw);
        stroke.line_cap = tiny_skia::LineCap::Round;
        stroke.line_join = tiny_skia::LineJoin::Round;

        let x = |u: f32| self.s(cx + u * s);
        let y = |v: f32| self.s(cy + v * s);

        match icon {
            Icon::Play => {
                let mut pb = PathBuilder::new();
                pb.move_to(x(-0.45), y(-0.72));
                pb.line_to(x(0.72), y(0.0));
                pb.line_to(x(-0.45), y(0.72));
                pb.close();
                if let Some(p) = pb.finish() {
                    self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
            }
            Icon::Pause => {
                self.fill_rounded_rect(Rect::new(cx - s * 0.55, cy - s * 0.65, s * 0.36, s * 1.3), 1.5, color);
                self.fill_rounded_rect(Rect::new(cx + s * 0.19, cy - s * 0.65, s * 0.36, s * 1.3), 1.5, color);
            }
            Icon::Next => {
                let mut pb = PathBuilder::new();
                pb.move_to(x(-0.62), y(-0.6));
                pb.line_to(x(0.28), y(0.0));
                pb.line_to(x(-0.62), y(0.6));
                pb.close();
                if let Some(p) = pb.finish() {
                    self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
                self.fill_rounded_rect(Rect::new(cx + s * 0.36, cy - s * 0.6, s * 0.28, s * 1.2), 1.0, color);
            }
            Icon::Prev => {
                let mut pb = PathBuilder::new();
                pb.move_to(x(0.62), y(-0.6));
                pb.line_to(x(-0.28), y(0.0));
                pb.line_to(x(0.62), y(0.6));
                pb.close();
                if let Some(p) = pb.finish() {
                    self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
                self.fill_rounded_rect(Rect::new(cx - s * 0.64, cy - s * 0.6, s * 0.28, s * 1.2), 1.0, color);
            }
            Icon::Search => {
                if let Some(c) = PathBuilder::from_circle(x(-0.15), y(-0.15), self.s(s * 0.56)) {
                    self.pixmap.stroke_path(&c, &paint, &stroke, Transform::identity(), None);
                }
                self.draw_line(cx + s * 0.26, cy + s * 0.26, cx + s * 0.78, cy + s * 0.78, sw * 1.2, color);
            }
            Icon::Music => {
                self.fill_circle(cx - s * 0.42, cy + s * 0.52, s * 0.28, color);
                self.fill_circle(cx + s * 0.45, cy + s * 0.36, s * 0.28, color);
                self.draw_line(cx - s * 0.16, cy + s * 0.5, cx - s * 0.16, cy - s * 0.55, sw, color);
                self.draw_line(cx + s * 0.7, cy + s * 0.34, cx + s * 0.7, cy - s * 0.72, sw, color);
                self.draw_line(cx - s * 0.16, cy - s * 0.55, cx + s * 0.7, cy - s * 0.72, sw * 1.3, color);
            }
            Icon::Clipboard => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.65, cy - s * 0.55, s * 1.3, s * 1.35), 2.5, sw, color);
                self.fill_rounded_rect(Rect::new(cx - s * 0.32, cy - s * 0.82, s * 0.64, s * 0.34), 1.5, color);
                self.draw_line(cx - s * 0.32, cy + s * 0.05, cx + s * 0.32, cy + s * 0.05, sw * 0.85, color);
                self.draw_line(cx - s * 0.32, cy + s * 0.38, cx + s * 0.18, cy + s * 0.38, sw * 0.85, color);
            }
            Icon::Folder => {
                let mut pb = PathBuilder::new();
                pb.move_to(x(-0.8), y(-0.45));
                pb.line_to(x(-0.2), y(-0.45));
                pb.line_to(x(0.0), y(-0.22));
                pb.line_to(x(0.8), y(-0.22));
                pb.line_to(x(0.8), y(0.65));
                pb.line_to(x(-0.8), y(0.65));
                pb.close();
                if let Some(p) = pb.finish() {
                    self.pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
                }
            }
            Icon::Cpu => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.55, cy - s * 0.55, s * 1.1, s * 1.1), 2.5, sw, color);
                self.fill_rounded_rect(Rect::new(cx - s * 0.22, cy - s * 0.22, s * 0.44, s * 0.44), 1.2, color);
                for o in [-0.25, 0.25] {
                    self.draw_line(cx + s * o, cy - s * 0.58, cx + s * o, cy - s * 0.88, sw * 0.85, color);
                    self.draw_line(cx + s * o, cy + s * 0.58, cx + s * o, cy + s * 0.88, sw * 0.85, color);
                    self.draw_line(cx - s * 0.58, cy + s * o, cx - s * 0.88, cy + s * o, sw * 0.85, color);
                    self.draw_line(cx + s * 0.58, cy + s * o, cx + s * 0.88, cy + s * o, sw * 0.85, color);
                }
            }
            Icon::Note => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.65, cy - s * 0.72, s * 1.3, s * 1.44), 2.5, sw, color);
                self.draw_line(cx - s * 0.35, cy - s * 0.28, cx + s * 0.35, cy - s * 0.28, sw * 0.85, color);
                self.draw_line(cx - s * 0.35, cy + s * 0.05, cx + s * 0.35, cy + s * 0.05, sw * 0.85, color);
                self.draw_line(cx - s * 0.35, cy + s * 0.38, cx + s * 0.12, cy + s * 0.38, sw * 0.85, color);
            }
            Icon::VolumeHigh => {
                let mut pb = PathBuilder::new();
                pb.move_to(x(-0.78), y(-0.26));
                pb.line_to(x(-0.35), y(-0.26));
                pb.line_to(x(0.15), y(-0.68));
                pb.line_to(x(0.15), y(0.68));
                pb.line_to(x(-0.35), y(0.26));
                pb.line_to(x(-0.78), y(0.26));
                pb.close();
                if let Some(p) = pb.finish() {
                    self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
                self.draw_line(cx + s * 0.42, cy - s * 0.28, cx + s * 0.42, cy + s * 0.28, sw, color);
                self.draw_line(cx + s * 0.72, cy - s * 0.52, cx + s * 0.72, cy + s * 0.52, sw, color);
            }
            Icon::VolumeMute => {
                let mut pb = PathBuilder::new();
                pb.move_to(x(-0.78), y(-0.26));
                pb.line_to(x(-0.35), y(-0.26));
                pb.line_to(x(0.15), y(-0.68));
                pb.line_to(x(0.15), y(0.68));
                pb.line_to(x(-0.35), y(0.26));
                pb.line_to(x(-0.78), y(0.26));
                pb.close();
                if let Some(p) = pb.finish() {
                    self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
                }
                self.draw_line(cx + s * 0.35, cy - s * 0.32, cx + s * 0.82, cy + s * 0.32, sw, color);
                self.draw_line(cx + s * 0.82, cy - s * 0.32, cx + s * 0.35, cy + s * 0.32, sw, color);
            }
            Icon::Pin => {
                self.fill_circle(cx, cy - s * 0.25, s * 0.42, color);
                self.draw_line(cx, cy + s * 0.15, cx, cy + s * 0.82, sw * 1.1, color);
            }
            Icon::Trash => {
                self.draw_line(cx - s * 0.65, cy - s * 0.45, cx + s * 0.65, cy - s * 0.45, sw, color);
                self.draw_line(cx - s * 0.25, cy - s * 0.7, cx + s * 0.25, cy - s * 0.7, sw, color);
                self.stroke_rounded_rect(Rect::new(cx - s * 0.48, cy - s * 0.42, s * 0.96, s * 1.15), 2.0, sw, color);
            }
            Icon::Copy => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.25, cy - s * 0.25, s * 0.95, s * 0.95), 2.0, sw, color);
                self.draw_line(cx - s * 0.65, cy + s * 0.25, cx - s * 0.65, cy - s * 0.65, sw, color);
                self.draw_line(cx - s * 0.65, cy - s * 0.65, cx + s * 0.25, cy - s * 0.65, sw, color);
            }
            Icon::ExternalLink => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.68, cy - s * 0.22, s * 0.96, s * 0.9), 2.0, sw, color);
                self.draw_line(cx - s * 0.1, cy + s * 0.1, cx + s * 0.72, cy - s * 0.72, sw, color);
                self.draw_line(cx + s * 0.25, cy - s * 0.72, cx + s * 0.72, cy - s * 0.72, sw, color);
                self.draw_line(cx + s * 0.72, cy - s * 0.72, cx + s * 0.72, cy - s * 0.25, sw, color);
            }
            Icon::Plus => {
                self.draw_line(cx - s * 0.6, cy, cx + s * 0.6, cy, sw * 1.1, color);
                self.draw_line(cx, cy - s * 0.6, cx, cy + s * 0.6, sw * 1.1, color);
            }
            Icon::Check => {
                self.draw_line(cx - s * 0.62, cy + s * 0.05, cx - s * 0.12, cy + s * 0.55, sw * 1.2, color);
                self.draw_line(cx - s * 0.12, cy + s * 0.55, cx + s * 0.68, cy - s * 0.52, sw * 1.2, color);
            }
            Icon::Lock => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.6, cy - s * 0.08, s * 1.2, s * 0.85), 2.5, sw, color);
                self.stroke_rounded_rect(Rect::new(cx - s * 0.36, cy - s * 0.72, s * 0.72, s * 0.72), s * 0.36, sw, color);
            }
            Icon::Clock => {
                if let Some(c) = PathBuilder::from_circle(x(0.0), y(0.0), self.s(s * 0.75)) {
                    self.pixmap.stroke_path(&c, &paint, &stroke, Transform::identity(), None);
                }
                self.draw_line(cx, cy, cx, cy - s * 0.42, sw, color);
                self.draw_line(cx, cy, cx + s * 0.34, cy + s * 0.18, sw, color);
            }
            Icon::Calculator => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.62, cy - s * 0.76, s * 1.24, s * 1.52), 2.5, sw, color);
                self.fill_rounded_rect(Rect::new(cx - s * 0.38, cy - s * 0.52, s * 0.76, s * 0.34), 1.0, color);
                for rx in [-0.24, 0.24] {
                    for ry in [0.12, 0.48] {
                        self.fill_circle(cx + s * rx, cy + s * ry, s * 0.11, color);
                    }
                }
            }
            Icon::Globe => {
                if let Some(c) = PathBuilder::from_circle(x(0.0), y(0.0), self.s(s * 0.75)) {
                    self.pixmap.stroke_path(&c, &paint, &stroke, Transform::identity(), None);
                }
                self.draw_line(cx - s * 0.72, cy, cx + s * 0.72, cy, sw * 0.85, color);
                self.draw_line(cx, cy - s * 0.72, cx, cy + s * 0.72, sw * 0.85, color);
            }
            Icon::App => {
                let g = s * 0.12;
                let b = s * 0.55;
                self.fill_rounded_rect(Rect::new(cx - b - g, cy - b - g, b, b), 2.0, color);
                self.fill_rounded_rect(Rect::new(cx + g, cy - b - g, b, b), 2.0, color);
                self.fill_rounded_rect(Rect::new(cx - b - g, cy + g, b, b), 2.0, color);
                self.fill_rounded_rect(Rect::new(cx + g, cy + g, b, b), 2.0, color);
            }
            Icon::File => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.56, cy - s * 0.74, s * 1.12, s * 1.48), 2.2, sw, color);
                self.draw_line(cx - s * 0.28, cy - s * 0.12, cx + s * 0.28, cy - s * 0.12, sw * 0.85, color);
                self.draw_line(cx - s * 0.28, cy + s * 0.25, cx + s * 0.28, cy + s * 0.25, sw * 0.85, color);
            }
            Icon::Terminal => {
                self.stroke_rounded_rect(Rect::new(cx - s * 0.74, cy - s * 0.58, s * 1.48, s * 1.16), 2.5, sw, color);
                self.draw_line(cx - s * 0.42, cy - s * 0.18, cx - s * 0.12, cy + s * 0.04, sw, color);
                self.draw_line(cx - s * 0.42, cy + s * 0.26, cx - s * 0.12, cy + s * 0.04, sw, color);
                self.draw_line(cx + s * 0.05, cy + s * 0.26, cx + s * 0.42, cy + s * 0.26, sw, color);
            }
            Icon::Power => {
                if let Some(c) = PathBuilder::from_circle(x(0.0), y(0.1), self.s(s * 0.62)) {
                    self.pixmap.stroke_path(&c, &paint, &stroke, Transform::identity(), None);
                }
                self.draw_line(cx, cy - s * 0.82, cx, cy - s * 0.05, sw * 1.2, color);
            }
            Icon::Refresh => {
                if let Some(c) = PathBuilder::from_circle(x(0.0), y(0.0), self.s(s * 0.62)) {
                    self.pixmap.stroke_path(&c, &paint, &stroke, Transform::identity(), None);
                }
                self.draw_line(cx + s * 0.35, cy - s * 0.68, cx + s * 0.65, cy - s * 0.22, sw, color);
            }
            Icon::ChevronUp => {
                self.draw_line(cx - s * 0.56, cy + s * 0.22, cx, cy - s * 0.34, sw * 1.2, color);
                self.draw_line(cx, cy - s * 0.34, cx + s * 0.56, cy + s * 0.22, sw * 1.2, color);
            }
        }
    }
}

/// Persistent Win32 32-bit premultiplied BGRA DIB surface for flicker-free UpdateLayeredWindow.
pub struct LayeredSurface {
    width: u32,
    height: u32,
    mem_dc: HDC,
    bitmap: HBITMAP,
    old_obj: HGDIOBJ,
    bits: *mut u8,
}

impl LayeredSurface {
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            mem_dc: HDC::default(),
            bitmap: HBITMAP::default(),
            old_obj: HGDIOBJ::default(),
            bits: std::ptr::null_mut(),
        }
    }

    fn ensure_size(&mut self, w: u32, h: u32) -> bool {
        if w == 0 || h == 0 {
            return false;
        }
        if self.width == w && self.height == h && !self.bits.is_null() {
            return true;
        }
        self.release();
        unsafe {
            let screen_dc = GetDC(HWND::default());
            let mem_dc = CreateCompatibleDC(screen_dc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // Top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bitmap = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
            ReleaseDC(HWND::default(), screen_dc);

            match bitmap {
                Ok(hbmp) if !bits.is_null() => {
                    let old_obj = SelectObject(mem_dc, hbmp);
                    self.width = w;
                    self.height = h;
                    self.mem_dc = mem_dc;
                    self.bitmap = hbmp;
                    self.old_obj = old_obj;
                    self.bits = bits as *mut u8;
                    true
                }
                _ => {
                    let _ = DeleteDC(mem_dc);
                    false
                }
            }
        }
    }

    pub fn present(&mut self, hwnd: HWND, pixmap: &Pixmap, screen_x: i32, screen_y: i32) {
        let w = pixmap.width();
        let h = pixmap.height();
        if !self.ensure_size(w, h) {
            return;
        }
        let src = pixmap.data();
        unsafe {
            let dst = std::slice::from_raw_parts_mut(self.bits, (w * h * 4) as usize);
            // Convert premultiplied RGBA -> premultiplied BGRA
            for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = s[3];
            }

            let screen_dc = GetDC(HWND::default());
            let dst_pt = POINT {
                x: screen_x,
                y: screen_y,
            };
            let size = SIZE {
                cx: w as i32,
                cy: h as i32,
            };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                screen_dc,
                Some(&dst_pt),
                Some(&size),
                self.mem_dc,
                Some(&src_pt),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(HWND::default(), screen_dc);
        }
    }

    fn release(&mut self) {
        unsafe {
            if !self.mem_dc.is_invalid() {
                if !self.old_obj.is_invalid() {
                    SelectObject(self.mem_dc, self.old_obj);
                }
                if !self.bitmap.is_invalid() {
                    let _ = DeleteObject(self.bitmap);
                }
                let _ = DeleteDC(self.mem_dc);
            }
        }
        self.width = 0;
        self.height = 0;
        self.mem_dc = HDC::default();
        self.bitmap = HBITMAP::default();
        self.old_obj = HGDIOBJ::default();
        self.bits = std::ptr::null_mut();
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        self.release();
    }
}
