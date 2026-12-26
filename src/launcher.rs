use crate::apps::{execute_action, AppIndex, ItemKind, PostLaunchEffect, SearchItem};
use crate::config::AppConfig;
use crate::render::{theme, Canvas, FontBook, Icon, LayeredSurface, Rect, Rgba};
use crate::sysinfo;
use std::time::Instant;
use tiny_skia::Pixmap;
use windows::Win32::Foundation::HWND;

pub const LAUNCHER_WIDTH: f32 = 640.0;
const SHADOW_PAD: f32 = 16.0;
const SEARCH_BAR_H: f32 = 58.0;
const ROW_H: f32 = 50.0;
const FOOTER_H: f32 = 34.0;

pub struct LauncherState {
    pub visible: bool,
    pub query: String,
    pub results: Vec<SearchItem>,
    pub selected: usize,
    pub hovered: Option<usize>,
    pub row_rects: Vec<Rect>,
    pub opened_at: Instant,
    last_blink: bool,
    pub dirty: bool,
    pub surface: LayeredSurface,
}

impl LauncherState {
    pub fn new() -> Self {
        Self {
            visible: false,
            query: String::new(),
            results: Vec::new(),
            selected: 0,
            hovered: None,
            row_rects: Vec::new(),
            opened_at: Instant::now(),
            last_blink: true,
            dirty: true,
            surface: LayeredSurface::new(),
        }
    }

    pub fn needs_redraw(&mut self) -> bool {
        if !self.visible {
            return false;
        }
        let blink = (self.opened_at.elapsed().as_millis() / 520) % 2 == 0;
        if blink != self.last_blink {
            self.last_blink = blink;
            self.dirty = true;
        }
        self.dirty
    }

    pub fn open(&mut self, index: &AppIndex, cfg: &AppConfig) {
        self.visible = true;
        self.query.clear();
        self.selected = 0;
        self.hovered = None;
        self.opened_at = Instant::now();
        self.results = index.search("", cfg);
        self.dirty = true;
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.query.clear();
        self.hovered = None;
        self.dirty = true;
    }

    pub fn update_query(&mut self, index: &AppIndex, cfg: &AppConfig) {
        self.results = index.search(&self.query, cfg);
        self.selected = 0;
        self.hovered = None;
        self.dirty = true;
    }

    pub fn on_char(&mut self, ch: char, index: &AppIndex, cfg: &AppConfig) {
        if ch.is_control() {
            return;
        }
        if self.query.chars().count() < 120 {
            self.query.push(ch);
            self.update_query(index, cfg);
        }
    }

    pub fn on_backspace(&mut self, ctrl: bool, index: &AppIndex, cfg: &AppConfig) {
        if self.query.is_empty() {
            return;
        }
        if ctrl {
            while self.query.ends_with(' ') {
                self.query.pop();
            }
            while let Some(c) = self.query.chars().last() {
                if c == ' ' {
                    break;
                }
                self.query.pop();
            }
        } else {
            self.query.pop();
        }
        self.update_query(index, cfg);
    }

