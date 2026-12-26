use std::mem::size_of;
use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, FILETIME, HGLOBAL, HANDLE, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Shutdown::LockWorkStation;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    SHEmptyRecycleBinW, SHQueryUserNotificationState, ShellExecuteW, DROPFILES,
    QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHERB_NOCONFIRMATION,
    SHERB_NOPROGRESSUI, SHERB_NOSOUND,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, GWL_STYLE, SW_SHOWNORMAL,
    WS_CAPTION,
};

#[derive(Debug, Clone)]
pub struct SystemStats {
    pub cpu_percent: f32,
    pub ram_percent: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
    pub volume: f32,
    pub muted: bool,
    pub battery_percent: Option<u8>,
    pub battery_charging: bool,
}

impl Default for SystemStats {
    fn default() -> Self {
        Self {
            cpu_percent: 0.0,
            ram_percent: 0.0,
            ram_used_gb: 0.0,
            ram_total_gb: 0.0,
            volume: 0.5,
            muted: false,
            battery_percent: None,
            battery_charging: false,
        }
    }
}

pub struct SystemMonitor {
    prev_idle: u64,
    prev_kernel: u64,
    prev_user: u64,
    pub stats: SystemStats,
}

impl SystemMonitor {
    pub fn new() -> Self {
        let (idle, kernel, user) = read_system_times();
        let mut mon = Self {
            prev_idle: idle,
            prev_kernel: kernel,
            prev_user: user,
            stats: SystemStats::default(),
        };
        mon.refresh();
        mon
    }

    pub fn refresh(&mut self) {
        let (idle, kernel, user) = read_system_times();
        let d_idle = idle.saturating_sub(self.prev_idle);
        let d_kernel = kernel.saturating_sub(self.prev_kernel);
        let d_user = user.saturating_sub(self.prev_user);
        let d_total = d_kernel.saturating_add(d_user);
        if d_total > 0 {
            let busy = d_total.saturating_sub(d_idle);
            self.stats.cpu_percent = ((busy as f64 / d_total as f64) * 100.0).clamp(0.0, 100.0) as f32;
            self.prev_idle = idle;
            self.prev_kernel = kernel;
            self.prev_user = user;
        }

        unsafe {
            let mut mem = MEMORYSTATUSEX {
                dwLength: size_of::<MEMORYSTATUSEX>() as u32,
                ..Default::default()
            };
            if GlobalMemoryStatusEx(&mut mem).is_ok() {
                let total = mem.ullTotalPhys as f64 / (1024.0 * 1024.0 * 1024.0);
                let avail = mem.ullAvailPhys as f64 / (1024.0 * 1024.0 * 1024.0);
                self.stats.ram_total_gb = total as f32;
                self.stats.ram_used_gb = (total - avail).max(0.0) as f32;
                self.stats.ram_percent = mem.dwMemoryLoad as f32;
            }

            let mut pwr = SYSTEM_POWER_STATUS::default();
            if GetSystemPowerStatus(&mut pwr).is_ok() {
                if pwr.BatteryFlag == 128 || pwr.BatteryLifePercent > 100 {
                    self.stats.battery_percent = None;
                    self.stats.battery_charging = false;
                } else {
                    self.stats.battery_percent = Some(pwr.BatteryLifePercent);
                    self.stats.battery_charging = pwr.ACLineStatus == 1;
                }
            }
        }

        if let Some((vol, muted)) = get_master_volume() {
            self.stats.volume = vol;
            self.stats.muted = muted;
        }
    }

    pub fn set_volume(&mut self, level: f32) {
        let clamped = level.clamp(0.0, 1.0);
        if set_master_volume(clamped) {
            self.stats.volume = clamped;
            if clamped > 0.01 && self.stats.muted {
                let _ = set_master_mute(false);
                self.stats.muted = false;
            }
        }
    }

    pub fn toggle_mute(&mut self) {
        let target = !self.stats.muted;
        if set_master_mute(target) {
            self.stats.muted = target;
        }
    }
}

fn filetime_to_u64(ft: FILETIME) -> u64 {
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn read_system_times() -> (u64, u64, u64) {
    unsafe {
        let mut idle = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
            (
                filetime_to_u64(idle),
                filetime_to_u64(kernel),
                filetime_to_u64(user),
            )
        } else {
            (0, 0, 0)
        }
    }
}

fn get_audio_endpoint() -> Option<IAudioEndpointVolume> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
        device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
    }
}

pub fn get_master_volume() -> Option<(f32, bool)> {
    let ep = get_audio_endpoint()?;
    unsafe {
        let vol = ep.GetMasterVolumeLevelScalar().ok()?;
        let mute = ep.GetMute().ok()?.as_bool();
        Some((vol.clamp(0.0, 1.0), mute))
    }
}

pub fn set_master_volume(level: f32) -> bool {
    let Some(ep) = get_audio_endpoint() else {
        return false;
    };
    unsafe {
        ep.SetMasterVolumeLevelScalar(level.clamp(0.0, 1.0), std::ptr::null())
            .is_ok()
    }
}

pub fn set_master_mute(mute: bool) -> bool {
    let Some(ep) = get_audio_endpoint() else {
        return false;
    };
    unsafe { ep.SetMute(mute, std::ptr::null()).is_ok() }
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn read_clipboard_text() -> Option<String> {
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 65536 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(s)
        })();
        let _ = CloseClipboard();
        result
    }
}

