use crate::config::AppConfig;
use crate::sysinfo;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, SHGetKnownFolderItem,
    KF_FLAG_DEFAULT, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemKind {
    App,
    File,
    Command,
    Web,
    Calculator,
}

#[derive(Debug, Clone)]
pub enum LaunchAction {
    OpenPath(String),
    AppsFolderId(String),
    Url(String),
    CopyText(String),
    SystemCmd(SystemCommand),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemCommand {
    Lock,
    Settings,
    TaskManager,
    EmptyRecycleBin,
    Sleep,
    Restart,
    Shutdown,
    RefreshIndex,
    ToggleNotch,
}

#[derive(Debug, Clone)]
pub struct SearchItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub kind: ItemKind,
    pub action: LaunchAction,
    pub search_key: String,
    pub initials: String,
}

pub struct AppIndex {
    items: Arc<Mutex<Vec<SearchItem>>>,
    indexing: Arc<Mutex<bool>>,
}

impl AppIndex {
    pub fn new() -> Self {
        let idx = Self {
            items: Arc::new(Mutex::new(builtin_commands())),
            indexing: Arc::new(Mutex::new(false)),
        };
        idx.refresh_async();
        idx
    }

    pub fn refresh_async(&self) {
        if let Ok(mut flag) = self.indexing.lock() {
            if *flag {
                return;
            }
            *flag = true;
        }
        let items = Arc::clone(&self.items);
        let indexing = Arc::clone(&self.indexing);

        thread::spawn(move || {
            let built = build_full_index();
            if let Ok(mut guard) = items.lock() {
                *guard = built;
            }
            if let Ok(mut flag) = indexing.lock() {
                *flag = false;
            }
        });
    }

    pub fn total_apps(&self) -> usize {
        self.items
            .lock()
            .map(|list| list.iter().filter(|i| i.kind == ItemKind::App).count())
            .unwrap_or(0)
    }

    pub fn search(&self, query: &str, cfg: &AppConfig) -> Vec<SearchItem> {
        let trimmed = query.trim();
        let mut results: Vec<SearchItem> = Vec::new();

        // 1. Live math calculator
        if let Some(val_str) = eval_math_expression(trimmed) {
            results.push(SearchItem {
                id: format!("calc:{trimmed}"),
                title: format!("= {val_str}"),
                subtitle: format!("{trimmed}  •  Enter ile panoya kopyala"),
                kind: ItemKind::Calculator,
                action: LaunchAction::CopyText(val_str),
                search_key: String::new(),
                initials: String::new(),
            });
        }

        // 2. Explicit web shortcuts (g ..., yt ..., direct URL)
        let lower = trimmed.to_lowercase();
        if let Some(q) = lower.strip_prefix("g ").or_else(|| lower.strip_prefix("google ")) {
            let raw_q = trimmed[trimmed.len() - q.len()..].trim();
            if !raw_q.is_empty() {
                results.push(SearchItem {
                    id: format!("web:g:{raw_q}"),
                    title: format!("Google'da Ara: {raw_q}"),
                    subtitle: "Varsayılan tarayıcıda aç".to_string(),
                    kind: ItemKind::Web,
                    action: LaunchAction::Url(format!(
                        "https://www.google.com/search?q={}",
                        url_encode(raw_q)
                    )),
                    search_key: String::new(),
                    initials: String::new(),
                });
            }
        } else if let Some(q) = lower
            .strip_prefix("yt ")
            .or_else(|| lower.strip_prefix("youtube "))
        {
            let raw_q = trimmed[trimmed.len() - q.len()..].trim();
            if !raw_q.is_empty() {
                results.push(SearchItem {
                    id: format!("web:yt:{raw_q}"),
                    title: format!("YouTube'da Ara: {raw_q}"),
                    subtitle: "Varsayılan tarayıcıda aç".to_string(),
                    kind: ItemKind::Web,
                    action: LaunchAction::Url(format!(
                        "https://www.youtube.com/results?search_query={}",
                        url_encode(raw_q)
                    )),
                    search_key: String::new(),
                    initials: String::new(),
                });
            }
        } else if looks_like_url(trimmed) {
            let full = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
                trimmed.to_string()
            } else {
                format!("https://{trimmed}")
            };
            results.push(SearchItem {
                id: format!("url:{full}"),
                title: format!("Adrese Git: {trimmed}"),
                subtitle: full.clone(),
                kind: ItemKind::Web,
                action: LaunchAction::Url(full),
                search_key: String::new(),
                initials: String::new(),
            });
        }

