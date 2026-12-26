#![windows_subsystem = "windows"]

mod apps;
mod config;
mod launcher;
mod media;
mod notch;
mod render;
mod sysinfo;

use crate::apps::{AppIndex, PostLaunchEffect};
use crate::config::AppConfig;
use crate::launcher::LauncherState;
use crate::media::{MediaController, MediaState};
use crate::notch::{NotchEvent, NotchState};
use crate::render::FontBook;
use crate::sysinfo::SystemMonitor;
use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateBitmap, CreateDIBSection, DeleteObject, GetDC, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS,
};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    AttachThreadInput, CreateMutexW, GetCurrentThreadId,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, RegisterHotKey, ReleaseCapture, SetCapture, SetFocus, TrackMouseEvent,
    UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, TME_LEAVE, TRACKMOUSEEVENT,
    VK_BACK, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::{
    DragAcceptFiles, DragFinish, DragQueryFileW, Shell_NotifyIconW, HDROP, NIF_ICON, NIF_MESSAGE,
    NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIconIndirect, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
    DestroyIcon, DestroyMenu, DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW,
    GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, KillTimer,
    LoadCursorW, PostQuitMessage, RegisterClassExW, SetForegroundWindow, SetTimer,
    SetWindowLongPtrW,
    SetWindowPos, ShowWindow, TrackPopupMenu, TranslateMessage, CS_HREDRAW, CS_VREDRAW,
    GWL_EXSTYLE, HICON, HWND_TOPMOST, ICONINFO, IDC_ARROW, MF_CHECKED, MF_SEPARATOR, MF_STRING,
    MF_UNCHECKED, MSG, SM_CXSCREEN, SM_CYSCREEN, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, TPM_BOTTOMALIGN, TPM_RIGHTBUTTON, WA_INACTIVE,
    WM_ACTIVATE, WM_APP, WM_CHAR, WM_CLIPBOARDUPDATE, WM_COMMAND, WM_DESTROY, WM_DROPFILES,
    WM_HOTKEY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

const HOTKEY_ALT_SPACE: i32 = 1;
const HOTKEY_CTRL_ALT_SPACE: i32 = 2;
const HOTKEY_TOGGLE_PANEL: i32 = 3;
const TIMER_ANIM: usize = 101;
const TIMER_SLOW: usize = 102;
const WM_TRAYICON: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TRAY_UID: u32 = 1;

const MENU_LAUNCHER: usize = 1001;
const MENU_TOGGLE_PANEL_OPEN: usize = 1002;
const MENU_AUTO_HIDE: usize = 1003;
const MENU_TOGGLE_NOTCH: usize = 1004;
const MENU_AUTOSTART: usize = 1005;
const MENU_REFRESH: usize = 1006;
const MENU_EXIT: usize = 1007;

struct AppRuntime {
    notch_hwnd: HWND,
    launcher_hwnd: HWND,
    tray_icon: HICON,
    scale: f32,
    screen_w: i32,
    screen_h: i32,
    fonts: FontBook,
    cfg: AppConfig,
    index: AppIndex,
    media: MediaController,
    last_media: MediaState,
    sys: SystemMonitor,
    notch: NotchState,
    launcher: LauncherState,
    tracking_mouse: bool,
}

thread_local! {
    static APP: RefCell<Option<AppRuntime>> = const { RefCell::new(None) };
}

fn with_app<R>(f: impl FnOnce(&mut AppRuntime) -> R) -> Option<R> {
    APP.with(|cell| {
        if let Ok(mut borrow) = cell.try_borrow_mut() {
            borrow.as_mut().map(f)
        } else {
            None
        }
    })
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        // Ensure single instance
        let mutex_name = sysinfo::to_wide("Local\\ChesterIslandSingleInstanceMutex");
        let _mutex = CreateMutexW(None, true, PCWSTR(mutex_name.as_ptr()));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CoUninitialize();
            return;
        }

        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();

        let notch_class = sysinfo::to_wide("ChesterIslandNotchClass");
        let wc_notch = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(notch_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: cursor,
            lpszClassName: PCWSTR(notch_class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc_notch);

        let launcher_class = sysinfo::to_wide("ChesterIslandLauncherClass");
        let wc_launcher = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(launcher_wnd_proc),
            hInstance: hinstance.into(),
            hCursor: cursor,
            lpszClassName: PCWSTR(launcher_class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc_launcher);

        let notch_title = sysinfo::to_wide("Chester Island");
        let notch_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            PCWSTR(notch_class.as_ptr()),
            PCWSTR(notch_title.as_ptr()),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            260,
            60,
            HWND::default(),
            None,
            hinstance,
            None,
        )
        .expect("Üst çentik penceresi oluşturulamadı");

        let launcher_title = sysinfo::to_wide("Chester Search");
        let launcher_hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            PCWSTR(launcher_class.as_ptr()),
            PCWSTR(launcher_title.as_ptr()),
            WS_POPUP,
            0,
            0,
            680,
            400,
            HWND::default(),
            None,
            hinstance,
            None,
        )
        .expect("Başlatıcı penceresi oluşturulamadı");

        let dpi = GetDpiForSystem().max(96) as f32;
        let scale = dpi / 96.0;
        let screen_w = GetSystemMetrics(SM_CXSCREEN).max(800);
        let screen_h = GetSystemMetrics(SM_CYSCREEN).max(600);

        #[allow(unused_mut)]
        let mut cfg = AppConfig::load();
        // Auto-register Windows startup on first release launch (toggleable anytime!)
        #[cfg(not(debug_assertions))]
        if !cfg.autostart_initialized {
            let _ = config::set_autostart(true);
            cfg.autostart_initialized = true;
            cfg.save();
        }

        let fonts = FontBook::load_system();
        let index = AppIndex::new();
        let media = MediaController::start();
        let last_media = media.snapshot();
        let sys = SystemMonitor::new();
        let mut notch = NotchState::new();
        let launcher = LauncherState::new();
        let tray_icon = create_procedural_tray_icon();

        if !cfg.notch_enabled {
            let _ = ShowWindow(notch_hwnd, SW_HIDE);
        }

        // Enable file drop, clipboard listener, global Alt+Space hotkey, tray icon
        DragAcceptFiles(notch_hwnd, true);
        let _ = AddClipboardFormatListener(notch_hwnd);
        let hotkey_ok = RegisterHotKey(
            notch_hwnd,
            HOTKEY_ALT_SPACE,
            MOD_ALT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        )
        .is_ok();
        let fallback_ok = RegisterHotKey(
            notch_hwnd,
            HOTKEY_CTRL_ALT_SPACE,
            MOD_CONTROL | MOD_ALT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        )
        .is_ok();
        let _ = RegisterHotKey(
            notch_hwnd,
            HOTKEY_TOGGLE_PANEL,
            MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            VK_SPACE.0 as u32,
        );
        if !hotkey_ok {
            if fallback_ok {
                notch.show_toast("Alt+Space kullanımda • Ctrl+Alt+Space aktif");
            } else {
                notch.show_toast("Kısayol çakıştı • Çentik/Tepsiden arama aç");
            }
        }
        add_tray_icon(notch_hwnd, tray_icon);

        let mut runtime = AppRuntime {
            notch_hwnd,
            launcher_hwnd,
            tray_icon,
            scale,
            screen_w,
            screen_h,
            fonts,
            cfg,
            index,
            media,
            last_media,
            sys,
            notch,
            launcher,
            tracking_mouse: false,
        };

        // Initial render of the notch
        if runtime.cfg.notch_enabled {
            runtime.notch.render(
                runtime.notch_hwnd,
                &mut runtime.fonts,
                runtime.scale,
                runtime.screen_w,
                &runtime.cfg,
                &runtime.last_media,
                &runtime.sys,
            );
        }

        APP.with(|cell| {
            *cell.borrow_mut() = Some(runtime);
        });

        SetTimer(notch_hwnd, TIMER_ANIM, 16, None);
        SetTimer(notch_hwnd, TIMER_SLOW, 1000, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = KillTimer(notch_hwnd, TIMER_ANIM);
        let _ = KillTimer(notch_hwnd, TIMER_SLOW);
        let _ = UnregisterHotKey(notch_hwnd, HOTKEY_ALT_SPACE);
        let _ = UnregisterHotKey(notch_hwnd, HOTKEY_CTRL_ALT_SPACE);
        let _ = UnregisterHotKey(notch_hwnd, HOTKEY_TOGGLE_PANEL);
        let _ = RemoveClipboardFormatListener(notch_hwnd);
        remove_tray_icon(notch_hwnd);

        APP.with(|cell| {
            if let Some(rt) = cell.borrow_mut().take() {
                if !rt.tray_icon.is_invalid() {
                    let _ = DestroyIcon(rt.tray_icon);
                }
            }
        });

        CoUninitialize();
    }
}