    pub fn on_paste(&mut self, index: &AppIndex, cfg: &AppConfig) {
        if let Some(txt) = sysinfo::read_clipboard_text() {
            let clean: String = txt
                .chars()
                .filter(|c| !c.is_control())
                .take(80)
                .collect();
            if !clean.is_empty() {
                self.query.push_str(&clean);
                self.update_query(index, cfg);
            }
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.results.is_empty() {
            self.selected = 0;
            return;
        }
        let len = self.results.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
        self.dirty = true;
    }

    pub fn activate_selected(&mut self, cfg: &mut AppConfig) -> Option<PostLaunchEffect> {
        let item = self.results.get(self.selected)?.clone();
        self.close();
        Some(execute_action(&item, cfg))
    }

    pub fn on_mouse_move(&mut self, lx: f32, ly: f32) {
        let mut found = None;
        for (i, r) in self.row_rects.iter().enumerate() {
            if r.contains(lx, ly) {
                found = Some(i);
                break;
            }
        }
        if found != self.hovered {
            self.hovered = found;
            if let Some(idx) = found {
                self.selected = idx;
            }
            self.dirty = true;
        }
    }

    pub fn on_click(&mut self, lx: f32, ly: f32, cfg: &mut AppConfig) -> Option<PostLaunchEffect> {
        for (i, r) in self.row_rects.iter().enumerate() {
            if r.contains(lx, ly) {
                self.selected = i;
                return self.activate_selected(cfg);
            }
        }
        None
    }

    pub fn card_height(&self) -> f32 {
        let rows = self.results.len().min(7);
        let list_h = if rows == 0 {
            58.0
        } else {
            rows as f32 * ROW_H + 14.0
        };
        SEARCH_BAR_H + 1.0 + list_h + FOOTER_H
    }

    pub fn window_logical_size(&self) -> (f32, f32) {
        (
            LAUNCHER_WIDTH + SHADOW_PAD * 2.0,
            self.card_height() + SHADOW_PAD * 2.0,
        )
    }

    pub fn render(
        &mut self,
        hwnd: HWND,
        fonts: &mut FontBook,
        scale: f32,
        screen_w: i32,
        screen_h: i32,
        total_apps: usize,
    ) {
        if !self.visible {
            return;
        }
        let (lw, lh) = self.window_logical_size();
        let pw = (lw * scale).ceil() as u32;
        let ph = (lh * scale).ceil() as u32;
        let Some(mut pixmap) = Pixmap::new(pw, ph) else {
            return;
        };

        self.row_rects.clear();
        let card = Rect::new(SHADOW_PAD, SHADOW_PAD, LAUNCHER_WIDTH, self.card_height());

        {
            let mut c = Canvas::new(&mut pixmap, fonts, scale);
            c.draw_shadow(card, 18.0);
            c.fill_rounded_gradient(card, 18.0, theme::BG_TOP, theme::BG_DEEP);
            c.stroke_rounded_rect(card, 18.0, 1.2, theme::BORDER_BRIGHT);

            // Search bar
            let icon_cx = card.x + 28.0;
            let icon_cy = card.y + SEARCH_BAR_H * 0.5;
            c.draw_icon(Icon::Search, icon_cx, icon_cy, 19.0, theme::ACCENT);

            let input_x = card.x + 50.0;
            let input_max_w = card.w - 140.0;
            if self.query.is_empty() {
                c.draw_text_centered_y(
                    "Uygulama, dosya, hesap veya komut ara...",
                    input_x,
                    card.y,
                    SEARCH_BAR_H,
                    17.0,
                    false,
                    theme::TEXT_MUTED,
                    Some(input_max_w),
                );
            } else {
                let w = c.draw_text_centered_y(
                    &self.query,
                    input_x,
                    card.y,
                    SEARCH_BAR_H,
                    18.0,
                    false,
                    theme::TEXT_PRIMARY,
                    Some(input_max_w),
                );
                let blink = (self.opened_at.elapsed().as_millis() / 520) % 2 == 0;
                if blink {
                    c.fill_rounded_rect(
                        Rect::new(input_x + w + 2.0, card.y + 17.0, 2.0, 24.0),
                        1.0,
                        theme::ACCENT,
                    );
                }
            }

            // Right shortcut pill
            let esc_rect = Rect::new(card.x + card.w - 76.0, card.y + 17.0, 60.0, 24.0);
            c.fill_rounded_rect(esc_rect, 7.0, theme::BG_CARD);
            c.stroke_rounded_rect(esc_rect, 7.0, 1.0, theme::BORDER_SUBTLE);
            c.draw_text_centered("ESC", esc_rect, 11.0, true, theme::TEXT_SECONDARY);

            // Divider
            let div_y = card.y + SEARCH_BAR_H;
            c.draw_line(
                card.x + 14.0,
                div_y,
                card.x + card.w - 14.0,
                div_y,
                1.0,
                theme::BORDER_SUBTLE,
            );

            // Results list
            let mut ry = div_y + 8.0;
            if self.results.is_empty() {
                c.draw_text_centered(
                    "Eşleşen sonuç bulunamadı",
                    Rect::new(card.x + 16.0, ry, card.w - 32.0, 44.0),
                    13.5,
                    false,
                    theme::TEXT_MUTED,
                );
            } else {
                for (i, item) in self.results.iter().take(7).enumerate() {
                    let row = Rect::new(card.x + 10.0, ry, card.w - 20.0, ROW_H - 4.0);
                    self.row_rects.push(row);

                    let is_sel = i == self.selected;
                    let is_hov = self.hovered == Some(i);

                    if item.kind == ItemKind::Calculator {
                        c.fill_rounded_rect(
                            row,
                            11.0,
                            if is_sel {
                                Rgba::new(72, 56, 24, 235)
                            } else {
                                theme::AMBER_SOFT
                            },
                        );
                        c.stroke_rounded_rect(
                            row,
                            11.0,
                            1.1,
                            theme::AMBER.with_alpha(if is_sel { 180 } else { 90 }),
                        );
                    } else if is_sel {
                        c.fill_rounded_rect(row, 11.0, theme::BG_SELECTED);
                        c.stroke_rounded_rect(row, 11.0, 1.0, theme::ACCENT.with_alpha(150));
                        c.fill_rounded_rect(
                            Rect::new(row.x + 4.0, row.y + 10.0, 3.5, row.h - 20.0),
                            2.0,
                            theme::ACCENT,
                        );
                    } else if is_hov {
                        c.fill_rounded_rect(row, 11.0, theme::BG_CARD_HOVER);
                    }

                    let (icon, badge_bg, icon_fg, tag) = match item.kind {
                        ItemKind::App => (Icon::App, theme::ACCENT_SOFT, theme::ACCENT, "Uygulama"),
                        ItemKind::File => (Icon::File, Rgba::new(56, 189, 248, 42), Rgba::new(56, 189, 248, 255), "Dosya"),
                        ItemKind::Command => (Icon::Terminal, Rgba::new(168, 128, 255, 42), theme::VIOLET, "Komut"),
                        ItemKind::Web => (Icon::Globe, theme::EMERALD_SOFT, theme::EMERALD, "Web"),
                        ItemKind::Calculator => (Icon::Calculator, theme::AMBER_SOFT, theme::AMBER, "Hesap"),
                    };

                    let badge = Rect::new(row.x + 14.0, row.y + 7.0, 32.0, 32.0);
                    c.fill_rounded_rect(badge, 9.0, badge_bg);
                    c.draw_icon(icon, badge.x + 16.0, badge.y + 16.0, 15.0, icon_fg);

                    let tx = badge.x + badge.w + 12.0;
                    let text_max = row.w - 145.0;
                    c.draw_text(
                        &item.title,
                        tx,
                        row.y + 6.0,
                        14.0,
                        true,
                        if item.kind == ItemKind::Calculator {
                            theme::AMBER
                        } else {
                            theme::TEXT_PRIMARY
                        },
                        Some(text_max),
                    );
                    c.draw_text(
                        &item.subtitle,
                        tx,
                        row.y + 25.0,
                        11.5,
                        false,
                        theme::TEXT_SECONDARY,
                        Some(text_max),
                    );

                    // Right tag
                    let tag_rect = Rect::new(row.x + row.w - 82.0, row.y + 12.0, 70.0, 22.0);
                    c.fill_rounded_rect(
                        tag_rect,
                        6.0,
                        if is_sel {
                            Rgba::new(255, 255, 255, 24)
                        } else {
                            Rgba::new(255, 255, 255, 10)
                        },
                    );
                    c.draw_text_centered(
                        if is_sel { "Enter ↵" } else { tag },
                        tag_rect,
                        10.5,
                        is_sel,
                        if is_sel {
                            theme::TEXT_PRIMARY
                        } else {
                            theme::TEXT_MUTED
                        },
                    );

                    ry += ROW_H;
                }
            }

            // Footer
            let foot_y = card.y + card.h - FOOTER_H;
            c.draw_line(
                card.x + 14.0,
                foot_y,
                card.x + card.w - 14.0,
                foot_y,
                1.0,
                theme::BORDER_SUBTLE,
            );
            c.draw_text_centered_y(
                "↑↓ Seç  •  Enter Aç  •  g / yt Web Ara  •  250*1.18 Hesapla",
                card.x + 18.0,
                foot_y,
                FOOTER_H,
                11.0,
                false,
                theme::TEXT_MUTED,
                Some(card.w - 150.0),
            );
            let count_txt = format!("{total_apps} uygulama");
            let cw = c.measure_text(&count_txt, 11.0, false);
            c.draw_text_centered_y(
                &count_txt,
                card.x + card.w - cw - 18.0,
                foot_y,
                FOOTER_H,
                11.0,
                false,
                theme::TEXT_MUTED,
                None,
            );
        }

        let sx = (screen_w - pw as i32) / 2;
        let sy = (screen_h as f32 * 0.17) as i32;
        self.surface.present(hwnd, &pixmap, sx, sy);
        self.dirty = false;
    }
}
