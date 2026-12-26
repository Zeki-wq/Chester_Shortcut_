#![windows_subsystem = "windows"]

use fontdue::{Font, FontSettings, Metrics};
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs;
use std::mem::size_of;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tiny_skia::{
    Color, FillRule, GradientStop, LinearGradient, Paint, PathBuilder, Pixmap, Point, SpreadMode,
    Stroke, Transform,
};
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS,
    HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellExecuteW, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics,
    GetWindowRect, KillTimer, LoadCursorW, PostQuitMessage, RegisterClassExW, SetTimer,
    TranslateMessage, UpdateLayeredWindow, CS_HREDRAW, CS_VREDRAW, IDC_ARROW, MSG, SM_CXSCREEN,
    SM_CYSCREEN, SW_SHOWNORMAL, ULW_ALPHA, WM_DESTROY, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_POPUP, WS_VISIBLE,
};

const APP_PAYLOAD: &[u8] = include_bytes!("../../dist/chester-island.exe");
const APP_VERSION: &str = "0.2.0";
const APP_NAME: &str = "Chester Island";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\ChesterIsland";
const CREATE_NO_WINDOW: u32 = 0x08000000;

const WIN_W: f32 = 520.0;
const WIN_H: f32 = 424.0;
const PAD: f32 = 16.0;
const TIMER_POLL: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Install,
    Uninstall,
}

#[derive(Clone, PartialEq)]
enum Stage {
    Ready,
    Working { progress: f32, status: String },
    Done { message: String, launched: bool },
    Error(String),
}

#[derive(Clone, Copy)]
struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
    fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Clone, Copy)]
struct Rgba(u8, u8, u8, u8);
impl Rgba {
    fn skia(self) -> Color {
        Color::from_rgba8(self.0, self.1, self.2, self.3)
    }
}

#[derive(Clone, PartialEq)]
enum HitAction {
    Close,
    ToggleDesktop,
    ToggleAutostart,
    ToggleLaunch,
    StartAction,
    Finish,
}

struct SetupApp {
    hwnd: HWND,
    mode: Mode,
    scale: f32,
    pos_x: i32,
    pos_y: i32,
    dragging: bool,
    drag_offset: (i32, i32),
    mouse: (f32, f32),
    create_desktop: bool,
    enable_autostart: bool,
    launch_after: bool,
    install_dir: PathBuf,
    stage: Arc<Mutex<Stage>>,
    hits: Vec<(Rect, HitAction)>,
    fonts: FontBook,
    surface: LayeredSurface,
    dirty: bool,
}

thread_local! {
    static SETUP: RefCell<Option<SetupApp>> = const { RefCell::new(None) };
}

fn with_setup<R>(f: impl FnOnce(&mut SetupApp) -> R) -> Option<R> {
    SETUP.with(|cell| {
        if let Ok(mut b) = cell.try_borrow_mut() {
            b.as_mut().map(f)
        } else {
            None
        }
    })
}

fn default_install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\ProgramData"));
    base.join("Programs").join("ChesterIsland")
}