        let guard = match self.items.lock() {
            Ok(g) => g,
            Err(_) => return results,
        };

        if trimmed.is_empty() {
            // Show frequently used apps first, then alphabetical popular apps
            let mut apps: Vec<(&SearchItem, u32)> = guard
                .iter()
                .filter(|i| i.kind == ItemKind::App || i.kind == ItemKind::Command)
                .map(|i| {
                    let freq = cfg.launch_counts.get(&i.id).copied().unwrap_or(0);
                    (i, freq)
                })
                .collect();
            apps.sort_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| (a.0.kind != ItemKind::App).cmp(&(b.0.kind != ItemKind::App)))
                    .then_with(|| a.0.title.to_lowercase().cmp(&b.0.title.to_lowercase()))
            });
            for (item, _) in apps.into_iter().take(7) {
                results.push(item.clone());
            }
            return results;
        }

        let norm_query = normalize_tr(trimmed);
        let mut scored: Vec<(i32, &SearchItem)> = Vec::new();
        for item in guard.iter() {
            if let Some(mut score) = fuzzy_score(&norm_query, &item.search_key, &item.initials) {
                if item.kind == ItemKind::App {
                    score += 80;
                } else if item.kind == ItemKind::Command {
                    score += 45;
                }
                if let Some(&cnt) = cfg.launch_counts.get(&item.id) {
                    score += (cnt.min(20) as i32) * 24;
                }
                scored.push((score, item));
            }
        }

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.title.len().cmp(&b.1.title.len()))
        });

        let limit = 7usize.saturating_sub(results.len());
        for (_, item) in scored.into_iter().take(limit) {
            results.push(item.clone());
        }

        // Offer web search fallback when results are few
        if results.len() < 7 && !trimmed.is_empty() && results.iter().all(|r| r.kind != ItemKind::Web)
        {
            results.push(SearchItem {
                id: format!("web:fallback:{trimmed}"),
                title: format!("Google'da Ara: \"{trimmed}\""),
                subtitle: "Web araması yap".to_string(),
                kind: ItemKind::Web,
                action: LaunchAction::Url(format!(
                    "https://www.google.com/search?q={}",
                    url_encode(trimmed)
                )),
                search_key: String::new(),
                initials: String::new(),
            });
        }

        results
    }
}

pub enum PostLaunchEffect {
    None,
    RefreshIndex,
    ToggleNotch,
    CopiedToast(String),
}

pub fn execute_action(item: &SearchItem, cfg: &mut AppConfig) -> PostLaunchEffect {
    cfg.record_launch(&item.id);
    match &item.action {
        LaunchAction::OpenPath(path) => {
            sysinfo::open_shell(path, None);
            PostLaunchEffect::None
        }
        LaunchAction::AppsFolderId(aumid) => {
            let target = format!("shell:AppsFolder\\{aumid}");
            sysinfo::open_shell("explorer.exe", Some(&target));
            PostLaunchEffect::None
        }
        LaunchAction::Url(url) => {
            sysinfo::open_shell(url, None);
            PostLaunchEffect::None
        }
        LaunchAction::CopyText(text) => {
            sysinfo::write_clipboard_text(text);
            PostLaunchEffect::CopiedToast(format!("Kopyalandı: {text}"))
        }
        LaunchAction::SystemCmd(cmd) => match cmd {
            SystemCommand::Lock => {
                sysinfo::lock_screen();
                PostLaunchEffect::None
            }
            SystemCommand::Settings => {
                sysinfo::open_shell("ms-settings:", None);
                PostLaunchEffect::None
            }
            SystemCommand::TaskManager => {
                sysinfo::open_shell("taskmgr.exe", None);
                PostLaunchEffect::None
            }
            SystemCommand::EmptyRecycleBin => {
                sysinfo::empty_recycle_bin();
                PostLaunchEffect::CopiedToast("Geri dönüşüm kutusu boşaltıldı".to_string())
            }
            SystemCommand::Sleep => {
                sysinfo::open_shell("rundll32.exe", Some("powrprof.dll,SetSuspendState 0,1,0"));
                PostLaunchEffect::None
            }
            SystemCommand::Restart => {
                sysinfo::open_shell("shutdown.exe", Some("/r /t 0"));
                PostLaunchEffect::None
            }
            SystemCommand::Shutdown => {
                sysinfo::open_shell("shutdown.exe", Some("/s /t 0"));
                PostLaunchEffect::None
            }
            SystemCommand::RefreshIndex => PostLaunchEffect::RefreshIndex,
            SystemCommand::ToggleNotch => PostLaunchEffect::ToggleNotch,
        },
    }
}

