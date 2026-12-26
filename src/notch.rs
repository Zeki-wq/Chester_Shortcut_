use crate::config::{self, AppConfig};
use crate::media::{MediaCommand, MediaController, MediaState};
use crate::render::{theme, Canvas, FontBook, Icon, LayeredSurface, Rect, Rgba};
use crate::sysinfo::{self, SystemMonitor};
use chrono::Local;
use std::path::Path;
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::UI::WindowsAndMessaging::MB_ICONASTERISK;

pub const PEEK_W: f32 = 120.0;
pub const PEEK_H: f32 = 7.0;
pub const COLLAPSED_W: f32 = 228.0;
pub const COLLAPSED_H: f32 = 32.0;
pub const EXPANDED_W: f32 = 510.0;
pub const EXPANDED_H: f32 = 274.0;
const SHADOW_PAD: f32 = 14.0;
const TOP_MARGIN: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotchTab {
    Media,
    Clipboard,
    Shelf,
    System,
    NotesTimer,
}

#[derive(Debug, Clone, PartialEq)]
enum HitAction {
    SwitchTab(NotchTab),
    OpenLauncher,
    TogglePin,
    CollapseNow,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    ToggleMute,
    VolumeSlider(Rect),
    ClipCopy(String),
    ClipPin(String),
    ClipDelete(String),
    ClipClearAll,
    ShelfAddDialog,
    ShelfCopyAll,
    ShelfCopyFile(String),
    ShelfOpenFile(String),
    ShelfRevealFile(String),
    ShelfRemoveFile(usize),
    ToggleAutostart,
    ToggleAutoHide,
    ToggleFullscreenHide,
    LockScreen,
    FocusNote,
    NoteCopy,
    NoteClear,
    TimerPreset(u64),
    TimerToggle,
    TimerReset,
}

#[derive(Debug, Clone)]
struct HitZone {
    rect: Rect,
    action: HitAction,
}

pub enum NotchEvent {
    None,
    OpenLauncher,
    RequestNoteFocus(bool),
    OpenFilePicker,
}

pub struct TimerState {
    pub total_secs: u64,
    pub remaining_secs: u64,
    pub running: bool,
    pub last_tick: Instant,
}

impl TimerState {
    pub fn new() -> Self {
        Self {
            total_secs: 25 * 60,
            remaining_secs: 25 * 60,
            running: false,
            last_tick: Instant::now(),
        }
    }

    pub fn set_minutes(&mut self, mins: u64) {
        self.total_secs = mins * 60;
        self.remaining_secs = self.total_secs;
        self.running = false;
        self.last_tick = Instant::now();
    }

    pub fn toggle(&mut self) {
        if self.remaining_secs == 0 {
            self.remaining_secs = self.total_secs;
        }
        self.running = !self.running;
        self.last_tick = Instant::now();
    }

    pub fn reset(&mut self) {
        self.running = false;
        self.remaining_secs = self.total_secs;
        self.last_tick = Instant::now();
    }

    /// Returns true if timer just completed.
    pub fn tick(&mut self) -> bool {
        if !self.running {
            return false;
        }
        let elapsed = self.last_tick.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let secs = elapsed.as_secs();
            self.last_tick = Instant::now();
            if secs >= self.remaining_secs {
                self.remaining_secs = 0;
                self.running = false;
                unsafe {
                    let _ = MessageBeep(MB_ICONASTERISK);
                }
                return true;
            } else {
                self.remaining_secs -= secs;
            }
        }
        false
    }

    pub fn formatted(&self) -> String {
        let m = self.remaining_secs / 60;
        let s = self.remaining_secs % 60;
        format!("{:02}:{:02}", m, s)
    }

    pub fn progress(&self) -> f32 {
        if self.total_secs == 0 {
            return 0.0;
        }
        1.0 - (self.remaining_secs as f32 / self.total_secs as f32)
    }
}

pub struct NotchState {
    pub active_tab: NotchTab,
    pub expand_t: f32,
    pub target_expanded: bool,
    pub pinned: bool,
    pub hovered: bool,
    pub mouse_pos: (f32, f32),
    pub leave_time: Option<Instant>,
    pub close_cooldown_until: Option<Instant>,
    pub dragging_volume: bool,
    pub volume_rect: Option<Rect>,
    pub note_editing: bool,
    pub clip_scroll: usize,
    pub shelf_scroll: usize,
    pub timer: TimerState,
    pub toast: Option<(String, Instant)>,
    pub autostart_cached: bool,
    pub hidden_by_fullscreen: bool,
    pub started_at: Instant,
    pub dirty: bool,
    hit_zones: Vec<HitZone>,
    pub surface: LayeredSurface,
}

impl NotchState {
    pub fn new() -> Self {
        Self {
            active_tab: NotchTab::Media,
            expand_t: 0.0,
            target_expanded: false,
            pinned: false,
            hovered: false,
            mouse_pos: (-1000.0, -1000.0),
            leave_time: None,
            close_cooldown_until: None,
            dragging_volume: false,
            volume_rect: None,
            note_editing: false,
            clip_scroll: 0,
            shelf_scroll: 0,
            timer: TimerState::new(),
            toast: None,
            autostart_cached: config::is_autostart_enabled(),
            hidden_by_fullscreen: false,
            started_at: Instant::now(),
            dirty: true,
            hit_zones: Vec::new(),
            surface: LayeredSurface::new(),
        }
    }

