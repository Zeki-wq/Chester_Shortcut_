use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ,
};

const RUN_KEY_PATH: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const APP_REG_NAME: &str = "ChesterIsland";

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub notes: String,
    pub shelf_files: Vec<String>,
    pub pinned_clips: Vec<String>,
    pub recent_clips: Vec<String>,
    pub launch_counts: HashMap<String, u32>,
    pub notch_enabled: bool,
    pub hide_on_fullscreen: bool,
    #[serde(default = "default_true")]
    pub auto_hide_notch: bool,
    #[serde(default)]
    pub autostart_initialized: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            notes: "Hızlı notlarını buraya yazabilirsin.\nAlt + Space ile uygulama arayabilirsin.".to_string(),
            shelf_files: Vec::new(),
            pinned_clips: Vec::new(),
            recent_clips: Vec::new(),
            launch_counts: HashMap::new(),
            notch_enabled: true,
            hide_on_fullscreen: true,
            auto_hide_notch: true,
            autostart_initialized: false,
        }
    }
}

impl AppConfig {
    pub fn data_dir() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        let dir = base.join("ChesterIsland");
        let _ = fs::create_dir_all(&dir);
        dir
    }

    pub fn config_path() -> PathBuf {
        Self::data_dir().join("state.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&content) {
                cfg.shelf_files.retain(|p| PathBuf::from(p).exists());
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn record_launch(&mut self, id: &str) {
        let count = self.launch_counts.entry(id.to_string()).or_insert(0);
        *count = count.saturating_add(1);
        self.save();
    }

    pub fn push_clip(&mut self, text: String) -> bool {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return false;
        }
        // Cap individual clipboard entry to keep RAM and JSON light
        let stored: String = if text.chars().count() > 2000 {
            text.chars().take(2000).collect()
        } else {
            text
        };

        if self.recent_clips.first().map(|s| s == &stored).unwrap_or(false) {
            return false;
        }
        self.recent_clips.retain(|s| s != &stored);
        self.recent_clips.insert(0, stored);
        if self.recent_clips.len() > 25 {
            self.recent_clips.truncate(25);
        }
        self.save();
        true
    }

    pub fn toggle_pin_clip(&mut self, text: &str) {
        if let Some(pos) = self.pinned_clips.iter().position(|s| s == text) {
            self.pinned_clips.remove(pos);
        } else {
            self.pinned_clips.insert(0, text.to_string());
            if self.pinned_clips.len() > 10 {
                self.pinned_clips.truncate(10);
            }
        }
        self.save();
    }

    pub fn add_shelf_file(&mut self, path: String) -> bool {
        if !PathBuf::from(&path).exists() {
            return false;
        }
        if self.shelf_files.iter().any(|p| p.eq_ignore_ascii_case(&path)) {
            return false;
        }
        self.shelf_files.insert(0, path);
        if self.shelf_files.len() > 16 {
            self.shelf_files.truncate(16);
        }
        self.save();
        true
    }

    pub fn remove_shelf_file(&mut self, index: usize) {
        if index < self.shelf_files.len() {
            self.shelf_files.remove(index);
            self.save();
        }
    }
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn is_autostart_enabled() -> bool {
    unsafe {
        let subkey = to_wide(RUN_KEY_PATH);
        let value_name = to_wide(APP_REG_NAME);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut data_len = 0u32;
        let exists = RegQueryValueExW(
            hkey,
            PCWSTR(value_name.as_ptr()),
            None,
            None,
            None,
            Some(&mut data_len),
        )
        .is_ok()
            && data_len > 0;
        let _ = RegCloseKey(hkey);
        exists
    }
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    unsafe {
        let subkey = to_wide(RUN_KEY_PATH);
        let value_name = to_wide(APP_REG_NAME);
        let mut hkey = HKEY::default();
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .ok()
        .map_err(|e| format!("Kayıt defteri açılamadı: {e}"))?;

        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("Exe yolu alınamadı: {e}"))?;
            let quoted = format!("\"{}\"", exe.display());
            let wide = to_wide(&quoted);
            let bytes = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            RegSetValueExW(
                hkey,
                PCWSTR(value_name.as_ptr()),
                0,
                REG_SZ,
                Some(bytes),
            )
            .ok()
            .map_err(|e| format!("Başlangıç kaydı yazılamadı: {e}"))
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(value_name.as_ptr()));
            Ok(())
        };

        let _ = RegCloseKey(hkey);
        result
    }
}