fn main() {
    let uninstall_mode = std::env::args().any(|a| a.eq_ignore_ascii_case("--uninstall"));

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let class_name = to_wide("ChesterIslandSetupClass");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            hCursor: cursor,
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let dpi = GetDpiForSystem().max(96) as f32;
        let scale = dpi / 96.0;
        let pw = ((WIN_W + PAD * 2.0) * scale).ceil() as i32;
        let ph = ((WIN_H + PAD * 2.0) * scale).ceil() as i32;
        let sw = GetSystemMetrics(SM_CXSCREEN).max(800);
        let sh = GetSystemMetrics(SM_CYSCREEN).max(600);
        let pos_x = (sw - pw) / 2;
        let pos_y = (sh - ph) / 2;

        let title = to_wide(if uninstall_mode {
            "Chester Island Kaldır"
        } else {
            "Chester Island Kurulum"
        });
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED,
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            pos_x,
            pos_y,
            pw,
            ph,
            HWND::default(),
            None,
            hinstance,
            None,
        )
        .expect("Kurulum penceresi oluşturulamadı");

        let mut app = SetupApp {
            hwnd,
            mode: if uninstall_mode { Mode::Uninstall } else { Mode::Install },
            scale,
            pos_x,
            pos_y,
            dragging: false,
            drag_offset: (0, 0),
            mouse: (-1000.0, -1000.0),
            create_desktop: true,
            enable_autostart: true,
            launch_after: true,
            install_dir: default_install_dir(),
            stage: Arc::new(Mutex::new(Stage::Ready)),
            hits: Vec::new(),
            fonts: FontBook::load(),
            surface: LayeredSurface::new(),
            dirty: true,
        };
        app.render();

        SETUP.with(|cell| {
            *cell.borrow_mut() = Some(app);
        });

        SetTimer(hwnd, TIMER_POLL, 33, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = KillTimer(hwnd, TIMER_POLL);
        CoUninitialize();
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TIMER => {
            with_setup(|app| {
                let working = matches!(
                    app.stage.lock().ok().as_deref(),
                    Some(Stage::Working { .. }) | Some(Stage::Done { .. }) | Some(Stage::Error(_))
                );
                if app.dirty || working {
                    app.render();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let lx = (lparam.0 & 0xFFFF) as i16 as f32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            with_setup(|app| {
                if app.dragging {
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_ok() {
                        app.pos_x = pt.x - app.drag_offset.0;
                        app.pos_y = pt.y - app.drag_offset.1;
                        app.dirty = true;
                        app.render();
                    }
                } else {
                    app.mouse = (lx / app.scale, ly / app.scale);
                    app.dirty = true;
                    app.render();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let lx = (lparam.0 & 0xFFFF) as i16 as f32;
            let ly = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            with_setup(|app| {
                let sx = lx / app.scale;
                let sy = ly / app.scale;
                let act = app
                    .hits
                    .iter()
                    .rev()
                    .find(|(r, _)| r.contains(sx, sy))
                    .map(|(_, a)| a.clone());

                if let Some(action) = act {
                    match action {
                        HitAction::Close | HitAction::Finish => {
                            let done_stage = app.stage.lock().ok().map(|g| g.clone());
                            if let Some(Stage::Done { launched: false, .. }) = done_stage {
                                if app.mode == Mode::Install && app.launch_after {
                                    let exe = app.install_dir.join("chester-island.exe");
                                    if exe.exists() {
                                        open_shell(&exe.to_string_lossy(), None);
                                    }
                                }
                            }
                            PostQuitMessage(0);
                        }
                        HitAction::ToggleDesktop => {
                            app.create_desktop = !app.create_desktop;
                            app.dirty = true;
                        }
                        HitAction::ToggleAutostart => {
                            app.enable_autostart = !app.enable_autostart;
                            app.dirty = true;
                        }
                        HitAction::ToggleLaunch => {
                            app.launch_after = !app.launch_after;
                            app.dirty = true;
                        }
                        HitAction::StartAction => {
                            app.begin_operation();
                        }
                    }
                    app.render();
                } else if sy >= PAD && sy <= PAD + 66.0 {
                    // Drag frameless window from top header
                    let mut pt = POINT::default();
                    let mut wr = windows::Win32::Foundation::RECT::default();
                    if GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut wr).is_ok() {
                        app.dragging = true;
                        app.drag_offset = (pt.x - wr.left, pt.y - wr.top);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            with_setup(|app| {
                app.dragging = false;
            });
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

impl SetupApp {
    fn begin_operation(&mut self) {
        let stage = Arc::clone(&self.stage);
        let dir = self.install_dir.clone();
        let desktop = self.create_desktop;
        let autostart = self.enable_autostart;
        let launch_after = self.launch_after;
        let mode = self.mode;

        if let Ok(mut g) = stage.lock() {
            *g = Stage::Working {
                progress: 0.1,
                status: if mode == Mode::Install {
                    "Hazırlanıyor...".into()
                } else {
                    "Kaldırılıyor...".into()
                },
            };
        }

        thread::spawn(move || {
            let res = match mode {
                Mode::Install => run_install(&stage, &dir, desktop, autostart, launch_after),
                Mode::Uninstall => run_uninstall(&stage, &dir),
            };
            if let Err(err) = res {
                if let Ok(mut g) = stage.lock() {
                    *g = Stage::Error(err);
                }
            }
        });
    }

    fn render(&mut self) {
        let lw = WIN_W + PAD * 2.0;
        let lh = WIN_H + PAD * 2.0;
        let pw = (lw * self.scale).ceil() as u32;
        let ph = (lh * self.scale).ceil() as u32;
        let Some(mut pixmap) = Pixmap::new(pw, ph) else {
            return;
        };

        self.hits.clear();
        let card = Rect::new(PAD, PAD, WIN_W, WIN_H);
        let stage = self
            .stage
            .lock()
            .map(|g| g.clone())
            .unwrap_or(Stage::Ready);
        let (mx, my) = self.mouse;

        {
            let mut c = Canvas {
                pixmap: &mut pixmap,
                fonts: &mut self.fonts,
                scale: self.scale,
            };

            // Shadow + Obsidian Glass Card
            for i in (1..=4).rev() {
                let sp = i as f32 * 2.6;
                let a = match i {
                    4 => 14,
                    3 => 24,
                    2 => 34,
                    _ => 50,
                };
                c.fill_rr(
                    Rect::new(card.x - sp, card.y + i as f32 * 2.0 - sp * 0.3, card.w + sp * 2.0, card.h + sp * 1.4),
                    20.0 + sp * 0.5,
                    Rgba(0, 0, 0, a),
                );
            }
            c.fill_rr_grad(card, 20.0, Rgba(21, 24, 34, 250), Rgba(12, 13, 19, 252));
            c.stroke_rr(card, 20.0, 1.2, Rgba(255, 255, 255, 48));

            // Header brand badge
            let badge = Rect::new(card.x + 24.0, card.y + 22.0, 44.0, 44.0);
            c.fill_rr_grad(badge, 12.0, Rgba(92, 132, 255, 255), Rgba(136, 92, 246, 255));
            // Mini island pill inside icon
            c.fill_rr(Rect::new(badge.x + 8.0, badge.y + 15.0, 28.0, 14.0), 7.0, Rgba(12, 14, 22, 255));
            c.fill_circle(badge.x + 15.0, badge.y + 22.0, 3.0, Rgba(62, 214, 148, 255));

            let title = if self.mode == Mode::Install {
                "Chester Island Kurulum"
            } else {
                "Chester Island Kaldır"
            };
            c.text(title, card.x + 80.0, card.y + 23.0, 19.0, true, Rgba(244, 246, 252, 255), None);

            let ver_pill = Rect::new(card.x + 80.0, card.y + 49.0, 56.0, 19.0);
            c.fill_rr(ver_pill, 6.0, Rgba(108, 148, 255, 40));
            c.text_centered(&format!("v{APP_VERSION}"), ver_pill, 10.5, true, Rgba(120, 158, 255, 255));

            c.text(
                "Saf Rust • WebView Yok • Reklamsız",
                card.x + 144.0,
                card.y + 50.0,
                11.5,
                false,
                Rgba(148, 156, 178, 255),
                None,
            );

            // Top-right close X button
            let close_r = Rect::new(card.x + card.w - 46.0, card.y + 20.0, 28.0, 28.0);
            c.fill_rr(
                close_r,
                8.0,
                if close_r.contains(mx, my) {
                    Rgba(244, 96, 118, 55)
                } else {
                    Rgba(255, 255, 255, 12)
                },
            );
            c.line(close_r.x + 9.0, close_r.y + 9.0, close_r.x + 19.0, close_r.y + 19.0, 1.8, Rgba(200, 206, 224, 255));
            c.line(close_r.x + 19.0, close_r.y + 9.0, close_r.x + 9.0, close_r.y + 19.0, 1.8, Rgba(200, 206, 224, 255));
            if !matches!(stage, Stage::Working { .. }) {
                self.hits.push((close_r, HitAction::Close));
            }

            // Divider
            c.line(card.x + 24.0, card.y + 82.0, card.x + card.w - 24.0, card.y + 82.0, 1.0, Rgba(255, 255, 255, 24));

            let body = Rect::new(card.x + 24.0, card.y + 96.0, card.w - 48.0, card.h - 118.0);

            match stage {
                Stage::Ready => {
                    if self.mode == Mode::Install {
                        c.text(
                            "Açılır-kapanır üst çentik (Medya, Pano, Dosya Rafı, Sistem, Not/Sayaç)",
                            body.x,
                            body.y,
                            12.5,
                            false,
                            Rgba(200, 208, 226, 255),
                            Some(body.w),
                        );
                        c.text(
                            "ve Alt + Space hızlı uygulama başlatıcısı bilgisayarınıza kurulacak.",
                            body.x,
                            body.y + 19.0,
                            12.5,
                            false,
                            Rgba(158, 166, 188, 255),
                            Some(body.w),
                        );

                        // Path box
                        let path_box = Rect::new(body.x, body.y + 48.0, body.w, 46.0);
                        c.fill_rr(path_box, 10.0, Rgba(26, 30, 42, 235));
                        c.stroke_rr(path_box, 10.0, 1.0, Rgba(255, 255, 255, 26));
                        c.text("KURULUM KLASÖRÜ", path_box.x + 12.0, path_box.y + 7.0, 9.5, true, Rgba(114, 124, 148, 255), None);
                        c.text(
                            &self.install_dir.to_string_lossy(),
                            path_box.x + 12.0,
                            path_box.y + 23.0,
                            12.0,
                            false,
                            Rgba(230, 234, 246, 255),
                            Some(path_box.w - 24.0),
                        );

                        // 3 Checkboxes
                        let opts = [
                            (self.create_desktop, "Masaüstüne kısayol oluştur", HitAction::ToggleDesktop),
                            (self.enable_autostart, "Windows açıldığında otomatik başlat", HitAction::ToggleAutostart),
                            (self.launch_after, "Kurulum bitince Chester Island'ı hemen başlat", HitAction::ToggleLaunch),
                        ];
                        let mut cy = body.y + 108.0;
                        for (checked, label, act) in opts {
                            let row = Rect::new(body.x, cy, body.w, 34.0);
                            c.fill_rr(
                                row,
                                9.0,
                                if row.contains(mx, my) {
                                    Rgba(36, 41, 58, 220)
                                } else {
                                    Rgba(24, 27, 39, 175)
                                },
                            );
                            let cb = Rect::new(row.x + 10.0, row.y + 8.0, 18.0, 18.0);
                            if checked {
                                c.fill_rr(cb, 5.0, Rgba(108, 148, 255, 255));
                                c.line(cb.x + 4.0, cb.y + 9.0, cb.x + 7.5, cb.y + 13.0, 2.0, Rgba(12, 14, 22, 255));
                                c.line(cb.x + 7.5, cb.y + 13.0, cb.x + 14.0, cb.y + 5.5, 2.0, Rgba(12, 14, 22, 255));
                            } else {
                                c.stroke_rr(cb, 5.0, 1.4, Rgba(114, 122, 146, 255));
                            }
                            c.text(label, row.x + 38.0, row.y + 9.0, 12.5, false, Rgba(234, 238, 248, 255), Some(row.w - 46.0));
                            self.hits.push((row, act));
                            cy += 40.0;
                        }

                        // Action buttons
                        let btn_y = body.y + body.h - 44.0;
                        let cancel_r = Rect::new(body.x, btn_y, 110.0, 40.0);
                        c.fill_rr(
                            cancel_r,
                            11.0,
                            if cancel_r.contains(mx, my) { Rgba(42, 47, 66, 240) } else { Rgba(28, 31, 44, 230) },
                        );
                        c.text_centered("İptal", cancel_r, 13.0, false, Rgba(188, 196, 216, 255));
                        self.hits.push((cancel_r, HitAction::Close));

                        let go_r = Rect::new(body.x + 122.0, btn_y, body.w - 122.0, 40.0);
                        c.fill_rr_grad(
                            go_r,
                            11.0,
                            if go_r.contains(mx, my) { Rgba(122, 160, 255, 255) } else { Rgba(98, 138, 255, 255) },
                            if go_r.contains(mx, my) { Rgba(148, 112, 255, 255) } else { Rgba(126, 90, 242, 255) },
                        );
                        c.text_centered("Kurulumu Başlat", go_r, 14.0, true, Rgba(255, 255, 255, 255));
                        self.hits.push((go_r, HitAction::StartAction));
                    } else {
                        c.text(
                            "Chester Island bilgisayarınızdan tamamen kaldırılacak:",
                            body.x,
                            body.y + 8.0,
                            13.5,
                            true,
                            Rgba(240, 244, 252, 255),
                            Some(body.w),
                        );
                        let lines = [
                            "• Program dosyaları ve kısayollar silinir",
                            "• Windows başlangıç kaydı temizlenir",
                            "• Yüklü Uygulamalar kaydı kaldırılır",
                        ];
                        for (i, l) in lines.iter().enumerate() {
                            c.text(l, body.x + 8.0, body.y + 44.0 + i as f32 * 26.0, 12.5, false, Rgba(168, 176, 198, 255), None);
                        }

                        let btn_y = body.y + body.h - 44.0;
                        let cancel_r = Rect::new(body.x, btn_y, 130.0, 40.0);
                        c.fill_rr(cancel_r, 11.0, Rgba(30, 34, 48, 235));
                        c.text_centered("Vazgeç", cancel_r, 13.0, false, Rgba(200, 208, 224, 255));
                        self.hits.push((cancel_r, HitAction::Close));

                        let rm_r = Rect::new(body.x + 142.0, btn_y, body.w - 142.0, 40.0);
                        c.fill_rr(rm_r, 11.0, if rm_r.contains(mx, my) { Rgba(255, 110, 130, 255) } else { Rgba(232, 82, 104, 255) });
                        c.text_centered("Chester Island'ı Kaldır", rm_r, 13.5, true, Rgba(255, 255, 255, 255));
                        self.hits.push((rm_r, HitAction::StartAction));
                    }
                }
                Stage::Working { progress, status } => {
                    c.text(&status, body.x, body.y + 72.0, 14.0, true, Rgba(236, 240, 250, 255), Some(body.w));
                    let bar = Rect::new(body.x, body.y + 106.0, body.w, 12.0);
                    c.fill_rr(bar, 6.0, Rgba(255, 255, 255, 22));
                    let fw = (bar.w * progress.clamp(0.05, 1.0)).max(12.0);
                    c.fill_rr_grad(
                        Rect::new(bar.x, bar.y, fw, bar.h),
                        6.0,
                        Rgba(98, 142, 255, 255),
                        Rgba(62, 214, 148, 255),
                    );
                    c.text(
                        &format!("%{:.0}", progress * 100.0),
                        body.x,
                        body.y + 128.0,
                        12.0,
                        false,
                        Rgba(158, 166, 188, 255),
                        None,
                    );
                }
                Stage::Done { message, .. } => {
                    let ok_badge = Rect::new(body.x + body.w * 0.5 - 26.0, body.y + 8.0, 52.0, 52.0);
                    c.fill_rr(ok_badge, 26.0, Rgba(62, 214, 148, 45));
                    c.stroke_rr(ok_badge, 26.0, 1.6, Rgba(62, 214, 148, 220));
                    c.line(ok_badge.x + 15.0, ok_badge.y + 27.0, ok_badge.x + 23.0, ok_badge.y + 35.0, 2.8, Rgba(62, 214, 148, 255));
                    c.line(ok_badge.x + 23.0, ok_badge.y + 35.0, ok_badge.x + 38.0, ok_badge.y + 18.0, 2.8, Rgba(62, 214, 148, 255));

                    c.text_centered(
                        &message,
                        Rect::new(body.x, body.y + 72.0, body.w, 28.0),
                        16.5,
                        true,
                        Rgba(244, 246, 252, 255),
                    );

                    if self.mode == Mode::Install {
                        let tips = Rect::new(body.x, body.y + 114.0, body.w, 122.0);
                        c.fill_rr(tips, 12.0, Rgba(25, 29, 41, 235));
                        c.stroke_rr(tips, 12.0, 1.0, Rgba(255, 255, 255, 24));
                        c.text("HIZLI KULLANIM", tips.x + 14.0, tips.y + 11.0, 10.5, true, Rgba(108, 148, 255, 255), None);
                        c.text("•  Alt + Space  →  Hızlı Uygulama & Dosya Arama", tips.x + 14.0, tips.y + 34.0, 12.0, false, Rgba(222, 228, 244, 255), None);
                        c.text("•  Ekran Üst Ortası / Alt+Shift+Space  →  Üst Paneli Aç/Kapat", tips.x + 14.0, tips.y + 60.0, 12.0, false, Rgba(222, 228, 244, 255), None);
                        c.text("•  Sağ Alt Tepsi İkonu  →  Ayarlar, Modlar & Çıkış", tips.x + 14.0, tips.y + 86.0, 12.0, false, Rgba(222, 228, 244, 255), None);
                    }

                    let fin_r = Rect::new(body.x, body.y + body.h - 44.0, body.w, 40.0);
                    c.fill_rr(
                        fin_r,
                        11.0,
                        if fin_r.contains(mx, my) { Rgba(78, 228, 162, 255) } else { Rgba(62, 214, 148, 255) },
                    );
                    c.text_centered("Tamam & Kapat", fin_r, 14.0, true, Rgba(12, 16, 22, 255));
                    self.hits.push((fin_r, HitAction::Finish));
                }
                Stage::Error(err) => {
                    c.text("Kurulum Hatası", body.x, body.y + 24.0, 16.0, true, Rgba(244, 96, 118, 255), None);
                    c.text(&err, body.x, body.y + 58.0, 12.5, false, Rgba(224, 228, 240, 255), Some(body.w));
                    let cls_r = Rect::new(body.x, body.y + body.h - 44.0, body.w, 40.0);
                    c.fill_rr(cls_r, 11.0, Rgba(42, 46, 64, 240));
                    c.text_centered("Kapat", cls_r, 13.5, true, Rgba(240, 244, 252, 255));
                    self.hits.push((cls_r, HitAction::Close));
                }
            }
        }

        self.surface.present(self.hwnd, &pixmap, self.pos_x, self.pos_y);
        self.dirty = false;
    }
}

fn set_stage(stage: &Arc<Mutex<Stage>>, progress: f32, msg: &str) {
    if let Ok(mut g) = stage.lock() {
        *g = Stage::Working {
            progress,
            status: msg.to_string(),
        };
    }
}

fn run_install(
    stage: &Arc<Mutex<Stage>>,
    install_dir: &Path,
    create_desktop: bool,
    enable_autostart: bool,
    launch_after: bool,
) -> Result<(), String> {
    set_stage(stage, 0.15, "Çalışan eski sürüm kontrol ediliyor...");
    terminate_running_chester();
    thread::sleep(Duration::from_millis(280));

    set_stage(stage, 0.38, "Program dosyaları kopyalanıyor...");
    fs::create_dir_all(install_dir)
        .map_err(|e| format!("Kurulum klasörü oluşturulamadı: {e}"))?;

    let target_exe = install_dir.join("chester-island.exe");
    fs::write(&target_exe, APP_PAYLOAD)
        .map_err(|e| format!("chester-island.exe yazılamadı (uygulama açık olabilir): {e}"))?;

    // Copy setup itself as uninstall.exe for Windows Add/Remove Programs
    let uninstall_exe = install_dir.join("uninstall.exe");
    if let Ok(cur_exe) = std::env::current_exe() {
        if cur_exe != uninstall_exe {
            let _ = fs::copy(&cur_exe, &uninstall_exe);
        }
    }

    set_stage(stage, 0.65, "Başlat Menüsü ve Masaüstü kısayolları oluşturuluyor...");
    if let Some(start_menu) = start_menu_shortcut_path() {
        if let Some(parent) = start_menu.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = create_shortcut(&target_exe, &start_menu, "Chester Island — Üst Çentik ve Alt+Space Başlatıcı");
    }
    if create_desktop {
        if let Some(desk) = desktop_shortcut_path() {
            let _ = create_shortcut(&target_exe, &desk, "Chester Island");
        }
    }

    set_stage(stage, 0.85, "Windows başlangıç ve sistem kayıtları yazılıyor...");
    if enable_autostart {
        let _ = set_reg_sz(RUN_KEY, "ChesterIsland", &format!("\"{}\"", target_exe.display()));
    } else {
        delete_reg_value(RUN_KEY, "ChesterIsland");
    }
    register_uninstall_entry(install_dir, &target_exe, &uninstall_exe);

    let mut launched = false;
    if launch_after {
        set_stage(stage, 0.96, "Chester Island başlatılıyor...");
        open_shell(&target_exe.to_string_lossy(), None);
        launched = true;
    }

    if let Ok(mut g) = stage.lock() {
        *g = Stage::Done {
            message: "Chester Island Başarıyla Kuruldu!".to_string(),
            launched,
        };
    }
    Ok(())
}

fn run_uninstall(stage: &Arc<Mutex<Stage>>, install_dir: &Path) -> Result<(), String> {
    set_stage(stage, 0.25, "Chester Island kapatılıyor...");
    terminate_running_chester();
    thread::sleep(Duration::from_millis(300));

    set_stage(stage, 0.55, "Kısayollar ve başlangıç kaydı temizleniyor...");
    if let Some(sm) = start_menu_shortcut_path() {
        let _ = fs::remove_file(sm);
    }
    if let Some(dk) = desktop_shortcut_path() {
        let _ = fs::remove_file(dk);
    }
    delete_reg_value(RUN_KEY, "ChesterIsland");
    delete_reg_tree(UNINSTALL_KEY);

    set_stage(stage, 0.85, "Program dosyaları kaldırılıyor...");
    let _ = fs::remove_file(install_dir.join("chester-island.exe"));

    // Schedule removal of uninstall.exe and directory after exit
    let dir_str = install_dir.to_string_lossy().to_string();
    let _ = Command::new("cmd")
        .args([
            "/C",
            &format!("ping 127.0.0.1 -n 3 >nul & rmdir /S /Q \"{}\"", dir_str),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();

    if let Ok(mut g) = stage.lock() {
        *g = Stage::Done {
            message: "Chester Island Kaldırıldı!".to_string(),
            launched: true,
        };
    }
    Ok(())
}

fn terminate_running_chester() {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        let mut pe = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut pe).is_ok() {
            loop {
                let end = pe.szExeFile.iter().position(|&c| c == 0).unwrap_or(pe.szExeFile.len());
                let name = String::from_utf16_lossy(&pe.szExeFile[..end]).to_ascii_lowercase();
                if name == "chester-island.exe" || name.starts_with("chester-island-old-") {
                    if let Ok(hproc) = OpenProcess(PROCESS_TERMINATE, false, pe.th32ProcessID) {
                        let _ = TerminateProcess(hproc, 0);
                        let _ = CloseHandle(hproc);
                    }
                }
                if Process32NextW(snap, &mut pe).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
}

fn start_menu_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft\\Windows\\Start Menu\\Programs")
            .join("Chester Island.lnk"),
    )
}

fn desktop_shortcut_path() -> Option<PathBuf> {
    let up = PathBuf::from(std::env::var_os("USERPROFILE")?);
    for candidate in [
        up.join("OneDrive\\Masaüstü"),
        up.join("OneDrive\\Desktop"),
        up.join("Desktop"),
    ] {
        if candidate.exists() {
            return Some(candidate.join("Chester Island.lnk"));
        }
    }
    None
}

fn create_shortcut(target: &Path, lnk_path: &Path, desc: &str) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("IShellLinkW hatası: {e}"))?;
        let target_w = to_wide(&target.to_string_lossy());
        let desc_w = to_wide(desc);
        let dir_w = to_wide(
            &target
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default(),
        );
        let _ = link.SetPath(PCWSTR(target_w.as_ptr()));
        let _ = link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()));
        let _ = link.SetDescription(PCWSTR(desc_w.as_ptr()));
        let _ = link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0);

        let persist: IPersistFile = link.cast().map_err(|e| format!("IPersistFile hatası: {e}"))?;
        let lnk_w = to_wide(&lnk_path.to_string_lossy());
        persist
            .Save(PCWSTR(lnk_w.as_ptr()), true)
            .map_err(|e| format!("Kısayol kaydedilemedi: {e}"))?;
        CoUninitialize();
        Ok(())
    }
}

fn register_uninstall_entry(dir: &Path, exe: &Path, uninst: &Path) {
    let _ = set_reg_sz(UNINSTALL_KEY, "DisplayName", APP_NAME);
    let _ = set_reg_sz(UNINSTALL_KEY, "DisplayVersion", APP_VERSION);
    let _ = set_reg_sz(UNINSTALL_KEY, "Publisher", "Chester");
    let _ = set_reg_sz(UNINSTALL_KEY, "InstallLocation", &dir.to_string_lossy());
    let _ = set_reg_sz(UNINSTALL_KEY, "DisplayIcon", &exe.to_string_lossy());
    let _ = set_reg_sz(
        UNINSTALL_KEY,
        "UninstallString",
        &format!("\"{}\" --uninstall", uninst.display()),
    );
    let kb = ((APP_PAYLOAD.len() / 1024) as u32).max(1024);
    let _ = set_reg_dword(UNINSTALL_KEY, "EstimatedSize", kb);
    let _ = set_reg_dword(UNINSTALL_KEY, "NoModify", 1);
    let _ = set_reg_dword(UNINSTALL_KEY, "NoRepair", 1);
}

fn set_reg_sz(subkey: &str, name: &str, val: &str) -> Result<(), String> {
    unsafe {
        let sk = to_wide(subkey);
        let nm = to_wide(name);
        let mut hkey = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sk.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()
        .map_err(|e| e.to_string())?;
        let wide = to_wide(val);
        let bytes = std::slice::from_raw_parts(wide.as_ptr() as *const u8, wide.len() * 2);
        let res = RegSetValueExW(hkey, PCWSTR(nm.as_ptr()), 0, REG_SZ, Some(bytes))
            .ok()
            .map_err(|e| e.to_string());
        let _ = RegCloseKey(hkey);
        res
    }
}

fn set_reg_dword(subkey: &str, name: &str, val: u32) -> Result<(), String> {
    unsafe {
        let sk = to_wide(subkey);
        let nm = to_wide(name);
        let mut hkey = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sk.as_ptr()),
            0,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
        .ok()
        .map_err(|e| e.to_string())?;
        let bytes = val.to_le_bytes();
        let res = RegSetValueExW(hkey, PCWSTR(nm.as_ptr()), 0, REG_DWORD, Some(&bytes))
            .ok()
            .map_err(|e| e.to_string());
        let _ = RegCloseKey(hkey);
        res
    }
}

fn delete_reg_value(subkey: &str, name: &str) {
    unsafe {
        let sk = to_wide(subkey);
        let nm = to_wide(name);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(sk.as_ptr()), 0, KEY_SET_VALUE, &mut hkey).is_ok() {
            let _ = RegDeleteValueW(hkey, PCWSTR(nm.as_ptr()));
            let _ = RegCloseKey(hkey);
        }
    }
}

fn delete_reg_tree(subkey: &str) {
    unsafe {
        let sk = to_wide(subkey);
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(sk.as_ptr()));
    }
}

fn open_shell(target: &str, args: Option<&str>) {
    let verb = to_wide("open");
    let file = to_wide(target);
    let params = args.map(to_wide);
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            params.as_ref().map(|p| PCWSTR(p.as_ptr())).unwrap_or(PCWSTR::null()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

// --- Compact Rendering Engine (matches Chester Island aesthetic) ---

#[derive(Hash, Eq, PartialEq)]
struct GKey(char, u16, bool);

struct FontBook {
    reg: Font,
    bold: Font,
    cache: HashMap<GKey, (Metrics, Vec<u8>)>,
}

impl FontBook {
    fn load() -> Self {
        let rb = ["C:\\Windows\\Fonts\\segoeui.ttf", "C:\\Windows\\Fonts\\arial.ttf"]
            .iter()
            .find_map(|p| fs::read(p).ok())
            .expect("Font bulunamadı");
        let bb = ["C:\\Windows\\Fonts\\segoeuib.ttf", "C:\\Windows\\Fonts\\arialbd.ttf"]
            .iter()
            .find_map(|p| fs::read(p).ok())
            .unwrap_or_else(|| rb.clone());
        Self {
            reg: Font::from_bytes(rb, FontSettings::default()).unwrap(),
            bold: Font::from_bytes(bb, FontSettings::default()).unwrap(),
            cache: HashMap::with_capacity(256),
        }
    }

    fn glyph(&mut self, ch: char, px: f32, bold: bool) -> &(Metrics, Vec<u8>) {
        let k = GKey(ch, (px * 10.0).round() as u16, bold);
        if !self.cache.contains_key(&k) {
            let f = if bold { &self.bold } else { &self.reg };
            let g = f.rasterize(ch, px);
            self.cache.insert(GKey(ch, k.1, bold), g);
        }
        self.cache.get(&k).unwrap()
    }

    fn measure(&mut self, s: &str, px: f32, bold: bool) -> f32 {
        s.chars().map(|ch| self.glyph(ch, px, bold).0.advance_width).sum()
    }

    fn ascent(&self, px: f32, bold: bool) -> f32 {
        let f = if bold { &self.bold } else { &self.reg };
        f.horizontal_line_metrics(px).map(|m| m.ascent).unwrap_or(px * 0.8)
    }

    fn line_h(&self, px: f32, bold: bool) -> f32 {
        let f = if bold { &self.bold } else { &self.reg };
        f.horizontal_line_metrics(px).map(|m| m.new_line_size).unwrap_or(px * 1.25)
    }
}

struct Canvas<'a> {
    pixmap: &'a mut Pixmap,
    fonts: &'a mut FontBook,
    scale: f32,
}

impl<'a> Canvas<'a> {
    fn s(&self, v: f32) -> f32 {
        v * self.scale
    }

    fn rr_path(&self, r: Rect, rad: f32) -> Option<tiny_skia::Path> {
        let (x, y, w, h) = (self.s(r.x), self.s(r.y), self.s(r.w), self.s(r.h));
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        let rad = self.s(rad).min(w * 0.5).min(h * 0.5).max(0.0);
        let k = 0.55228475 * rad;
        let mut pb = PathBuilder::new();
        pb.move_to(x + rad, y);
        pb.line_to(x + w - rad, y);
        pb.cubic_to(x + w - rad + k, y, x + w, y + rad - k, x + w, y + rad);
        pb.line_to(x + w, y + h - rad);
        pb.cubic_to(x + w, y + h - rad + k, x + w - rad + k, y + h, x + w - rad, y + h);
        pb.line_to(x + rad, y + h);
        pb.cubic_to(x + rad - k, y + h, x, y + h - rad + k, x, y + h - rad);
        pb.line_to(x, y + rad);
        pb.cubic_to(x, y + rad - k, x + rad - k, y, x + rad, y);
        pb.close();
        pb.finish()
    }

    fn fill_rr(&mut self, r: Rect, rad: f32, col: Rgba) {
        if let Some(p) = self.rr_path(r, rad) {
            let mut paint = Paint::default();
            paint.set_color(col.skia());
            paint.anti_alias = true;
            self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    fn fill_rr_grad(&mut self, r: Rect, rad: f32, top: Rgba, bot: Rgba) {
        if let Some(p) = self.rr_path(r, rad) {
            if let Some(sh) = LinearGradient::new(
                Point::from_xy(self.s(r.x), self.s(r.y)),
                Point::from_xy(self.s(r.x), self.s(r.y + r.h)),
                vec![GradientStop::new(0.0, top.skia()), GradientStop::new(1.0, bot.skia())],
                SpreadMode::Pad,
                Transform::identity(),
            ) {
                let mut paint = Paint::default();
                paint.shader = sh;
                paint.anti_alias = true;
                self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
    }

    fn stroke_rr(&mut self, r: Rect, rad: f32, w: f32, col: Rgba) {
        if let Some(p) = self.rr_path(r, rad) {
            let mut paint = Paint::default();
            paint.set_color(col.skia());
            paint.anti_alias = true;
            let mut st = Stroke::default();
            st.width = self.s(w).max(1.0);
            self.pixmap.stroke_path(&p, &paint, &st, Transform::identity(), None);
        }
    }

    fn fill_circle(&mut self, cx: f32, cy: f32, r: f32, col: Rgba) {
        if let Some(p) = PathBuilder::from_circle(self.s(cx), self.s(cy), self.s(r)) {
            let mut paint = Paint::default();
            paint.set_color(col.skia());
            paint.anti_alias = true;
            self.pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
        }
    }

    fn line(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, w: f32, col: Rgba) {
        let mut pb = PathBuilder::new();
        pb.move_to(self.s(x1), self.s(y1));
        pb.line_to(self.s(x2), self.s(y2));
        if let Some(p) = pb.finish() {
            let mut paint = Paint::default();
            paint.set_color(col.skia());
            paint.anti_alias = true;
            let mut st = Stroke::default();
            st.width = self.s(w).max(1.0);
            st.line_cap = tiny_skia::LineCap::Round;
            self.pixmap.stroke_path(&p, &paint, &st, Transform::identity(), None);
        }
    }

    fn text(&mut self, s: &str, x: f32, y: f32, size: f32, bold: bool, col: Rgba, max_w: Option<f32>) {
        let px = self.s(size);
        let shown = if let Some(mw) = max_w {
            let limit = self.s(mw);
            if self.fonts.measure(s, px, bold) <= limit {
                s.to_string()
            } else {
                let dots = self.fonts.measure("...", px, bold);
                let mut out = String::new();
                let mut acc = 0.0;
                for ch in s.chars() {
                    let adv = self.fonts.glyph(ch, px, bold).0.advance_width;
                    if acc + adv > (limit - dots).max(0.0) {
                        break;
                    }
                    out.push(ch);
                    acc += adv;
                }
                out.push_str("...");
                out
            }
        } else {
            s.to_string()
        };

        let base_y = self.s(y) + self.fonts.ascent(px, bold);
        let mut pen = self.s(x);
        let pw = self.pixmap.width() as i32;
        let ph = self.pixmap.height() as i32;

        for ch in shown.chars() {
            let (m, bmp) = self.fonts.glyph(ch, px, bold);
            let gx = (pen + m.xmin as f32).round() as i32;
            let gy = (base_y - m.height as f32 - m.ymin as f32).round() as i32;
            if m.width > 0 && m.height > 0 {
                let data = self.pixmap.data_mut();
                for r in 0..m.height {
                    let dy = gy + r as i32;
                    if dy < 0 || dy >= ph {
                        continue;
                    }
                    for c_idx in 0..m.width {
                        let dx = gx + c_idx as i32;
                        if dx < 0 || dx >= pw {
                            continue;
                        }
                        let ga = bmp[r * m.width + c_idx] as u32;
                        if ga == 0 {
                            continue;
                        }
                        let sa = (ga * col.3 as u32 + 127) / 255;
                        if sa == 0 {
                            continue;
                        }
                        let sr = (col.0 as u32 * sa + 127) / 255;
                        let sg = (col.1 as u32 * sa + 127) / 255;
                        let sb = (col.2 as u32 * sa + 127) / 255;
                        let inv = 255 - sa;
                        let i = ((dy * pw + dx) * 4) as usize;
                        data[i] = (sr + (data[i] as u32 * inv + 127) / 255).min(255) as u8;
                        data[i + 1] = (sg + (data[i + 1] as u32 * inv + 127) / 255).min(255) as u8;
                        data[i + 2] = (sb + (data[i + 2] as u32 * inv + 127) / 255).min(255) as u8;
                        data[i + 3] = (sa + (data[i + 3] as u32 * inv + 127) / 255).min(255) as u8;
                    }
                }
            }
            pen += m.advance_width;
        }
    }

    fn text_centered(&mut self, s: &str, r: Rect, size: f32, bold: bool, col: Rgba) {
        let px = self.s(size);
        let tw = (self.fonts.measure(s, px, bold) / self.scale).min(r.w - 8.0);
        let lh = self.fonts.line_h(px, bold) / self.scale;
        self.text(s, r.x + (r.w - tw) * 0.5, r.y + (r.h - lh) * 0.5, size, bold, col, Some(r.w - 8.0));
    }
}

struct LayeredSurface {
    w: u32,
    h: u32,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
}

impl LayeredSurface {
    fn new() -> Self {
        Self {
            w: 0,
            h: 0,
            dc: HDC::default(),
            bmp: HBITMAP::default(),
            old: HGDIOBJ::default(),
            bits: std::ptr::null_mut(),
        }
    }

    fn ensure(&mut self, w: u32, h: u32) -> bool {
        if self.w == w && self.h == h && !self.bits.is_null() {
            return true;
        }
        self.release();
        unsafe {
            let sdc = GetDC(HWND::default());
            let dc = CreateCompatibleDC(sdc);
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let res = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
            ReleaseDC(HWND::default(), sdc);
            if let Ok(bmp) = res {
                if !bits.is_null() {
                    self.old = SelectObject(dc, bmp);
                    self.dc = dc;
                    self.bmp = bmp;
                    self.w = w;
                    self.h = h;
                    self.bits = bits as *mut u8;
                    return true;
                }
            }
            let _ = DeleteDC(dc);
            false
        }
    }

    fn present(&mut self, hwnd: HWND, pm: &Pixmap, x: i32, y: i32) {
        if !self.ensure(pm.width(), pm.height()) {
            return;
        }
        unsafe {
            let dst = std::slice::from_raw_parts_mut(self.bits, (pm.width() * pm.height() * 4) as usize);
            for (s, d) in pm.data().chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = s[3];
            }
            let sdc = GetDC(HWND::default());
            let pt = POINT { x, y };
            let sz = SIZE {
                cx: pm.width() as i32,
                cy: pm.height() as i32,
            };
            let sp = POINT { x: 0, y: 0 };
            let bf = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                sdc,
                Some(&pt),
                Some(&sz),
                self.dc,
                Some(&sp),
                windows::Win32::Foundation::COLORREF(0),
                Some(&bf),
                ULW_ALPHA,
            );
            ReleaseDC(HWND::default(), sdc);
        }
    }

    fn release(&mut self) {
        unsafe {
            if !self.dc.is_invalid() {
                if !self.old.is_invalid() {
                    SelectObject(self.dc, self.old);
                }
                if !self.bmp.is_invalid() {
                    let _ = DeleteObject(self.bmp);
                }
                let _ = DeleteDC(self.dc);
            }
        }
        self.bits = std::ptr::null_mut();
        self.w = 0;
        self.h = 0;
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        self.release();
    }
}