    pub fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
        self.dirty = true;
    }

    pub fn toggle_open(&mut self) {
        if self.target_expanded || self.pinned || self.expand_t > 0.5 {
            self.collapse_immediately();
        } else {
            self.close_cooldown_until = None;
            self.pinned = true;
            self.target_expanded = true;
            self.leave_time = None;
            self.dirty = true;
        }
    }

    pub fn collapse_immediately(&mut self) {
        self.pinned = false;
        self.target_expanded = false;
        self.note_editing = false;
        self.dragging_volume = false;
        self.leave_time = None;
        self.close_cooldown_until = Some(Instant::now() + Duration::from_millis(750));
        self.dirty = true;
    }

    fn base_collapsed_size(&self, cfg: &AppConfig) -> (f32, f32) {
        if cfg.auto_hide_notch && self.toast.is_none() {
            (PEEK_W, PEEK_H)
        } else {
            (COLLAPSED_W, COLLAPSED_H)
        }
    }

    pub fn current_card_size(&self, cfg: &AppConfig) -> (f32, f32) {
        let (bw, bh) = self.base_collapsed_size(cfg);
        let t = ease_out_cubic(self.expand_t);
        let w = lerp(bw, EXPANDED_W, t);
        let h = lerp(bh, EXPANDED_H, t);
        (w, h)
    }

    pub fn tick(&mut self, media: &MediaState) -> bool {
        let mut need_redraw = false;

        // Clear manual close cooldown once expired
        if let Some(until) = self.close_cooldown_until {
            if Instant::now() >= until {
                self.close_cooldown_until = None;
            }
        }

        // Timer countdown
        if self.timer.tick() {
            self.show_toast("Sayaç tamamlandı!");
            self.target_expanded = true;
            self.active_tab = NotchTab::NotesTimer;
            need_redraw = true;
        } else if self.timer.running {
            need_redraw = true;
        }

        // Toast expiration
        if let Some((_, ts)) = &self.toast {
            if ts.elapsed() > Duration::from_millis(2400) {
                self.toast = None;
                need_redraw = true;
            }
        }

        // Auto-collapse delay after cursor leaves
        if !self.hovered && !self.pinned && !self.note_editing && !self.dragging_volume {
            if let Some(left) = self.leave_time {
                if left.elapsed() >= Duration::from_millis(420) {
                    self.target_expanded = false;
                    self.leave_time = None;
                }
            }
        }

        // Smooth expand/collapse animation
        let goal = if self.target_expanded || self.pinned || self.note_editing {
            1.0
        } else {
            0.0
        };
        let diff = goal - self.expand_t;
        if diff.abs() > 0.004 {
            let speed = if goal > self.expand_t { 0.22 } else { 0.18 };
            self.expand_t = (self.expand_t + diff * speed).clamp(0.0, 1.0);
            need_redraw = true;
        } else if self.expand_t != goal {
            self.expand_t = goal;
            need_redraw = true;
        }

        // Animate equalizer bars when media is playing
        if media.is_playing && (self.expand_t < 0.2 || self.active_tab == NotchTab::Media) {
            need_redraw = true;
        }

        // Blink cursor when editing note
        if self.note_editing {
            need_redraw = true;
        }

        if self.dirty {
            need_redraw = true;
        }
        need_redraw
    }

    pub fn on_mouse_move(&mut self, lx: f32, ly: f32, sys: &mut SystemMonitor) {
        self.mouse_pos = (lx, ly);
        self.hovered = true;
        self.leave_time = None;
        let in_cooldown = self
            .close_cooldown_until
            .map(|u| Instant::now() < u)
            .unwrap_or(false);
        if !self.target_expanded && !in_cooldown {
            self.target_expanded = true;
        }
        if self.dragging_volume {
            if let Some(vr) = self.volume_rect {
                let pct = ((lx - vr.x) / vr.w).clamp(0.0, 1.0);
                sys.set_volume(pct);
            }
        }
        self.dirty = true;
    }

    pub fn on_mouse_leave(&mut self) {
        self.hovered = false;
        self.mouse_pos = (-1000.0, -1000.0);
        self.close_cooldown_until = None;
        self.leave_time = Some(Instant::now());
        self.dirty = true;
    }

    pub fn on_mouse_up(&mut self) {
        self.dragging_volume = false;
    }

    pub fn on_mouse_wheel(&mut self, delta: i16, cfg: &AppConfig) {
        let up = delta > 0;
        match self.active_tab {
            NotchTab::Clipboard => {
                let total = combined_clips(cfg).len();
                let max_scroll = total.saturating_sub(4);
                if up {
                    self.clip_scroll = self.clip_scroll.saturating_sub(1);
                } else {
                    self.clip_scroll = (self.clip_scroll + 1).min(max_scroll);
                }
                self.dirty = true;
            }
            NotchTab::Shelf => {
                let max_scroll = cfg.shelf_files.len().saturating_sub(4);
                if up {
                    self.shelf_scroll = self.shelf_scroll.saturating_sub(1);
                } else {
                    self.shelf_scroll = (self.shelf_scroll + 1).min(max_scroll);
                }
                self.dirty = true;
            }
            _ => {}
        }
    }

    pub fn on_mouse_down(
        &mut self,
        lx: f32,
        ly: f32,
        cfg: &mut AppConfig,
        media: &MediaController,
        sys: &mut SystemMonitor,
    ) -> NotchEvent {
        self.mouse_pos = (lx, ly);
        if self.expand_t < 0.6 {
            self.close_cooldown_until = None;
            self.target_expanded = true;
            self.dirty = true;
            return NotchEvent::None;
        }

        // Find top-most matching hit zone (last registered wins so action icons inside rows work)
        let action = self
            .hit_zones
            .iter()
            .rev()
            .find(|z| z.rect.contains(lx, ly))
            .map(|z| z.action.clone());

        let was_editing = self.note_editing;
        let Some(act) = action else {
            if was_editing {
                self.note_editing = false;
                self.dirty = true;
                return NotchEvent::RequestNoteFocus(false);
            }
            return NotchEvent::None;
        };

        if act != HitAction::FocusNote && was_editing {
            self.note_editing = false;
            cfg.save();
        }

        match act {
            HitAction::SwitchTab(tab) => {
                self.active_tab = tab;
                self.dirty = true;
                if was_editing {
                    return NotchEvent::RequestNoteFocus(false);
                }
            }
            HitAction::OpenLauncher => {
                return NotchEvent::OpenLauncher;
            }
            HitAction::TogglePin => {
                self.pinned = !self.pinned;
                self.show_toast(if self.pinned {
                    "Çentik sabitlendi"
                } else {
                    "Sabitleme kaldırıldı"
                });
            }
            HitAction::CollapseNow => {
                self.collapse_immediately();
                if was_editing {
                    return NotchEvent::RequestNoteFocus(false);
                }
            }
            HitAction::MediaPrev => {
                media.send(MediaCommand::Prev);
                self.dirty = true;
            }
            HitAction::MediaPlayPause => {
                media.send(MediaCommand::PlayPause);
                self.dirty = true;
            }
            HitAction::MediaNext => {
                media.send(MediaCommand::Next);
                self.dirty = true;
            }
            HitAction::ToggleMute => {
                sys.toggle_mute();
                self.dirty = true;
            }
            HitAction::VolumeSlider(vr) => {
                self.dragging_volume = true;
                self.volume_rect = Some(vr);
                let pct = ((lx - vr.x) / vr.w).clamp(0.0, 1.0);
                sys.set_volume(pct);
                self.dirty = true;
            }
            HitAction::ClipCopy(txt) => {
                if sysinfo::write_clipboard_text(&txt) {
                    self.show_toast("Panoya kopyalandı");
                }
            }
            HitAction::ClipPin(txt) => {
                cfg.toggle_pin_clip(&txt);
                self.dirty = true;
            }
            HitAction::ClipDelete(txt) => {
                cfg.pinned_clips.retain(|s| s != &txt);
                cfg.recent_clips.retain(|s| s != &txt);
                cfg.save();
                self.dirty = true;
            }
            HitAction::ClipClearAll => {
                cfg.recent_clips.clear();
                cfg.save();
                self.clip_scroll = 0;
                self.show_toast("Pano geçmişi temizlendi");
            }
            HitAction::ShelfAddDialog => {
                return NotchEvent::OpenFilePicker;
            }
            HitAction::ShelfCopyAll => {
                if sysinfo::write_clipboard_files(&cfg.shelf_files) {
                    self.show_toast("Tüm dosyalar panoya kopyalandı (Ctrl+V)");
                }
            }
            HitAction::ShelfCopyFile(path) => {
                if sysinfo::write_clipboard_files(&[path]) {
                    self.show_toast("Dosya panoya kopyalandı (Ctrl+V)");
                }
            }
            HitAction::ShelfOpenFile(path) => {
                sysinfo::open_shell(&path, None);
            }
            HitAction::ShelfRevealFile(path) => {
                sysinfo::reveal_in_explorer(&path);
            }
            HitAction::ShelfRemoveFile(idx) => {
                cfg.remove_shelf_file(idx);
                self.dirty = true;
            }
            HitAction::ToggleAutostart => {
                let next = !self.autostart_cached;
                match config::set_autostart(next) {
                    Ok(()) => {
                        self.autostart_cached = next;
                        self.show_toast(if next {
                            "Windows başlangıcına eklendi"
                        } else {
                            "Başlangıçtan kaldırıldı"
                        });
                    }
                    Err(e) => self.show_toast(e),
                }
            }
            HitAction::ToggleAutoHide => {
                cfg.auto_hide_notch = !cfg.auto_hide_notch;
                cfg.save();
                self.show_toast(if cfg.auto_hide_notch {
                    "Üst panel: Açılır-kapanır"
                } else {
                    "Üst panel: Sabit kompakt bar"
                });
            }
            HitAction::ToggleFullscreenHide => {
                cfg.hide_on_fullscreen = !cfg.hide_on_fullscreen;
                cfg.save();
                self.show_toast(if cfg.hide_on_fullscreen {
                    "Tam ekranda gizleme: Açık"
                } else {
                    "Tam ekranda gizleme: Kapalı"
                });
            }
            HitAction::LockScreen => {
                sysinfo::lock_screen();
            }
            HitAction::FocusNote => {
                self.note_editing = true;
                self.dirty = true;
                return NotchEvent::RequestNoteFocus(true);
            }
            HitAction::NoteCopy => {
                if sysinfo::write_clipboard_text(&cfg.notes) {
                    self.show_toast("Not panoya kopyalandı");
                }
            }
            HitAction::NoteClear => {
                cfg.notes.clear();
                cfg.save();
                self.show_toast("Not temizlendi");
            }
            HitAction::TimerPreset(mins) => {
                self.timer.set_minutes(mins);
                self.dirty = true;
            }
            HitAction::TimerToggle => {
                self.timer.toggle();
                self.dirty = true;
            }
            HitAction::TimerReset => {
                self.timer.reset();
                self.dirty = true;
            }
        }

        if was_editing && !self.note_editing {
            return NotchEvent::RequestNoteFocus(false);
        }
        NotchEvent::None
    }

    pub fn on_note_char(&mut self, ch: char, cfg: &mut AppConfig) {
        if !self.note_editing {
            return;
        }
        if ch == '\r' || ch == '\n' {
            if cfg.notes.chars().count() < 1200 {
                cfg.notes.push('\n');
                cfg.save();
                self.dirty = true;
            }
            return;
        }
        if ch.is_control() {
            return;
        }
        if cfg.notes.chars().count() < 1200 {
            cfg.notes.push(ch);
            cfg.save();
            self.dirty = true;
        }
    }

    pub fn on_note_backspace(&mut self, cfg: &mut AppConfig) {
        if !self.note_editing {
            return;
        }
        if cfg.notes.pop().is_some() {
            cfg.save();
            self.dirty = true;
        }
    }

    pub fn on_note_paste(&mut self, cfg: &mut AppConfig) {
        if !self.note_editing {
            return;
        }
        if let Some(txt) = sysinfo::read_clipboard_text() {
            let remaining = 1200usize.saturating_sub(cfg.notes.chars().count());
            let clean: String = txt.replace("\r\n", "\n").chars().take(remaining).collect();
            if !clean.is_empty() {
                cfg.notes.push_str(&clean);
                cfg.save();
                self.dirty = true;
            }
        }
    }

    pub fn on_files_dropped(&mut self, paths: Vec<String>, cfg: &mut AppConfig) {
        let mut added = 0usize;
        for p in paths {
            if cfg.add_shelf_file(p) {
                added += 1;
            }
        }
        if added > 0 {
            self.active_tab = NotchTab::Shelf;
            self.target_expanded = true;
            self.leave_time = Some(Instant::now() + Duration::from_secs(2));
            self.show_toast(format!("{added} dosya rafa eklendi"));
        }
    }

    pub fn render(
        &mut self,
        hwnd: HWND,
        fonts: &mut FontBook,
        scale: f32,
        screen_w: i32,
        cfg: &AppConfig,
        media: &MediaState,
        sys: &SystemMonitor,
    ) {
        let is_tucked = cfg.auto_hide_notch && self.toast.is_none() && self.expand_t < 0.08;
        let (cw, ch) = self.current_card_size(cfg);
        let pad_x = if is_tucked { 10.0 } else { SHADOW_PAD };
        let pad_top = if is_tucked { 0.0 } else { SHADOW_PAD };
        let pad_bottom = if is_tucked { 6.0 } else { SHADOW_PAD };

        let lw = cw + pad_x * 2.0;
        let lh = ch + pad_top + pad_bottom;
        let pw = (lw * scale).ceil() as u32;
        let ph = (lh * scale).ceil() as u32;
        let Some(mut pixmap) = Pixmap::new(pw, ph) else {
            return;
        };

        self.hit_zones.clear();
        let card = Rect::new(pad_x, pad_top, cw, ch);
        let radius = if is_tucked {
            5.0
        } else {
            lerp(16.0, 20.0, ease_out_cubic(self.expand_t))
        };

        {
            let mut c = Canvas::new(&mut pixmap, fonts, scale);
            if is_tucked {
                // Nearly invisible top-edge hover trigger strip (alpha = 1 catches mouse effortlessly)
                c.fill_rounded_rect(
                    Rect::new(0.0, 0.0, lw, lh),
                    4.0,
                    Rgba::new(12, 14, 20, 1),
                );
                // Sleek flush top handle pill (does not cover browser tabs)
                let handle = Rect::new(pad_x, -2.0, cw, ch + 2.0);
                c.fill_rounded_rect(handle, 6.0, Rgba::new(14, 16, 23, 228));
                c.stroke_rounded_rect(handle, 6.0, 1.0, theme::BORDER_SUBTLE);
                let accent = if media.is_playing {
                    theme::EMERALD
                } else if self.timer.running {
                    theme::AMBER
                } else {
                    theme::ACCENT.with_alpha(190)
                };
                let bar_w = 38.0;
                c.fill_rounded_rect(
                    Rect::new(card.x + (card.w - bar_w) * 0.5, 2.2, bar_w, 2.5),
                    1.5,
                    accent,
                );
            } else {
                c.draw_shadow(card, radius);
                c.fill_rounded_gradient(card, radius, theme::BG_TOP, theme::BG_DEEP);
                c.stroke_rounded_rect(
                    card,
                    radius,
                    1.1,
                    if self.expand_t > 0.5 {
                        theme::BORDER_BRIGHT
                    } else {
                        theme::BORDER_SUBTLE
                    },
                );

                if self.expand_t < 0.32 {
                    self.draw_collapsed(&mut c, card, media, sys);
                } else if self.expand_t > 0.72 {
                    self.draw_expanded(&mut c, card, cfg, media, sys);
                }
            }
        }

        let sx = (screen_w - pw as i32) / 2;
        let top_offset = if is_tucked {
            0.0
        } else {
            lerp(
                if cfg.auto_hide_notch && self.toast.is_none() {
                    0.0
                } else {
                    TOP_MARGIN
                },
                TOP_MARGIN,
                ease_out_cubic(self.expand_t),
            ) - pad_top
        };
        let sy = (top_offset * scale).round() as i32;
        self.surface.present(hwnd, &pixmap, sx, sy);
        self.dirty = false;
    }

    fn draw_collapsed(
        &self,
        c: &mut Canvas,
        card: Rect,
        media: &MediaState,
        sys: &SystemMonitor,
    ) {
        let now_str = Local::now().format("%H:%M").to_string();
        let cy = card.y + card.h * 0.5;

        // Left status indicator
        if media.is_playing {
            draw_equalizer(c, card.x + 14.0, cy, self.started_at.elapsed().as_secs_f32(), theme::EMERALD);
        } else if self.timer.running {
            c.fill_circle(card.x + 18.0, cy, 4.0, theme::AMBER);
        } else {
            c.fill_circle(card.x + 18.0, cy, 3.6, theme::ACCENT);
        }

        // Center text
        if let Some((ref toast_msg, _)) = self.toast {
            c.draw_text_centered_y(
                toast_msg,
                card.x + 30.0,
                card.y,
                card.h,
                11.5,
                true,
                theme::EMERALD,
                Some(card.w - 44.0),
            );
            return;
        }

        if self.timer.running {
            let t_str = format!("Sayaç {}", self.timer.formatted());
            c.draw_text_centered_y(
                &t_str,
                card.x + 30.0,
                card.y,
                card.h,
                12.0,
                true,
                theme::AMBER,
                Some(card.w - 86.0),
            );
            c.draw_text_centered_y(
                &now_str,
                card.x + card.w - 48.0,
                card.y,
                card.h,
                11.5,
                false,
                theme::TEXT_SECONDARY,
                None,
            );
        } else if media.has_session && media.is_playing {
            let label = if media.artist.is_empty() {
                media.title.clone()
            } else {
                format!("{} — {}", media.title, media.artist)
            };
            c.draw_text_centered_y(
                &label,
                card.x + 32.0,
                card.y,
                card.h,
                11.5,
                false,
                theme::TEXT_PRIMARY,
                Some(card.w - 86.0),
            );
            c.draw_text_centered_y(
                &now_str,
                card.x + card.w - 46.0,
                card.y,
                card.h,
                11.0,
                false,
                theme::TEXT_SECONDARY,
                None,
            );
        } else {
            c.draw_text_centered_y(
                &now_str,
                card.x + 30.0,
                card.y,
                card.h,
                12.5,
                true,
                theme::TEXT_PRIMARY,
                None,
            );
            let stat = format!(
                "CPU {:02.0}%  •  RAM {:02.0}%",
                sys.stats.cpu_percent, sys.stats.ram_percent
            );
            c.draw_text_centered_y(
                &stat,
                card.x + 76.0,
                card.y,
                card.h,
                11.0,
                false,
                theme::TEXT_SECONDARY,
                Some(card.w - 88.0),
            );
        }
    }

    fn draw_expanded(
        &mut self,
        c: &mut Canvas,
        card: Rect,
        cfg: &AppConfig,
        media: &MediaState,
        sys: &SystemMonitor,
    ) {
        let mx = self.mouse_pos.0;
        let my = self.mouse_pos.1;

        // Top Navigation Bar
        let nav_y = card.y + 10.0;
        let nav_h = 30.0;
        let tabs = [
            (NotchTab::Media, Icon::Music, "Medya"),
            (NotchTab::Clipboard, Icon::Clipboard, "Pano"),
            (NotchTab::Shelf, Icon::Folder, "Raf"),
            (NotchTab::System, Icon::Cpu, "Sistem"),
            (NotchTab::NotesTimer, Icon::Note, "Not"),
        ];

        let mut tx = card.x + 12.0;
        for (tab, icon, label) in tabs {
            let w = 70.0;
            let rect = Rect::new(tx, nav_y, w, nav_h);
            let active = self.active_tab == tab;
            let hov = rect.contains(mx, my);
            if active {
                c.fill_rounded_rect(rect, 9.0, theme::BG_SELECTED);
                c.stroke_rounded_rect(rect, 9.0, 1.0, theme::ACCENT.with_alpha(140));
            } else if hov {
                c.fill_rounded_rect(rect, 9.0, theme::BG_CARD_HOVER);
            }
            let fg = if active {
                theme::TEXT_PRIMARY
            } else {
                theme::TEXT_SECONDARY
            };
            c.draw_icon(icon, rect.x + 15.0, rect.y + rect.h * 0.5, 13.0, if active { theme::ACCENT } else { fg });
            c.draw_text_centered_y(label, rect.x + 26.0, rect.y, rect.h, 11.5, active, fg, None);

            // Live badge dots
            if tab == NotchTab::Shelf && !cfg.shelf_files.is_empty() {
                c.fill_circle(rect.x + rect.w - 6.0, rect.y + 7.0, 2.8, theme::ACCENT);
            } else if tab == NotchTab::NotesTimer && self.timer.running {
                c.fill_circle(rect.x + rect.w - 6.0, rect.y + 7.0, 2.8, theme::AMBER);
            } else if tab == NotchTab::Media && media.is_playing {
                c.fill_circle(rect.x + rect.w - 6.0, rect.y + 7.0, 2.8, theme::EMERALD);
            }

            self.hit_zones.push(HitZone {
                rect,
                action: HitAction::SwitchTab(tab),
            });
            tx += w + 4.0;
        }

        // Utility buttons on right: Launcher, Pin, Collapse (▲)
        let search_btn = Rect::new(card.x + card.w - 110.0, nav_y, 30.0, nav_h);
        c.fill_rounded_rect(
            search_btn,
            9.0,
            if search_btn.contains(mx, my) {
                theme::BG_CARD_HOVER
            } else {
                theme::BG_CARD
            },
        );
        c.draw_icon(Icon::Search, search_btn.x + 15.0, search_btn.y + 15.0, 13.5, theme::TEXT_PRIMARY);
        self.hit_zones.push(HitZone {
            rect: search_btn,
            action: HitAction::OpenLauncher,
        });

        let pin_btn = Rect::new(card.x + card.w - 76.0, nav_y, 30.0, nav_h);
        c.fill_rounded_rect(
            pin_btn,
            9.0,
            if self.pinned {
                theme::AMBER_SOFT
            } else if pin_btn.contains(mx, my) {
                theme::BG_CARD_HOVER
            } else {
                theme::BG_CARD
            },
        );
        c.draw_icon(
            Icon::Pin,
            pin_btn.x + 15.0,
            pin_btn.y + 15.0,
            13.5,
            if self.pinned {
                theme::AMBER
            } else {
                theme::TEXT_SECONDARY
            },
        );
        self.hit_zones.push(HitZone {
            rect: pin_btn,
            action: HitAction::TogglePin,
        });

        let close_btn = Rect::new(card.x + card.w - 42.0, nav_y, 30.0, nav_h);
        c.fill_rounded_rect(
            close_btn,
            9.0,
            if close_btn.contains(mx, my) {
                theme::ROSE_SOFT
            } else {
                theme::BG_CARD
            },
        );
        c.draw_icon(
            Icon::ChevronUp,
            close_btn.x + 15.0,
            close_btn.y + 15.0,
            14.0,
            if close_btn.contains(mx, my) {
                theme::ROSE
            } else {
                theme::TEXT_SECONDARY
            },
        );
        self.hit_zones.push(HitZone {
            rect: close_btn,
            action: HitAction::CollapseNow,
        });

        // Subtle divider
        let div_y = nav_y + nav_h + 8.0;
        c.draw_line(
            card.x + 12.0,
            div_y,
            card.x + card.w - 12.0,
            div_y,
            1.0,
            theme::BORDER_SUBTLE,
        );

        let body = Rect::new(
            card.x + 12.0,
            div_y + 8.0,
            card.w - 24.0,
            card.y + card.h - (div_y + 8.0) - 12.0,
        );

        match self.active_tab {
            NotchTab::Media => self.draw_tab_media(c, body, media, sys),
            NotchTab::Clipboard => self.draw_tab_clipboard(c, body, cfg),
            NotchTab::Shelf => self.draw_tab_shelf(c, body, cfg),
            NotchTab::System => self.draw_tab_system(c, body, cfg, sys),
            NotchTab::NotesTimer => self.draw_tab_notes_timer(c, body, cfg),
        }

        // Floating toast banner at bottom if active
        if let Some((ref msg, _)) = self.toast {
            let tw = (c.measure_text(msg, 11.5, true) + 28.0).min(card.w - 40.0);
            let tr = Rect::new(card.x + (card.w - tw) * 0.5, card.y + card.h - 32.0, tw, 24.0);
            c.fill_rounded_rect(tr, 12.0, Rgba::new(20, 56, 42, 245));
            c.stroke_rounded_rect(tr, 12.0, 1.0, theme::EMERALD.with_alpha(180));
            c.draw_text_centered(msg, tr, 11.5, true, theme::EMERALD);
        }
    }

    fn draw_tab_media(&mut self, c: &mut Canvas, body: Rect, media: &MediaState, sys: &SystemMonitor) {
        let mx = self.mouse_pos.0;
        let my = self.mouse_pos.1;

        let main_card = Rect::new(body.x, body.y, body.w, 138.0);
        c.fill_rounded_rect(main_card, 14.0, theme::BG_CARD);
        c.stroke_rounded_rect(main_card, 14.0, 1.0, theme::BORDER_SUBTLE);

        // Album visual tile
        let art = Rect::new(main_card.x + 14.0, main_card.y + 14.0, 74.0, 74.0);
        c.fill_rounded_gradient(
            art,
            13.0,
            if media.is_playing {
                Rgba::new(58, 92, 198, 255)
            } else {
                Rgba::new(40, 46, 66, 255)
            },
            if media.is_playing {
                Rgba::new(112, 62, 186, 255)
            } else {
                Rgba::new(26, 29, 42, 255)
            },
        );
        if media.is_playing {
            draw_equalizer(
                c,
                art.x + 26.0,
                art.y + art.h * 0.5,
                self.started_at.elapsed().as_secs_f32(),
                theme::TEXT_PRIMARY,
            );
        } else {
            c.draw_icon(Icon::Music, art.x + 37.0, art.y + 37.0, 26.0, theme::TEXT_SECONDARY);
        }

        // Metadata
        let info_x = art.x + art.w + 14.0;
        let info_w = main_card.w - 116.0;
        if media.has_session {
            let src_pill = Rect::new(info_x, main_card.y + 14.0, (c.measure_text(&media.source, 10.5, true) + 16.0).max(52.0), 20.0);
            c.fill_rounded_rect(src_pill, 6.0, if media.is_playing { theme::EMERALD_SOFT } else { theme::ACCENT_SOFT });
            c.draw_text_centered(
                &media.source,
                src_pill,
                10.5,
                true,
                if media.is_playing { theme::EMERALD } else { theme::ACCENT },
            );

            c.draw_text(&media.title, info_x, main_card.y + 39.0, 15.0, true, theme::TEXT_PRIMARY, Some(info_w));
            let artist = if media.artist.is_empty() { "Bilinmeyen Sanatçı" } else { &media.artist };
            c.draw_text(artist, info_x, main_card.y + 62.0, 12.5, false, theme::TEXT_SECONDARY, Some(info_w));
        } else {
            c.draw_text("Aktif medya oturumu yok", info_x, main_card.y + 28.0, 14.5, true, theme::TEXT_PRIMARY, Some(info_w));
            c.draw_text(
                "Spotify, YouTube veya VLC açınca buradan kontrol edebilirsin.",
                info_x,
                main_card.y + 52.0,
                11.5,
                false,
                theme::TEXT_MUTED,
                Some(info_w),
            );
        }

        // Playback Controls
        let ctrl_y = main_card.y + 96.0;
        let center_x = main_card.x + main_card.w * 0.5;
        let prev_r = Rect::new(center_x - 68.0, ctrl_y, 36.0, 32.0);
        let play_r = Rect::new(center_x - 20.0, ctrl_y - 2.0, 40.0, 36.0);
        let next_r = Rect::new(center_x + 32.0, ctrl_y, 36.0, 32.0);

        c.fill_rounded_rect(prev_r, 10.0, if prev_r.contains(mx, my) { theme::BG_CARD_HOVER } else { Rgba::new(255, 255, 255, 10) });
        c.draw_icon(Icon::Prev, prev_r.x + 18.0, prev_r.y + 16.0, 14.0, theme::TEXT_PRIMARY);
        self.hit_zones.push(HitZone { rect: prev_r, action: HitAction::MediaPrev });

        c.fill_rounded_rect(play_r, 12.0, if play_r.contains(mx, my) { Rgba::new(132, 166, 255, 255) } else { theme::ACCENT });
        c.draw_icon(
            if media.is_playing { Icon::Pause } else { Icon::Play },
            play_r.x + 20.0,
            play_r.y + 18.0,
            15.0,
            Rgba::new(12, 14, 22, 255),
        );
        self.hit_zones.push(HitZone { rect: play_r, action: HitAction::MediaPlayPause });

        c.fill_rounded_rect(next_r, 10.0, if next_r.contains(mx, my) { theme::BG_CARD_HOVER } else { Rgba::new(255, 255, 255, 10) });
        c.draw_icon(Icon::Next, next_r.x + 18.0, next_r.y + 16.0, 14.0, theme::TEXT_PRIMARY);
        self.hit_zones.push(HitZone { rect: next_r, action: HitAction::MediaNext });

        // Compact Volume Bar below
        let vol_card = Rect::new(body.x, main_card.y + main_card.h + 10.0, body.w, 46.0);
        self.draw_volume_row(c, vol_card, sys);
    }

    fn draw_tab_clipboard(&mut self, c: &mut Canvas, body: Rect, cfg: &AppConfig) {
        let mx = self.mouse_pos.0;
        let my = self.mouse_pos.1;
        let clips = combined_clips(cfg);

        // Header row
        let title = format!("Pano Geçmişi ({})", clips.len());
        c.draw_text(&title, body.x + 2.0, body.y + 2.0, 12.5, true, theme::TEXT_SECONDARY, None);

        if !cfg.recent_clips.is_empty() {
            let clr = Rect::new(body.x + body.w - 72.0, body.y - 2.0, 72.0, 22.0);
            c.fill_rounded_rect(clr, 7.0, if clr.contains(mx, my) { theme::ROSE_SOFT } else { theme::BG_CARD });
            c.draw_text_centered("Temizle", clr, 11.0, false, theme::ROSE);
            self.hit_zones.push(HitZone { rect: clr, action: HitAction::ClipClearAll });
        }

        if clips.is_empty() {
            let empty = Rect::new(body.x, body.y + 28.0, body.w, body.h - 32.0);
            c.fill_rounded_rect(empty, 12.0, theme::BG_CARD);
            c.draw_text_centered(
                "Henüz kopyalanan metin yok. Ctrl+C yaptığında burada listelenir.",
                empty,
                12.0,
                false,
                theme::TEXT_MUTED,
            );
            return;
        }

        let max_scroll = clips.len().saturating_sub(4);
        self.clip_scroll = self.clip_scroll.min(max_scroll);

        let mut ry = body.y + 26.0;
        for (text, is_pinned) in clips.into_iter().skip(self.clip_scroll).take(4) {
            let row = Rect::new(body.x, ry, body.w, 38.0);
            let hov = row.contains(mx, my);
            c.fill_rounded_rect(
                row,
                10.0,
                if hov { theme::BG_CARD_HOVER } else { theme::BG_CARD },
            );
            if is_pinned {
                c.stroke_rounded_rect(row, 10.0, 1.0, theme::AMBER.with_alpha(95));
            }
            self.hit_zones.push(HitZone {
                rect: row,
                action: HitAction::ClipCopy(text.clone()),
            });

            let preview = text.replace(['\r', '\n', '\t'], " ");
            c.draw_text_centered_y(
                preview.trim(),
                row.x + 12.0,
                row.y,
                row.h,
                12.0,
                false,
                theme::TEXT_PRIMARY,
                Some(row.w - 86.0),
            );

            let pin_r = Rect::new(row.x + row.w - 64.0, row.y + 6.0, 26.0, 26.0);
            c.fill_rounded_rect(
                pin_r,
                7.0,
                if is_pinned {
                    theme::AMBER_SOFT
                } else if pin_r.contains(mx, my) {
                    Rgba::new(255, 255, 255, 22)
                } else {
                    Rgba::new(0, 0, 0, 0)
                },
            );
            c.draw_icon(
                Icon::Pin,
                pin_r.x + 13.0,
                pin_r.y + 13.0,
                12.0,
                if is_pinned { theme::AMBER } else { theme::TEXT_MUTED },
            );
            self.hit_zones.push(HitZone {
                rect: pin_r,
                action: HitAction::ClipPin(text.clone()),
            });

            let del_r = Rect::new(row.x + row.w - 33.0, row.y + 6.0, 26.0, 26.0);
            c.fill_rounded_rect(
                del_r,
                7.0,
                if del_r.contains(mx, my) { theme::ROSE_SOFT } else { Rgba::new(0, 0, 0, 0) },
            );
            c.draw_icon(Icon::Trash, del_r.x + 13.0, del_r.y + 13.0, 12.0, theme::TEXT_MUTED);
            self.hit_zones.push(HitZone {
                rect: del_r,
                action: HitAction::ClipDelete(text),
            });

            ry += 42.0;
        }
    }

    fn draw_tab_shelf(&mut self, c: &mut Canvas, body: Rect, cfg: &AppConfig) {
        let mx = self.mouse_pos.0;
        let my = self.mouse_pos.1;

        c.draw_text(
            "Dosya Rafı (Sürükle-Bırak)",
            body.x + 2.0,
            body.y + 2.0,
            12.5,
            true,
            theme::TEXT_SECONDARY,
            None,
        );

        let add_r = Rect::new(body.x + body.w - 94.0, body.y - 2.0, 94.0, 23.0);
        c.fill_rounded_rect(add_r, 7.0, if add_r.contains(mx, my) { Rgba::new(130, 166, 255, 255) } else { theme::ACCENT_SOFT });
        c.draw_text_centered(
            "+ Dosya Ekle",
            add_r,
            11.0,
            true,
            if add_r.contains(mx, my) { Rgba::new(12, 14, 22, 255) } else { theme::ACCENT },
        );
        self.hit_zones.push(HitZone { rect: add_r, action: HitAction::ShelfAddDialog });

        if cfg.shelf_files.len() > 1 {
            let all_r = Rect::new(add_r.x - 108.0, body.y - 2.0, 102.0, 23.0);
            c.fill_rounded_rect(all_r, 7.0, if all_r.contains(mx, my) { theme::BG_CARD_HOVER } else { theme::BG_CARD });
            c.draw_text_centered("Tümünü Kopyala", all_r, 10.5, false, theme::TEXT_PRIMARY);
            self.hit_zones.push(HitZone { rect: all_r, action: HitAction::ShelfCopyAll });
        }

        if cfg.shelf_files.is_empty() {
            let drop = Rect::new(body.x, body.y + 28.0, body.w, body.h - 32.0);
            c.fill_rounded_rect(drop, 14.0, theme::BG_CARD);
            c.stroke_rounded_rect(drop, 14.0, 1.2, theme::ACCENT.with_alpha(95));
            c.draw_icon(Icon::Folder, drop.x + drop.w * 0.5, drop.y + 52.0, 28.0, theme::ACCENT);
            c.draw_text_centered(
                "Dosyaları çentiğin üzerine sürükle-bırak",
                Rect::new(drop.x, drop.y + 78.0, drop.w, 22.0),
                13.0,
                true,
                theme::TEXT_PRIMARY,
            );
            c.draw_text_centered(
                "Sonra tek tıkla kopyalayıp herhangi bir uygulamaya Ctrl+V yap",
                Rect::new(drop.x, drop.y + 102.0, drop.w, 20.0),
                11.0,
                false,
                theme::TEXT_MUTED,
            );
            return;
        }

        let max_scroll = cfg.shelf_files.len().saturating_sub(4);
        self.shelf_scroll = self.shelf_scroll.min(max_scroll);

        let mut ry = body.y + 26.0;
        for (offset, path_str) in cfg.shelf_files.iter().skip(self.shelf_scroll).take(4).enumerate() {
            let real_idx = self.shelf_scroll + offset;
            let row = Rect::new(body.x, ry, body.w, 38.0);
            c.fill_rounded_rect(row, 10.0, if row.contains(mx, my) { theme::BG_CARD_HOVER } else { theme::BG_CARD });

            let p = Path::new(path_str);
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or(path_str);
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_uppercase())
                .unwrap_or_else(|| if p.is_dir() { "DIR".into() } else { "DOS".into() });
            let ext_short: String = ext.chars().take(4).collect();
            let size_str = sysinfo::format_file_size(path_str);

            let badge = Rect::new(row.x + 8.0, row.y + 7.0, 38.0, 24.0);
            c.fill_rounded_rect(badge, 6.0, theme::ACCENT_SOFT);
            c.draw_text_centered(&ext_short, badge, 9.5, true, theme::ACCENT);

            c.draw_text(name, row.x + 54.0, row.y + 5.0, 12.0, true, theme::TEXT_PRIMARY, Some(row.w - 178.0));
            c.draw_text(&size_str, row.x + 54.0, row.y + 21.0, 10.5, false, theme::TEXT_MUTED, Some(120.0));

            // Buttons: Copy (CF_HDROP), Open, Reveal, Remove
            let b_copy = Rect::new(row.x + row.w - 116.0, row.y + 6.0, 26.0, 26.0);
            let b_open = Rect::new(row.x + row.w - 87.0, row.y + 6.0, 26.0, 26.0);
            let b_dir = Rect::new(row.x + row.w - 58.0, row.y + 6.0, 26.0, 26.0);
            let b_del = Rect::new(row.x + row.w - 29.0, row.y + 6.0, 24.0, 26.0);

            for (r, icon, col, act) in [
                (b_copy, Icon::Copy, theme::EMERALD, HitAction::ShelfCopyFile(path_str.clone())),
                (b_open, Icon::ExternalLink, theme::ACCENT, HitAction::ShelfOpenFile(path_str.clone())),
                (b_dir, Icon::Folder, theme::TEXT_SECONDARY, HitAction::ShelfRevealFile(path_str.clone())),
                (b_del, Icon::Trash, theme::ROSE, HitAction::ShelfRemoveFile(real_idx)),
            ] {
                if r.contains(mx, my) {
                    c.fill_rounded_rect(r, 6.0, Rgba::new(255, 255, 255, 22));
                }
                c.draw_icon(icon, r.x + r.w * 0.5, r.y + r.h * 0.5, 12.0, col);
                self.hit_zones.push(HitZone { rect: r, action: act });
            }

            ry += 42.0;
        }
    }

    fn draw_tab_system(
        &mut self,
        c: &mut Canvas,
        body: Rect,
        cfg: &AppConfig,
        sys: &SystemMonitor,
    ) {
        let mx = self.mouse_pos.0;
        let my = self.mouse_pos.1;

        // 3 metric cards
        let gap = 8.0;
        let cw = (body.w - gap * 2.0) / 3.0;
        let ch = 78.0;

        // CPU
        let r_cpu = Rect::new(body.x, body.y, cw, ch);
        c.fill_rounded_rect(r_cpu, 12.0, theme::BG_CARD);
        c.draw_text("CPU", r_cpu.x + 12.0, r_cpu.y + 10.0, 11.0, true, theme::TEXT_MUTED, None);
        c.draw_text(
            &format!("{:.0}%", sys.stats.cpu_percent),
            r_cpu.x + 12.0,
            r_cpu.y + 27.0,
            21.0,
            true,
            theme::TEXT_PRIMARY,
            None,
        );
        draw_bar(c, Rect::new(r_cpu.x + 12.0, r_cpu.y + 59.0, cw - 24.0, 6.0), sys.stats.cpu_percent / 100.0, theme::ACCENT);

        // RAM
        let r_ram = Rect::new(body.x + cw + gap, body.y, cw, ch);
        c.fill_rounded_rect(r_ram, 12.0, theme::BG_CARD);
        c.draw_text("BELLEK (RAM)", r_ram.x + 12.0, r_ram.y + 10.0, 11.0, true, theme::TEXT_MUTED, None);
        c.draw_text(
            &format!("{:.0}%", sys.stats.ram_percent),
            r_ram.x + 12.0,
            r_ram.y + 27.0,
            21.0,
            true,
            theme::TEXT_PRIMARY,
            None,
        );
        let ram_sub = format!("{:.1}/{:.0} GB", sys.stats.ram_used_gb, sys.stats.ram_total_gb);
        c.draw_text(&ram_sub, r_ram.x + 68.0, r_ram.y + 34.0, 10.5, false, theme::TEXT_SECONDARY, Some(cw - 74.0));
        draw_bar(c, Rect::new(r_ram.x + 12.0, r_ram.y + 59.0, cw - 24.0, 6.0), sys.stats.ram_percent / 100.0, theme::VIOLET);

        // Clock / Battery
        let r_clk = Rect::new(body.x + (cw + gap) * 2.0, body.y, cw, ch);
        c.fill_rounded_rect(r_clk, 12.0, theme::BG_CARD);
        let now = Local::now();
        let label3 = if let Some(bat) = sys.stats.battery_percent {
            if sys.stats.battery_charging {
                format!("PİL %{bat} ⚡")
            } else {
                format!("PİL %{bat}")
            }
        } else {
            "SAAT".to_string()
        };
        c.draw_text(&label3, r_clk.x + 12.0, r_clk.y + 10.0, 11.0, true, theme::TEXT_MUTED, None);
        c.draw_text(
            &now.format("%H:%M").to_string(),
            r_clk.x + 12.0,
            r_clk.y + 27.0,
            21.0,
            true,
            theme::TEXT_PRIMARY,
            None,
        );
        c.draw_text(
            &now.format("%d.%m.%Y").to_string(),
            r_clk.x + 12.0,
            r_clk.y + 55.0,
            11.0,
            false,
            theme::TEXT_SECONDARY,
            None,
        );

        // Volume row
        let vol_card = Rect::new(body.x, body.y + ch + 10.0, body.w, 46.0);
        self.draw_volume_row(c, vol_card, sys);

        // Quick Toggles row (4 compact pills: Autostart, Auto-Hide, Fullscreen Hide, Lock)
        let btn_y = vol_card.y + vol_card.h + 10.0;
        let btn_h = 46.0;
        let gap4 = 6.0;
        let bw = (body.w - gap4 * 3.0) / 4.0;

        let b_auto = Rect::new(body.x, btn_y, bw, btn_h);
        c.fill_rounded_rect(
            b_auto,
            11.0,
            if self.autostart_cached {
                theme::EMERALD_SOFT
            } else if b_auto.contains(mx, my) {
                theme::BG_CARD_HOVER
            } else {
                theme::BG_CARD
            },
        );
        if self.autostart_cached {
            c.stroke_rounded_rect(b_auto, 11.0, 1.0, theme::EMERALD.with_alpha(120));
        }
        c.draw_text_centered(
            "Başlangıçta",
            Rect::new(b_auto.x, b_auto.y + 6.0, b_auto.w, 18.0),
            10.5,
            true,
            theme::TEXT_PRIMARY,
        );
        c.draw_text_centered(
            if self.autostart_cached { "Açık" } else { "Kapalı" },
            Rect::new(b_auto.x, b_auto.y + 24.0, b_auto.w, 16.0),
            10.0,
            false,
            if self.autostart_cached { theme::EMERALD } else { theme::TEXT_MUTED },
        );
        self.hit_zones.push(HitZone { rect: b_auto, action: HitAction::ToggleAutostart });

        let b_hide = Rect::new(body.x + bw + gap4, btn_y, bw, btn_h);
        c.fill_rounded_rect(
            b_hide,
            11.0,
            if cfg.auto_hide_notch {
                theme::ACCENT_SOFT
            } else if b_hide.contains(mx, my) {
                theme::BG_CARD_HOVER
            } else {
                theme::BG_CARD
            },
        );
        if cfg.auto_hide_notch {
            c.stroke_rounded_rect(b_hide, 11.0, 1.0, theme::ACCENT.with_alpha(120));
        }
        c.draw_text_centered(
            "Üst Panel",
            Rect::new(b_hide.x, b_hide.y + 6.0, b_hide.w, 18.0),
            10.5,
            true,
            theme::TEXT_PRIMARY,
        );
        c.draw_text_centered(
            if cfg.auto_hide_notch { "Açılır-Kapanır" } else { "Sabit Bar" },
            Rect::new(b_hide.x, b_hide.y + 24.0, b_hide.w, 16.0),
            10.0,
            false,
            if cfg.auto_hide_notch { theme::ACCENT } else { theme::TEXT_MUTED },
        );
        self.hit_zones.push(HitZone { rect: b_hide, action: HitAction::ToggleAutoHide });

        let b_fs = Rect::new(body.x + (bw + gap4) * 2.0, btn_y, bw, btn_h);
        c.fill_rounded_rect(
            b_fs,
            11.0,
            if cfg.hide_on_fullscreen {
                theme::ACCENT_SOFT
            } else if b_fs.contains(mx, my) {
                theme::BG_CARD_HOVER
            } else {
                theme::BG_CARD
            },
        );
        c.draw_text_centered(
            "Tam Ekran",
            Rect::new(b_fs.x, b_fs.y + 6.0, b_fs.w, 18.0),
            10.5,
            true,
            theme::TEXT_PRIMARY,
        );
        c.draw_text_centered(
            if cfg.hide_on_fullscreen { "Gizle" } else { "Göster" },
            Rect::new(b_fs.x, b_fs.y + 24.0, b_fs.w, 16.0),
            10.0,
            false,
            if cfg.hide_on_fullscreen { theme::ACCENT } else { theme::TEXT_MUTED },
        );
        self.hit_zones.push(HitZone { rect: b_fs, action: HitAction::ToggleFullscreenHide });

        let b_lock = Rect::new(body.x + (bw + gap4) * 3.0, btn_y, bw, btn_h);
        c.fill_rounded_rect(
            b_lock,
            11.0,
            if b_lock.contains(mx, my) { theme::ROSE_SOFT } else { theme::BG_CARD },
        );
        c.draw_icon(Icon::Lock, b_lock.x + b_lock.w * 0.5, b_lock.y + 15.0, 14.0, theme::ROSE);
        c.draw_text_centered(
            "Kilitle",
            Rect::new(b_lock.x, b_lock.y + 26.0, b_lock.w, 16.0),
            10.0,
            true,
            theme::TEXT_PRIMARY,
        );
        self.hit_zones.push(HitZone { rect: b_lock, action: HitAction::LockScreen });
    }

    fn draw_tab_notes_timer(&mut self, c: &mut Canvas, body: Rect, cfg: &AppConfig) {
        let mx = self.mouse_pos.0;
        let my = self.mouse_pos.1;
        let gap = 10.0;
        let left_w = body.w * 0.58;
        let right_w = body.w - left_w - gap;

        // Left: Quick Notes
        let note_card = Rect::new(body.x, body.y, left_w, body.h - 4.0);
        c.fill_rounded_rect(note_card, 13.0, theme::BG_CARD);
        c.stroke_rounded_rect(
            note_card,
            13.0,
            if self.note_editing { 1.4 } else { 1.0 },
            if self.note_editing {
                theme::ACCENT
            } else {
                theme::BORDER_SUBTLE
            },
        );
        self.hit_zones.push(HitZone {
            rect: note_card,
            action: HitAction::FocusNote,
        });

        c.draw_text(
            if self.note_editing {
                "Hızlı Not (Yazılıyor...)"
            } else {
                "Hızlı Not (Yazmak için tıkla)"
            },
            note_card.x + 12.0,
            note_card.y + 9.0,
            11.0,
            true,
            if self.note_editing { theme::ACCENT } else { theme::TEXT_MUTED },
            None,
        );

        let b_copy = Rect::new(note_card.x + note_card.w - 58.0, note_card.y + 6.0, 24.0, 22.0);
        let b_clr = Rect::new(note_card.x + note_card.w - 30.0, note_card.y + 6.0, 24.0, 22.0);
        if b_copy.contains(mx, my) {
            c.fill_rounded_rect(b_copy, 6.0, Rgba::new(255, 255, 255, 20));
        }
        c.draw_icon(Icon::Copy, b_copy.x + 12.0, b_copy.y + 11.0, 11.5, theme::TEXT_SECONDARY);
        self.hit_zones.push(HitZone { rect: b_copy, action: HitAction::NoteCopy });

        if b_clr.contains(mx, my) {
            c.fill_rounded_rect(b_clr, 6.0, theme::ROSE_SOFT);
        }
        c.draw_icon(Icon::Trash, b_clr.x + 12.0, b_clr.y + 11.0, 11.5, theme::ROSE);
        self.hit_zones.push(HitZone { rect: b_clr, action: HitAction::NoteClear });

        let text_area = Rect::new(
            note_card.x + 12.0,
            note_card.y + 32.0,
            note_card.w - 24.0,
            note_card.h - 42.0,
        );
        let blink = (self.started_at.elapsed().as_millis() / 520) % 2 == 0;
        if cfg.notes.is_empty() && !self.note_editing {
            c.draw_text("Buraya tıklayıp not al...", text_area.x, text_area.y, 12.0, false, theme::TEXT_MUTED, None);
        } else {
            c.draw_wrapped_text(
                &cfg.notes,
                text_area,
                12.0,
                theme::TEXT_PRIMARY,
                self.note_editing && blink,
            );
        }

        // Right: Pomodoro / Countdown Timer
        let t_card = Rect::new(body.x + left_w + gap, body.y, right_w, body.h - 4.0);
        c.fill_rounded_rect(t_card, 13.0, theme::BG_CARD);
        c.stroke_rounded_rect(
            t_card,
            13.0,
            1.0,
            if self.timer.running {
                theme::AMBER.with_alpha(130)
            } else {
                theme::BORDER_SUBTLE
            },
        );

        c.draw_text("SAYAÇ / POMODORO", t_card.x + 12.0, t_card.y + 9.0, 10.5, true, theme::TEXT_MUTED, None);

        c.draw_text_centered(
            &self.timer.formatted(),
            Rect::new(t_card.x, t_card.y + 32.0, t_card.w, 42.0),
            30.0,
            true,
            if self.timer.running { theme::AMBER } else { theme::TEXT_PRIMARY },
        );

        draw_bar(
            c,
            Rect::new(t_card.x + 14.0, t_card.y + 82.0, t_card.w - 28.0, 6.0),
            self.timer.progress(),
            theme::AMBER,
        );

        // Preset chips
        let presets: [u64; 4] = [5, 15, 25, 45];
        let pw = (t_card.w - 24.0 - 12.0) / 4.0;
        let py = t_card.y + 100.0;
        for (i, mins) in presets.iter().enumerate() {
            let pr = Rect::new(t_card.x + 12.0 + i as f32 * (pw + 4.0), py, pw, 26.0);
            let active = self.timer.total_secs == mins * 60;
            c.fill_rounded_rect(
                pr,
                7.0,
                if active {
                    theme::AMBER_SOFT
                } else if pr.contains(mx, my) {
                    theme::BG_CARD_HOVER
                } else {
                    Rgba::new(255, 255, 255, 10)
                },
            );
            c.draw_text_centered(
                &format!("{mins}d"),
                pr,
                11.0,
                active,
                if active { theme::AMBER } else { theme::TEXT_SECONDARY },
            );
            self.hit_zones.push(HitZone { rect: pr, action: HitAction::TimerPreset(*mins) });
        }

        // Start/Pause & Reset buttons
        let act_y = t_card.y + 138.0;
        let start_r = Rect::new(t_card.x + 12.0, act_y, t_card.w - 76.0, 34.0);
        let reset_r = Rect::new(start_r.x + start_r.w + 6.0, act_y, 46.0, 34.0);

        c.fill_rounded_rect(
            start_r,
            9.0,
            if self.timer.running {
                theme::AMBER
            } else {
                theme::EMERALD
            },
        );
        c.draw_text_centered(
            if self.timer.running { "Duraklat" } else { "Başlat" },
            start_r,
            12.0,
            true,
            Rgba::new(12, 14, 22, 255),
        );
        self.hit_zones.push(HitZone { rect: start_r, action: HitAction::TimerToggle });

        c.fill_rounded_rect(
            reset_r,
            9.0,
            if reset_r.contains(mx, my) { theme::BG_CARD_HOVER } else { Rgba::new(255, 255, 255, 12) },
        );
        c.draw_icon(Icon::Refresh, reset_r.x + 23.0, reset_r.y + 17.0, 14.0, theme::TEXT_PRIMARY);
        self.hit_zones.push(HitZone { rect: reset_r, action: HitAction::TimerReset });
    }

    fn draw_volume_row(&mut self, c: &mut Canvas, card: Rect, sys: &SystemMonitor) {
        let mx = self.mouse_pos.0;
        let my = self.mouse_pos.1;
        c.fill_rounded_rect(card, 12.0, theme::BG_CARD);

        let mute_r = Rect::new(card.x + 8.0, card.y + 8.0, 30.0, 30.0);
        if mute_r.contains(mx, my) {
            c.fill_rounded_rect(mute_r, 8.0, theme::BG_CARD_HOVER);
        }
        c.draw_icon(
            if sys.stats.muted || sys.stats.volume < 0.01 {
                Icon::VolumeMute
            } else {
                Icon::VolumeHigh
            },
            mute_r.x + 15.0,
            mute_r.y + 15.0,
            15.0,
            if sys.stats.muted { theme::ROSE } else { theme::TEXT_PRIMARY },
        );
        self.hit_zones.push(HitZone { rect: mute_r, action: HitAction::ToggleMute });

        let slider_hit = Rect::new(card.x + 48.0, card.y + 8.0, card.w - 104.0, 30.0);
        let track = Rect::new(slider_hit.x, card.y + 19.0, slider_hit.w, 8.0);
        let fill_pct = if sys.stats.muted { 0.0 } else { sys.stats.volume };
        draw_bar(c, track, fill_pct, if sys.stats.muted { theme::ROSE } else { theme::ACCENT });

        // Slider thumb
        let thumb_x = track.x + track.w * fill_pct;
        c.fill_circle(thumb_x, track.y + 4.0, 7.0, theme::TEXT_PRIMARY);
        self.volume_rect = Some(track);
        self.hit_zones.push(HitZone {
            rect: slider_hit,
            action: HitAction::VolumeSlider(track),
        });

        let pct_str = if sys.stats.muted {
            "Sessiz".to_string()
        } else {
            format!("{:.0}%", sys.stats.volume * 100.0)
        };
        c.draw_text_centered(
            &pct_str,
            Rect::new(card.x + card.w - 50.0, card.y, 44.0, card.h),
            11.5,
            true,
            theme::TEXT_SECONDARY,
        );
    }
}