pub fn write_clipboard_text(text: &str) -> bool {
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return false;
        }
        let ok = (|| {
            if EmptyClipboard().is_err() {
                return false;
            }
            let wide = to_wide(text);
            let byte_len = wide.len() * size_of::<u16>();
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
                return false;
            };
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                return false;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(hmem);
            SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(hmem.0)).is_ok()
        })();
        let _ = CloseClipboard();
        ok
    }
}

/// Copies files to Windows clipboard as CF_HDROP so user can Ctrl+V them anywhere!
pub fn write_clipboard_files(paths: &[String]) -> bool {
    let valid: Vec<&str> = paths
        .iter()
        .map(|s| s.as_str())
        .filter(|p| Path::new(p).exists())
        .collect();
    if valid.is_empty() {
        return false;
    }

    let mut wide_paths: Vec<u16> = Vec::new();
    for p in valid {
        wide_paths.extend(p.encode_utf16());
        wide_paths.push(0);
    }
    wide_paths.push(0); // Double-null terminator

    let header_size = size_of::<DROPFILES>();
    let total_bytes = header_size + wide_paths.len() * size_of::<u16>();

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return false;
        }
        let ok = (|| {
            if EmptyClipboard().is_err() {
                return false;
            }
            let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, total_bytes) else {
                return false;
            };
            let ptr = GlobalLock(hmem) as *mut u8;
            if ptr.is_null() {
                return false;
            }
            let dropfiles = DROPFILES {
                pFiles: header_size as u32,
                pt: POINT { x: 0, y: 0 },
                fNC: BOOL(0),
                fWide: BOOL(1),
            };
            std::ptr::write(ptr as *mut DROPFILES, dropfiles);
            std::ptr::copy_nonoverlapping(
                wide_paths.as_ptr() as *const u8,
                ptr.add(header_size),
                wide_paths.len() * size_of::<u16>(),
            );
            let _ = GlobalUnlock(hmem);
            SetClipboardData(CF_HDROP.0 as u32, HANDLE(hmem.0)).is_ok()
        })();
        let _ = CloseClipboard();
        ok
    }
}

pub fn pick_file_dialog(owner: HWND) -> Option<String> {
    let mut buffer = vec![0u16; 4096];
    let filter = to_wide("Tüm Dosyalar (*.*)\0*.*\0\0");
    let title = to_wide("Dosya Rafına Ekle");
    let mut ofn = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(buffer.as_mut_ptr()),
        nMaxFile: buffer.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };

    unsafe {
        if GetOpenFileNameW(&mut ofn).as_bool() {
            let end = buffer.iter().position(|&c| c == 0).unwrap_or(0);
            if end > 0 {
                return Some(String::from_utf16_lossy(&buffer[..end]));
            }
        }
    }
    None
}

pub fn open_shell(target: &str, args: Option<&str>) {
    let verb = to_wide("open");
    let file = to_wide(target);
    let params = args.map(to_wide);
    unsafe {
        ShellExecuteW(
            HWND::default(),
            PCWSTR(verb.as_ptr()),
            PCWSTR(file.as_ptr()),
            params
                .as_ref()
                .map(|p| PCWSTR(p.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn reveal_in_explorer(path: &str) {
    let arg = format!("/select,\"{}\"", path);
    open_shell("explorer.exe", Some(&arg));
}

pub fn lock_screen() {
    unsafe {
        let _ = LockWorkStation();
    }
}

pub fn empty_recycle_bin() {
    unsafe {
        let _ = SHEmptyRecycleBinW(
            HWND::default(),
            PCWSTR::null(),
            SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
        );
    }
}

pub fn is_fullscreen_active(own_hwnds: &[HWND]) -> bool {
    unsafe {
        if let Ok(state) = SHQueryUserNotificationState() {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_PRESENTATION_MODE {
                return true;
            }
        }

        let fg = GetForegroundWindow();
        if fg.is_invalid() || own_hwnds.contains(&fg) {
            return false;
        }

        let mut class_buf = [0u16; 128];
        let len = GetClassNameW(fg, &mut class_buf);
        if len > 0 {
            let cls = String::from_utf16_lossy(&class_buf[..len as usize]);
            if matches!(
                cls.as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            ) {
                return false;
            }
        }

        let mut rect = RECT::default();
        if GetWindowRect(fg, &mut rect).is_err() {
            return false;
        }

        let hmon = MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return false;
        }

        let mon = mi.rcMonitor;
        let covers_monitor = rect.left <= mon.left
            && rect.top <= mon.top
            && rect.right >= mon.right
            && rect.bottom >= mon.bottom;

        if !covers_monitor {
            return false;
        }

        // Distinguish true fullscreen (borderless video/game) from maximized window with auto-hide taskbar
        let style = GetWindowLongW(fg, GWL_STYLE) as u32;
        let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
        !has_caption
    }
}

pub fn format_file_size(path: &str) -> String {
    let Ok(meta) = std::fs::metadata(path) else {
        return "—".to_string();
    };
    if meta.is_dir() {
        return "Klasör".to_string();
    }
    let bytes = meta.len() as f64;
    if bytes < 1024.0 {
        format!("{} B", meta.len())
    } else if bytes < 1024.0 * 1024.0 {
        format!("{:.1} KB", bytes / 1024.0)
    } else if bytes < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", bytes / (1024.0 * 1024.0))
    } else {
        format!("{:.2} GB", bytes / (1024.0 * 1024.0 * 1024.0))
    }
}