fn make_item(
    id: String,
    title: String,
    subtitle: String,
    kind: ItemKind,
    action: LaunchAction,
    extra_keywords: &str,
) -> SearchItem {
    let search_key = normalize_tr(&format!("{title} {extra_keywords}"));
    let initials = title
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .map(|c| normalize_tr(&c.to_string()))
        .collect::<String>();
    SearchItem {
        id,
        title,
        subtitle,
        kind,
        action,
        search_key,
        initials,
    }
}

fn builtin_commands() -> Vec<SearchItem> {
    vec![
        make_item(
            "cmd:settings".into(),
            "Windows Ayarları".into(),
            "Sistem Komutu • ms-settings".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::Settings),
            "ayarlar settings sistem",
        ),
        make_item(
            "cmd:taskmgr".into(),
            "Görev Yöneticisi".into(),
            "Sistem Komutu • taskmgr".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::TaskManager),
            "gorev yoneticisi task manager cpu ram",
        ),
        make_item(
            "cmd:lock".into(),
            "Ekranı Kilitle".into(),
            "Sistem Komutu • Oturumu kilitle".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::Lock),
            "kilitle lock ekran",
        ),
        make_item(
            "cmd:trash".into(),
            "Geri Dönüşüm Kutusunu Boşalt".into(),
            "Sistem Komutu • Çöp kutusunu temizle".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::EmptyRecycleBin),
            "cop kutusu temizle recycle bin empty trash",
        ),
        make_item(
            "cmd:sleep".into(),
            "Uyku Modu".into(),
            "Sistem Komutu • Bilgisayarı uyut".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::Sleep),
            "uyku uyut sleep",
        ),
        make_item(
            "cmd:restart".into(),
            "Yeniden Başlat".into(),
            "Sistem Komutu • Bilgisayarı yeniden başlat".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::Restart),
            "yeniden baslat restart reboot",
        ),
        make_item(
            "cmd:shutdown".into(),
            "Bilgisayarı Kapat".into(),
            "Sistem Komutu • Sistemi kapat".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::Shutdown),
            "kapat shutdown power off",
        ),
        make_item(
            "cmd:refresh".into(),
            "Uygulama Listesini Yenile".into(),
            "Chester Island • İndeksi güncelle".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::RefreshIndex),
            "yenile refresh reindex tara",
        ),
        make_item(
            "cmd:notch".into(),
            "Üst Çentiği Göster / Gizle".into(),
            "Chester Island • Dinamik çentik görünürlüğü".into(),
            ItemKind::Command,
            LaunchAction::SystemCmd(SystemCommand::ToggleNotch),
            "centik notch ada island gizle goster",
        ),
    ]
}