fn combined_clips(cfg: &AppConfig) -> Vec<(String, bool)> {
    let mut list: Vec<(String, bool)> = Vec::new();
    for p in &cfg.pinned_clips {
        list.push((p.clone(), true));
    }
    for r in &cfg.recent_clips {
        if !cfg.pinned_clips.contains(r) {
            list.push((r.clone(), false));
        }
    }
    list
}

fn draw_bar(c: &mut Canvas, rect: Rect, ratio: f32, color: Rgba) {
    let r = rect.h * 0.5;
    c.fill_rounded_rect(rect, r, Rgba::new(255, 255, 255, 18));
    let fw = (rect.w * ratio.clamp(0.0, 1.0)).max(if ratio > 0.01 { rect.h } else { 0.0 });
    if fw > 0.5 {
        c.fill_rounded_rect(Rect::new(rect.x, rect.y, fw, rect.h), r, color);
    }
}

fn draw_equalizer(c: &mut Canvas, x: f32, cy: f32, t: f32, color: Rgba) {
    let freqs = [6.5f32, 9.2, 7.8];
    let phases = [0.0f32, 1.4, 2.7];
    for i in 0..3 {
        let wave = ((t * freqs[i] + phases[i]).sin() * 0.5 + 0.5).clamp(0.18, 1.0);
        let h = 4.0 + wave * 11.0;
        c.fill_rounded_rect(
            Rect::new(x + i as f32 * 4.5, cy - h * 0.5, 2.8, h),
            1.4,
            color,
        );
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