unsafe extern "system" fn notch_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_HOTKEY => {
            let hk = wparam.0 as i32;
            if hk == HOTKEY_ALT_SPACE || hk == HOTKEY_CTRL_ALT_SPACE {
                with_app(|app| toggle_launcher(app));
            } else if hk == HOTKEY_TOGGLE_PANEL {
                with_app(|app| {
                    if !app.cfg.notch_enabled {
                        toggle_notch_visibility(app);
                    }
                    app.notch.hidden_by_fullscreen = false;
                    let _ = ShowWindow(app.notch_hwnd, SW_SHOWNOACTIVATE);
                    app.notch.toggle_open();
                });
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_ANIM {
                with_app(|app| {
                    // Safety net: ensure notch collapses if Windows ever drops WM_MOUSELEAVE
                    if app.notch.hovered && !app.notch.dragging_volume {
                        let mut pt = POINT::default();
                        let mut wr = RECT::default();
                        if GetCursorPos(&mut pt).is_ok()
                            && GetWindowRect(app.notch_hwnd, &mut wr).is_ok()
                        {
                            let inside = pt.x >= wr.left
                                && pt.x <= wr.right
                                && pt.y >= wr.top
                                && pt.y <= wr.bottom;
                            if !inside {
                                app.tracking_mouse = false;
                                app.notch.on_mouse_leave();
                            }
                        }
                    }

                    if app.cfg.notch_enabled && !app.notch.hidden_by_fullscreen {
                        if app.notch.tick(&app.last_media) {
                            app.notch.render(
                                app.notch_hwnd,
                                &mut app.fonts,
                                app.scale,
                                app.screen_w,
                                &app.cfg,
                                &app.last_media,
                                &app.sys,
                            );
                        }
                    }
                    if app.launcher.needs_redraw() {
                        app.launcher.render(
                            app.launcher_hwnd,
                            &mut app.fonts,
                            app.scale,
                            app.screen_w,
                            app.screen_h,
                            app.index.total_apps(),
                        );
                    }
                });
            } else if wparam.0 == TIMER_SLOW {
                with_app(|app| {
                    app.screen_w = GetSystemMetrics(SM_CXSCREEN).max(800);
                    app.screen_h = GetSystemMetrics(SM_CYSCREEN).max(600);
                    app.sys.refresh();
                    let new_media = app.media.snapshot();
                    if new_media != app.last_media {
                        app.last_media = new_media;
                    }

                    // Fullscreen auto-hide
                    if app.cfg.notch_enabled {
                        let should_hide = app.cfg.hide_on_fullscreen
                            && !app.notch.pinned
                            && sysinfo::is_fullscreen_active(&[app.notch_hwnd, app.launcher_hwnd]);
                        if should_hide != app.notch.hidden_by_fullscreen {
                            app.notch.hidden_by_fullscreen = should_hide;
                            if should_hide {
                                let _ = ShowWindow(app.notch_hwnd, SW_HIDE);
                            } else {
                                let _ = ShowWindow(app.notch_hwnd, SW_SHOWNOACTIVATE);
                                app.notch.dirty = true;
                            }
                        }
                    }
                    app.notch.dirty = true;
                });
            }
            LRESULT(0)
        }
        WM_CLIPBOARDUPDATE => {
            with_app(|app| {
                if let Some(txt) = sysinfo::read_clipboard_text() {
                    if app.cfg.push_clip(txt) {
                        app.notch.dirty = true;
                    }
                }
            });
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut c_void);
            let count = DragQueryFileW(hdrop, 0xFFFFFFFF, None);
            let mut paths = Vec::new();
            for i in 0..count {
                let len = DragQueryFileW(hdrop, i, None);
                if len > 0 {
                    let mut buf = vec![0u16; (len + 1) as usize];
                    DragQueryFileW(hdrop, i, Some(&mut buf));
                    paths.push(String::from_utf16_lossy(&buf[..len as usize]));
                }
            }
            DragFinish(hdrop);
            with_app(|app| {
                app.notch.on_files_dropped(paths, &mut app.cfg);
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let lx = loword_i16(lparam.0) as f32;
            let ly = hiword_i16(lparam.0) as f32;
            with_app(|app| {
                if !app.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    let _ = TrackMouseEvent(&mut tme);
                    app.tracking_mouse = true;
                }
                let sx = lx / app.scale;
                let sy = ly / app.scale;
                app.notch.on_mouse_move(sx, sy, &mut app.sys);
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            with_app(|app| {
                app.tracking_mouse = false;
                app.notch.on_mouse_leave();
            });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = hiword_i16(wparam.0 as isize);
            with_app(|app| {
                app.notch.on_mouse_wheel(delta, &app.cfg);
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let lx = loword_i16(lparam.0) as f32;
            let ly = hiword_i16(lparam.0) as f32;
            let event = with_app(|app| {
                let sx = lx / app.scale;
                let sy = ly / app.scale;
                let ev = app.notch.on_mouse_down(
                    sx,
                    sy,
                    &mut app.cfg,
                    &app.media,
                    &mut app.sys,
                );
                if app.notch.dragging_volume {
                    SetCapture(hwnd);
                }
                ev
            });

            if let Some(ev) = event {
                match ev {
                    NotchEvent::OpenLauncher => {
                        with_app(|app| open_launcher(app));
                    }
                    NotchEvent::RequestNoteFocus(enable) => {
                        set_notch_activatable(hwnd, enable);
                        if enable {
                            force_foreground(hwnd);
                        }
                    }
                    NotchEvent::OpenFilePicker => {
                        if let Some(path) = sysinfo::pick_file_dialog(hwnd) {
                            with_app(|app| {
                                app.notch.on_files_dropped(vec![path], &mut app.cfg);
                            });
                        }
                    }
                    NotchEvent::None => {}
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            with_app(|app| {
                app.notch.on_mouse_up();
            });
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if loword_i16(wparam.0 as isize) as u32 == WA_INACTIVE {
                with_app(|app| {
                    if app.notch.note_editing {
                        app.notch.note_editing = false;
                        app.cfg.save();
                        app.notch.dirty = true;
                        set_notch_activatable(hwnd, false);
                    }
                });
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            with_app(|app| {
                if !app.notch.note_editing {
                    return;
                }
                if vk == VK_ESCAPE.0 {
                    app.notch.note_editing = false;
                    app.cfg.save();
                    app.notch.dirty = true;
                    set_notch_activatable(hwnd, false);
                } else if vk == VK_BACK.0 {
                    app.notch.on_note_backspace(&mut app.cfg);
                } else if vk == b'V' as u16 && is_ctrl_down() {
                    app.notch.on_note_paste(&mut app.cfg);
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                with_app(|app| {
                    if app.notch.note_editing && !(is_ctrl_down() && (ch == '\u{16}' || ch == 'v')) {
                        app.notch.on_note_char(ch, &mut app.cfg);
                    }
                });
            }
            LRESULT(0)
        }
        WM_TRAYICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            if event == WM_LBUTTONUP {
                with_app(|app| open_launcher(app));
            } else if event == WM_RBUTTONUP {
                show_tray_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xFFFF) as usize;
            match id {
                MENU_LAUNCHER => {
                    with_app(|app| open_launcher(app));
                }
                MENU_TOGGLE_PANEL_OPEN => {
                    with_app(|app| {
                        if !app.cfg.notch_enabled {
                            toggle_notch_visibility(app);
                        }
                        app.notch.toggle_open();
                    });
                }
                MENU_AUTO_HIDE => {
                    with_app(|app| {
                        app.cfg.auto_hide_notch = !app.cfg.auto_hide_notch;
                        app.cfg.save();
                        app.notch.dirty = true;
                        app.notch.show_toast(if app.cfg.auto_hide_notch {
                            "Üst panel: Açılır-kapanır"
                        } else {
                            "Üst panel: Sabit kompakt bar"
                        });
                    });
                }
                MENU_TOGGLE_NOTCH => {
                    with_app(|app| toggle_notch_visibility(app));
                }
                MENU_AUTOSTART => {
                    with_app(|app| {
                        let next = !app.notch.autostart_cached;
                        if config::set_autostart(next).is_ok() {
                            app.notch.autostart_cached = next;
                            app.notch.show_toast(if next {
                                "Başlangıçta açma: Açık"
                            } else {
                                "Başlangıçta açma: Kapalı"
                            });
                        }
                    });
                }
                MENU_REFRESH => {
                    with_app(|app| {
                        app.index.refresh_async();
                        app.notch.show_toast("Uygulamalar yenileniyor...");
                    });
                }
                MENU_EXIT => {
                    PostQuitMessage(0);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe extern "system" fn launcher_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ACTIVATE => {
            if loword_i16(wparam.0 as isize) as u32 == WA_INACTIVE {
                with_app(|app| close_launcher(app));
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            with_app(|app| {
                if !app.launcher.visible {
                    return;
                }
                if vk == VK_ESCAPE.0 {
                    close_launcher(app);
                } else if vk == VK_UP.0 {
                    app.launcher.move_selection(-1);
                } else if vk == VK_DOWN.0 || vk == VK_TAB.0 {
                    app.launcher.move_selection(1);
                } else if vk == VK_BACK.0 {
                    app.launcher.on_backspace(is_ctrl_down(), &app.index, &app.cfg);
                } else if vk == b'V' as u16 && is_ctrl_down() {
                    app.launcher.on_paste(&app.index, &app.cfg);
                } else if vk == VK_RETURN.0 {
                    if let Some(effect) = app.launcher.activate_selected(&mut app.cfg) {
                        let _ = ShowWindow(app.launcher_hwnd, SW_HIDE);
                        apply_post_launch(app, effect);
                    }
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                with_app(|app| {
                    if app.launcher.visible && !(is_ctrl_down() && ch == '\u{16}') {
                        app.launcher.on_char(ch, &app.index, &app.cfg);
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let lx = loword_i16(lparam.0) as f32;
            let ly = hiword_i16(lparam.0) as f32;
            with_app(|app| {
                app.launcher.on_mouse_move(lx / app.scale, ly / app.scale);
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let lx = loword_i16(lparam.0) as f32;
            let ly = hiword_i16(lparam.0) as f32;
            with_app(|app| {
                if let Some(effect) =
                    app.launcher
                        .on_click(lx / app.scale, ly / app.scale, &mut app.cfg)
                {
                    let _ = ShowWindow(app.launcher_hwnd, SW_HIDE);
                    apply_post_launch(app, effect);
                }
            });
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

fn toggle_launcher(app: &mut AppRuntime) {
    if app.launcher.visible {
        close_launcher(app);
    } else {
        open_launcher(app);
    }
}

fn open_launcher(app: &mut AppRuntime) {
    app.launcher.open(&app.index, &app.cfg);
    app.launcher.render(
        app.launcher_hwnd,
        &mut app.fonts,
        app.scale,
        app.screen_w,
        app.screen_h,
        app.index.total_apps(),
    );
    unsafe {
        let _ = ShowWindow(app.launcher_hwnd, SW_SHOW);
        force_foreground(app.launcher_hwnd);
    }
}

fn close_launcher(app: &mut AppRuntime) {
    if app.launcher.visible {
        app.launcher.close();
        unsafe {
            let _ = ShowWindow(app.launcher_hwnd, SW_HIDE);
        }
    }
}

fn toggle_notch_visibility(app: &mut AppRuntime) {
    app.cfg.notch_enabled = !app.cfg.notch_enabled;
    app.cfg.save();
    unsafe {
        if app.cfg.notch_enabled {
            app.notch.hidden_by_fullscreen = false;
            app.notch.dirty = true;
            let _ = ShowWindow(app.notch_hwnd, SW_SHOWNOACTIVATE);
            app.notch.render(
                app.notch_hwnd,
                &mut app.fonts,
                app.scale,
                app.screen_w,
                &app.cfg,
                &app.last_media,
                &app.sys,
            );
        } else {
            let _ = ShowWindow(app.notch_hwnd, SW_HIDE);
        }
    }
}

fn apply_post_launch(app: &mut AppRuntime, effect: PostLaunchEffect) {
    match effect {
        PostLaunchEffect::None => {}
        PostLaunchEffect::RefreshIndex => {
            app.index.refresh_async();
            app.notch.show_toast("Uygulama listesi yenileniyor...");
        }
        PostLaunchEffect::ToggleNotch => {
            toggle_notch_visibility(app);
        }
        PostLaunchEffect::CopiedToast(msg) => {
            app.notch.show_toast(msg);
        }
    }
}

unsafe fn set_notch_activatable(hwnd: HWND, activatable: bool) {
    let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    let noact = WS_EX_NOACTIVATE.0 as isize;
    let next = if activatable {
        style & !noact
    } else {
        style | noact
    };
    if next != style {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

unsafe fn force_foreground(hwnd: HWND) {
    let fg = GetForegroundWindow();
    let cur_tid = GetCurrentThreadId();
    let fg_tid = if !fg.is_invalid() {
        GetWindowThreadProcessId(fg, None)
    } else {
        0
    };
    let attached = fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(fg_tid, cur_tid, true).as_bool();
    let _ = SetForegroundWindow(hwnd);
    let _ = SetFocus(hwnd);
    if attached {
        let _ = AttachThreadInput(fg_tid, cur_tid, false);
    }
}

unsafe fn is_ctrl_down() -> bool {
    (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0
}

#[inline]
fn loword_i16(v: isize) -> i16 {
    (v & 0xFFFF) as i16
}

#[inline]
fn hiword_i16(v: isize) -> i16 {
    ((v >> 16) & 0xFFFF) as i16
}

unsafe fn add_tray_icon(hwnd: HWND, icon: HICON) {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAYICON,
        hIcon: icon,
        ..Default::default()
    };
    let tip = "Chester Island — Alt+Space Ara";
    for (i, ch) in tip.encode_utf16().take(nid.szTip.len() - 1).enumerate() {
        nid.szTip[i] = ch;
    }
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
}

unsafe fn remove_tray_icon(hwnd: HWND) {
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    };
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
}

unsafe fn show_tray_menu(hwnd: HWND) {
    let (notch_on, auto_hide_on, autostart_on) = with_app(|app| {
        app.notch.autostart_cached = config::is_autostart_enabled();
        (
            app.cfg.notch_enabled,
            app.cfg.auto_hide_notch,
            app.notch.autostart_cached,
        )
    })
    .unwrap_or((true, true, false));

    let Ok(hmenu) = CreatePopupMenu() else {
        return;
    };

    let m1 = sysinfo::to_wide("Hızlı Arama  (Alt + Space)");
    let m_open = sysinfo::to_wide("Üst Paneli Aç / Kapat  (Alt + Shift + Space)");
    let m_hide = sysinfo::to_wide("Üst Panel: Otomatik Gizle (İnce Çizgi)");
    let m2 = sysinfo::to_wide("Üst Paneli Etkinleştir");
    let m3 = sysinfo::to_wide("Windows Başlangıcında Çalıştır");
    let m4 = sysinfo::to_wide("Uygulamaları Yenile");
    let m5 = sysinfo::to_wide("Çıkış");

    let _ = AppendMenuW(hmenu, MF_STRING, MENU_LAUNCHER, PCWSTR(m1.as_ptr()));
    let _ = AppendMenuW(hmenu, MF_STRING, MENU_TOGGLE_PANEL_OPEN, PCWSTR(m_open.as_ptr()));
    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(
        hmenu,
        MF_STRING | if auto_hide_on { MF_CHECKED } else { MF_UNCHECKED },
        MENU_AUTO_HIDE,
        PCWSTR(m_hide.as_ptr()),
    );
    let _ = AppendMenuW(
        hmenu,
        MF_STRING | if notch_on { MF_CHECKED } else { MF_UNCHECKED },
        MENU_TOGGLE_NOTCH,
        PCWSTR(m2.as_ptr()),
    );
    let _ = AppendMenuW(
        hmenu,
        MF_STRING | if autostart_on { MF_CHECKED } else { MF_UNCHECKED },
        MENU_AUTOSTART,
        PCWSTR(m3.as_ptr()),
    );
    let _ = AppendMenuW(hmenu, MF_STRING, MENU_REFRESH, PCWSTR(m4.as_ptr()));
    let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
    let _ = AppendMenuW(hmenu, MF_STRING, MENU_EXIT, PCWSTR(m5.as_ptr()));

    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    // Temporarily foreground notch so tray menu closes on outside click
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(
        hmenu,
        TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
        pt.x,
        pt.y,
        0,
        hwnd,
        None,
    );
    let _ = DestroyMenu(hmenu);
}

/// Generates a clean 32x32 indigo Dynamic Island pill icon for the Windows System Tray.
unsafe fn create_procedural_tray_icon() -> HICON {
    let size = 32i32;
    let screen_dc = GetDC(HWND::default());
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits: *mut c_void = std::ptr::null_mut();
    let Ok(color_bmp) = CreateDIBSection(screen_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
        ReleaseDC(HWND::default(), screen_dc);
        return HICON::default();
    };
    ReleaseDC(HWND::default(), screen_dc);

    if !bits.is_null() {
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
        for y in 0..size {
            for x in 0..size {
                let idx = ((y * size + x) * 4) as usize;
                let dx = (x as f32 - 15.5) / 14.0;
                let dy = (y as f32 - 15.5) / 14.0;
                let r2 = dx * dx + dy * dy;
                if r2 <= 1.0 {
                    // Indigo circle background with sleek dark pill in center
                    let in_pill = y >= 11 && y <= 20 && x >= 6 && x <= 25;
                    let in_dot = (x as f32 - 11.0).hypot(y as f32 - 15.5) < 2.3;
                    if in_dot {
                        px[idx] = 148;
                        px[idx + 1] = 214;
                        px[idx + 2] = 62;
                        px[idx + 3] = 255;
                    } else if in_pill {
                        px[idx] = 24;
                        px[idx + 1] = 16;
                        px[idx + 2] = 14;
                        px[idx + 3] = 255;
                    } else {
                        px[idx] = 255;
                        px[idx + 1] = 148;
                        px[idx + 2] = 108;
                        px[idx + 3] = 255;
                    }
                } else {
                    px[idx] = 0;
                    px[idx + 1] = 0;
                    px[idx + 2] = 0;
                    px[idx + 3] = 0;
                }
            }
        }
    }

    let mask_bmp = CreateBitmap(size, size, 1, 1, None);
    let info = ICONINFO {
        fIcon: true.into(),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask_bmp,
        hbmColor: color_bmp,
    };
    let hicon = CreateIconIndirect(&info).unwrap_or_default();
    let _ = DeleteObject(color_bmp);
    let _ = DeleteObject(mask_bmp);
    hicon
}