fn build_full_index() -> Vec<SearchItem> {
    let mut results = builtin_commands();
    let mut seen_apps: HashSet<String> = HashSet::new();

    // 1. Scan Start Menu & Desktop shortcuts first (.lnk launches fastest)
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(pd) = std::env::var_os("ProgramData") {
        dirs.push(PathBuf::from(pd).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    if let Some(ad) = std::env::var_os("APPDATA") {
        dirs.push(PathBuf::from(ad).join("Microsoft\\Windows\\Start Menu\\Programs"));
    }
    if let Some(up) = std::env::var_os("USERPROFILE") {
        dirs.push(PathBuf::from(&up).join("Desktop"));
        dirs.push(PathBuf::from(&up).join("OneDrive\\Masaüstü"));
        dirs.push(PathBuf::from(&up).join("OneDrive\\Desktop"));
    }
    if let Some(pub_dir) = std::env::var_os("PUBLIC") {
        dirs.push(PathBuf::from(pub_dir).join("Desktop"));
    }

    for dir in dirs {
        scan_shortcuts(&dir, 0, 4, &mut seen_apps, &mut results);
    }

    // 2. Enumerate Windows AppsFolder (captures all UWP / Microsoft Store / system apps)
    for (name, parsing_id) in enumerate_apps_folder() {
        let key = normalize_tr(&name);
        if key.is_empty() || seen_apps.contains(&key) {
            continue;
        }
        seen_apps.insert(key);
        results.push(make_item(
            format!("uwp:{parsing_id}"),
            name,
            "Windows Uygulaması".into(),
            ItemKind::App,
            LaunchAction::AppsFolderId(parsing_id),
            "",
        ));
    }

    // 3. Scan user files (Desktop, Downloads, Documents - shallow & fast)
    if let Some(up) = std::env::var_os("USERPROFILE") {
        let base = PathBuf::from(up);
        let file_roots = [
            (base.join("Downloads"), "İndirilenler"),
            (base.join("Documents"), "Belgeler"),
            (base.join("Desktop"), "Masaüstü"),
            (base.join("OneDrive\\Masaüstü"), "Masaüstü"),
            (base.join("OneDrive\\Belgeler"), "Belgeler"),
        ];
        let mut seen_files: HashSet<String> = HashSet::new();
        let mut file_count = 0usize;
        for (root, label) in file_roots {
            if root.exists() {
                scan_user_files(&root, label, 0, 2, &mut seen_files, &mut results, &mut file_count);
            }
        }
    }

    // Sort apps neatly
    let mut dedup: HashMap<String, usize> = HashMap::new();
    let mut final_list = Vec::with_capacity(results.len());
    for item in results {
        if !dedup.contains_key(&item.id) {
            dedup.insert(item.id.clone(), final_list.len());
            final_list.push(item);
        }
    }
    final_list
}

fn scan_shortcuts(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<SearchItem>,
) {
    if depth > max_depth || !dir.exists() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan_shortcuts(&path, depth + 1, max_depth, seen, out);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        if !matches!(ext.as_deref(), Some("lnk") | Some("url")) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower_stem = stem.to_lowercase();
        if lower_stem.contains("uninstall")
            || lower_stem.contains("kaldır")
            || lower_stem.contains("readme")
            || lower_stem.contains("help")
            || lower_stem.contains("license")
        {
            continue;
        }
        let key = normalize_tr(stem);
        if key.is_empty() || seen.contains(&key) {
            continue;
        }
        seen.insert(key);
        let full = path.to_string_lossy().to_string();
        out.push(make_item(
            format!("app:{full}"),
            stem.to_string(),
            "Uygulama".into(),
            ItemKind::App,
            LaunchAction::OpenPath(full),
            "",
        ));
    }
}

fn enumerate_apps_folder() -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let folder: Result<IShellItem, _> =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None);
        if let Ok(folder_item) = folder {
            if let Ok(enumerator) = folder_item.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) {
                let mut batch: [Option<IShellItem>; 1] = [None];
                let mut fetched = 0u32;
                while enumerator.Next(&mut batch, Some(&mut fetched)).is_ok() && fetched > 0 {
                    if let Some(item) = batch[0].take() {
                        let name = item
                            .GetDisplayName(SIGDN_NORMALDISPLAY)
                            .ok()
                            .and_then(|p| p.to_string().ok())
                            .unwrap_or_default();
                        let id = item
                            .GetDisplayName(SIGDN_PARENTRELATIVEPARSING)
                            .ok()
                            .and_then(|p| p.to_string().ok())
                            .unwrap_or_default();
                        if !name.is_empty() && !id.is_empty() {
                            out.push((name, id));
                        }
                    }
                    fetched = 0;
                }
            }
        }
        CoUninitialize();
    }
    out
}

fn scan_user_files(
    dir: &Path,
    label: &str,
    depth: usize,
    max_depth: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<SearchItem>,
    count: &mut usize,
) {
    if depth > max_depth || *count >= 350 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if *count >= 350 {
            break;
        }
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let full = path.to_string_lossy().to_string();
        if path.is_dir() {
            if depth == 0 && seen.insert(full.to_lowercase()) {
                *count += 1;
                out.push(make_item(
                    format!("dir:{full}"),
                    name.to_string(),
                    format!("Klasör • {label}"),
                    ItemKind::File,
                    LaunchAction::OpenPath(full.clone()),
                    label,
                ));
            }
            scan_user_files(&path, label, depth + 1, max_depth, seen, out, count);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        if matches!(ext.as_deref(), Some("lnk") | Some("url") | Some("ini") | Some("tmp")) {
            continue;
        }
        if seen.insert(full.to_lowercase()) {
            *count += 1;
            out.push(make_item(
                format!("file:{full}"),
                name.to_string(),
                format!("Dosya • {label}"),
                ItemKind::File,
                LaunchAction::OpenPath(full),
                label,
            ));
        }
    }
}

pub fn normalize_tr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'İ' | 'I' | 'ı' | 'i' => out.push('i'),
            'Ş' | 'ş' => out.push('s'),
            'Ğ' | 'ğ' => out.push('g'),
            'Ü' | 'ü' => out.push('u'),
            'Ö' | 'ö' => out.push('o'),
            'Ç' | 'ç' => out.push('c'),
            c => {
                for lc in c.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

fn fuzzy_score(query: &str, target: &str, initials: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    if target == query {
        return Some(1000);
    }
    if target.starts_with(query) {
        return Some(750 - (target.len() as i32 - query.len() as i32).min(120));
    }
    if let Some(pos) = target.find(query) {
        let word_boundary = pos == 0
            || target[..pos]
                .chars()
                .last()
                .map(|c| !c.is_alphanumeric())
                .unwrap_or(false);
        return Some(if word_boundary {
            620 - (pos as i32).min(80)
        } else {
            460 - (pos as i32).min(120)
        });
    }
    if query.len() >= 2 && initials.starts_with(query) {
        return Some(410);
    }

    // Subsequence match
    let mut q_chars = query.chars().peekable();
    let mut score = 260i32;
    let mut last_match: Option<usize> = None;
    for (idx, tc) in target.chars().enumerate() {
        if let Some(&qc) = q_chars.peek() {
            if tc == qc {
                if let Some(prev) = last_match {
                    let gap = (idx - prev - 1) as i32;
                    score -= gap.min(20) * 6;
                }
                last_match = Some(idx);
                q_chars.next();
            }
        } else {
            break;
        }
    }
    if q_chars.peek().is_none() {
        Some(score.max(40))
    } else {
        None
    }
}

fn looks_like_url(s: &str) -> bool {
    if s.contains(' ') || s.len() < 4 {
        return false;
    }
    if s.starts_with("http://") || s.starts_with("https://") {
        return true;
    }
    let tlds = [".com", ".net", ".org", ".io", ".dev", ".tr", ".gov", ".edu", ".app", ".ai", ".gg"];
    tlds.iter().any(|tld| {
        s.ends_with(tld)
            || s.contains(&format!("{tld}/"))
    })
}

fn url_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

// --- Lightweight Safe Math Evaluator ---

pub fn eval_math_expression(input: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() || s.len() > 80 {
        return None;
    }
    let has_op = s.contains('+')
        || s.contains('-')
        || s.contains('*')
        || s.contains('/')
        || s.contains('^')
        || s.contains('%')
        || s.contains('(')
        || s.starts_with("sqrt")
        || s.starts_with("sin")
        || s.starts_with("cos");
    if !has_op {
        return None;
    }
    let tokens = tokenize_math(s)?;
    if tokens.is_empty() {
        return None;
    }
    let mut pos = 0usize;
    let val = parse_expr(&tokens, &mut pos)?;
    if pos != tokens.len() || !val.is_finite() {
        return None;
    }
    if (val - val.round()).abs() < 1e-9 && val.abs() < 1e15 {
        Some(format!("{}", val.round() as i64))
    } else {
        let formatted = format!("{:.6}", val);
        let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
        Some(trimmed.to_string())
    }
}

#[derive(Debug, Clone)]
enum Tok {
    Num(f64),
    Plus,
    Minus,
    Mul,
    Div,
    Mod,
    Pow,
    LParen,
    RParen,
    Func(String),
}

fn tokenize_math(s: &str) -> Option<Vec<Tok>> {
    let mut tokens = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_digit() || c == '.' {
            let start = i;
            let mut dot = c == '.';
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_digit() || (!dot && chars[i] == '.')) {
                if chars[i] == '.' {
                    dot = true;
                }
                i += 1;
            }
            let num: f64 = chars[start..i].iter().collect::<String>().parse().ok()?;
            tokens.push(Tok::Num(num));
            continue;
        }
        if c.is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphabetic() {
                i += 1;
            }
            let ident: String = chars[start..i].iter().collect::<String>().to_ascii_lowercase();
            match ident.as_str() {
                "pi" => tokens.push(Tok::Num(std::f64::consts::PI)),
                "e" => tokens.push(Tok::Num(std::f64::consts::E)),
                "sqrt" | "abs" | "sin" | "cos" | "tan" | "ln" | "log" => {
                    tokens.push(Tok::Func(ident));
                }
                _ => return None,
            }
            continue;
        }
        match c {
            '+' => tokens.push(Tok::Plus),
            '-' => tokens.push(Tok::Minus),
            '*' | 'x' | '×' => tokens.push(Tok::Mul),
            '/' | '÷' => tokens.push(Tok::Div),
            '%' => tokens.push(Tok::Mod),
            '^' => tokens.push(Tok::Pow),
            '(' => tokens.push(Tok::LParen),
            ')' => tokens.push(Tok::RParen),
            _ => return None,
        }
        i += 1;
    }
    Some(tokens)
}

fn parse_expr(t: &[Tok], pos: &mut usize) -> Option<f64> {
    let mut v = parse_term(t, pos)?;
    while *pos < t.len() {
        match t[*pos] {
            Tok::Plus => {
                *pos += 1;
                v += parse_term(t, pos)?;
            }
            Tok::Minus => {
                *pos += 1;
                v -= parse_term(t, pos)?;
            }
            _ => break,
        }
    }
    Some(v)
}

fn parse_term(t: &[Tok], pos: &mut usize) -> Option<f64> {
    let mut v = parse_power(t, pos)?;
    while *pos < t.len() {
        match t[*pos] {
            Tok::Mul => {
                *pos += 1;
                v *= parse_power(t, pos)?;
            }
            Tok::Div => {
                *pos += 1;
                let rhs = parse_power(t, pos)?;
                if rhs.abs() < 1e-15 {
                    return None;
                }
                v /= rhs;
            }
            Tok::Mod => {
                *pos += 1;
                let rhs = parse_power(t, pos)?;
                if rhs.abs() < 1e-15 {
                    return None;
                }
                v %= rhs;
            }
            _ => break,
        }
    }
    Some(v)
}

fn parse_power(t: &[Tok], pos: &mut usize) -> Option<f64> {
    let base = parse_unary(t, pos)?;
    if *pos < t.len() && matches!(t[*pos], Tok::Pow) {
        *pos += 1;
        let exp = parse_power(t, pos)?;
        Some(base.powf(exp))
    } else {
        Some(base)
    }
}

fn parse_unary(t: &[Tok], pos: &mut usize) -> Option<f64> {
    if *pos >= t.len() {
        return None;
    }
    match &t[*pos] {
        Tok::Plus => {
            *pos += 1;
            parse_unary(t, pos)
        }
        Tok::Minus => {
            *pos += 1;
            Some(-parse_unary(t, pos)?)
        }
        Tok::Func(name) => {
            let fname = name.clone();
            *pos += 1;
            let arg = parse_unary(t, pos)?;
            match fname.as_str() {
                "sqrt" => Some(arg.sqrt()),
                "abs" => Some(arg.abs()),
                "sin" => Some(arg.to_radians().sin()),
                "cos" => Some(arg.to_radians().cos()),
                "tan" => Some(arg.to_radians().tan()),
                "ln" => Some(arg.ln()),
                "log" => Some(arg.log10()),
                _ => None,
            }
        }
        Tok::LParen => {
            *pos += 1;
            let val = parse_expr(t, pos)?;
            if *pos < t.len() && matches!(t[*pos], Tok::RParen) {
                *pos += 1;
                Some(val)
            } else {
                None
            }
        }
        Tok::Num(n) => {
            let val = *n;
            *pos += 1;
            Some(val)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_turkish_normalization_and_fuzzy() {
        assert_eq!(normalize_tr("Görev Yöneticisi"), "gorev yoneticisi");
        assert_eq!(normalize_tr("Çöp Kutusu İşlemi"), "cop kutusu islemi");
        assert!(fuzzy_score("gorev", &normalize_tr("Görev Yöneticisi"), "gy").is_some());
        assert!(fuzzy_score("vsc", &normalize_tr("Visual Studio Code"), "vsc").is_some());
        assert!(fuzzy_score("xyz", &normalize_tr("Spotify"), "s").is_none());
    }

    #[test]
    fn test_math_evaluator() {
        assert_eq!(eval_math_expression("250 * 1.18").as_deref(), Some("295"));
        assert_eq!(eval_math_expression("(10 + 5) * 4 / 3").as_deref(), Some("20"));
        assert_eq!(eval_math_expression("sqrt(144) + 2^3").as_deref(), Some("20"));
        assert_eq!(eval_math_expression("7zip"), None);
        assert_eq!(eval_math_expression("spotify"), None);
    }
}

