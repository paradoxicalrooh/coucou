// Clipboard history & ClipKeeper watcher (`AddClipboardFormatListener` on a
// hidden HWND_MESSAGE window on Windows, deduplicated & grouped by day).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::platform;

const MAX_TEXT_LEN: usize = 50_000;
#[allow(dead_code)]
const MAX_IMAGE_DATA_BYTES: usize = 250_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ClipboardEntry {
    pub id: String,
    pub kind: String, // "text" | "link" | "image"
    pub text: String,
    pub preview: String,
    pub image_data_url: Option<String>,
    pub content_hash: String,
    pub day_key: String, // YYYY-MM-DD local
    pub created_at: u64,
    pub kept: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct ClipboardStore {
    pub entries: Vec<ClipboardEntry>,
}

fn fnv1a_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn local_day_key() -> String {
    let t = platform::local_time();
    format!("{:04}-{:02}-{:02}", t.year, t.month, t.day)
}

fn is_link(text: &str) -> bool {
    let t = text.trim();
    !t.contains(char::is_whitespace) && (t.starts_with("https://") || t.starts_with("http://"))
}

fn make_preview(text: &str) -> String {
    let one_line: String = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if one_line.chars().count() > 140 {
        let mut cut: String = one_line.chars().take(140).collect();
        cut.push('…');
        cut
    } else {
        one_line
    }
}

impl ClipboardStore {
    pub fn record_text(
        &mut self,
        raw: &str,
        day_key: &str,
        created_at: u64,
        max_items: usize,
        retention_days: u32,
    ) -> bool {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > MAX_TEXT_LEN {
            return false;
        }
        let hash = fnv1a_hex(trimmed.as_bytes());
        let kind = if is_link(trimmed) { "link" } else { "text" }.to_string();
        let entry = ClipboardEntry {
            id: format!("clip-{created_at}-{}", &hash[..8]),
            kind,
            text: trimmed.to_string(),
            preview: make_preview(trimmed),
            image_data_url: None,
            content_hash: hash,
            day_key: day_key.to_string(),
            created_at,
            kept: false,
        };
        self.insert_dedup(entry, created_at, max_items, retention_days);
        true
    }

    #[allow(dead_code)]
    pub fn record_image(
        &mut self,
        data_url: String,
        day_key: &str,
        created_at: u64,
        max_items: usize,
        retention_days: u32,
    ) -> bool {
        if data_url.is_empty() || data_url.len() > MAX_IMAGE_DATA_BYTES {
            return false;
        }
        let hash = fnv1a_hex(data_url.as_bytes());
        let entry = ClipboardEntry {
            id: format!("img-{created_at}-{}", &hash[..8]),
            kind: "image".into(),
            text: String::new(),
            preview: "Image".into(),
            image_data_url: Some(data_url),
            content_hash: hash,
            day_key: day_key.to_string(),
            created_at,
            kept: false,
        };
        self.insert_dedup(entry, created_at, max_items, retention_days);
        true
    }

    fn insert_dedup(
        &mut self,
        mut entry: ClipboardEntry,
        now_ms: u64,
        max_items: usize,
        retention_days: u32,
    ) {
        if let Some(pos) = self.entries.iter().position(|e| e.content_hash == entry.content_hash) {
            let prev = self.entries.remove(pos);
            entry.kept = prev.kept;
            entry.id = prev.id;
        }
        self.entries.insert(0, entry);
        self.prune(now_ms, max_items, retention_days);
    }

    pub fn prune(&mut self, now_ms: u64, max_items: usize, retention_days: u32) {
        let cutoff = now_ms.saturating_sub(retention_days as u64 * 86_400_000);
        self.entries.retain(|e| e.kept || e.created_at >= cutoff);
        let mut unkept = 0usize;
        self.entries.retain(|e| {
            if e.kept {
                true
            } else {
                unkept += 1;
                unkept <= max_items.max(1)
            }
        });
    }

    pub fn filter(&self, query: Option<&str>) -> Vec<ClipboardEntry> {
        let q = query.unwrap_or("").trim().to_ascii_lowercase();
        if q.is_empty() {
            return self.entries.clone();
        }
        self.entries
            .iter()
            .filter(|e| {
                e.text.to_ascii_lowercase().contains(&q)
                    || e.preview.to_ascii_lowercase().contains(&q)
                    || e.day_key.contains(&q)
            })
            .cloned()
            .collect()
    }
}

fn store_path() -> PathBuf {
    platform::config_dir().join("clipboard.json")
}

fn load_from(path: &Path) -> ClipboardStore {
    // Privacy: never keep plaintext clipboard history on disk; wipe any legacy file.
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    ClipboardStore::default()
}

fn save_to(_path: &Path, _store: &ClipboardStore) {
    // Privacy: clipboard history stays in memory only.
}

static STORE: OnceLock<Mutex<ClipboardStore>> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static RETENTION_DAYS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(30);
static MAX_ITEMS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(200);
static WATCHER_STARTED: AtomicBool = AtomicBool::new(false);
static LAST_SELF_HASH: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn store() -> &'static Mutex<ClipboardStore> {
    STORE.get_or_init(|| Mutex::new(load_from(&store_path())))
}

fn self_hash() -> &'static Mutex<Option<String>> {
    LAST_SELF_HASH.get_or_init(|| Mutex::new(None))
}

pub fn sync_settings(settings: &crate::settings::Settings) {
    ENABLED.store(settings.clipboard.enabled, Ordering::Relaxed);
    RETENTION_DAYS.store(settings.clipboard.retention_days.max(1), Ordering::Relaxed);
    MAX_ITEMS.store(settings.clipboard.max_items.max(10), Ordering::Relaxed);
}

pub fn start_watcher(app: AppHandle) {
    if WATCHER_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    // Load store once at startup.
    let _ = store();
    #[cfg(target_os = "windows")]
    std::thread::Builder::new()
        .name("coucou-clipboard".into())
        .spawn(move || win::run_listener(app))
        .ok();
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

fn handle_clipboard_change(app: &AppHandle) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    #[cfg(target_os = "windows")]
    if win::is_excluded_clipboard() {
        return;
    }
    let Ok(mut cb) = arboard::Clipboard::new() else {
        return;
    };
    let max_items = MAX_ITEMS.load(Ordering::Relaxed);
    let retention = RETENTION_DAYS.load(Ordering::Relaxed);
    let day = local_day_key();
    let ts = now_ms();

    let changed = if let Ok(text) = cb.get_text() {
        let hash = fnv1a_hex(text.trim().as_bytes());
        let mut sh = self_hash().lock().unwrap();
        if sh.as_deref() == Some(hash.as_str()) {
            *sh = None;
            false
        } else {
            let mut st = store().lock().unwrap();
            let added = st.record_text(&text, &day, ts, max_items, retention);
            if added {
                save_to(&store_path(), &st);
            }
            added
        }
    } else {
        false
    };

    if changed {
        let _ = app.emit_to(crate::island::WINDOW_LABEL, "clipboard-updated", ());
    }
}

#[tauri::command]
pub fn clipboard_list(query: Option<String>) -> Vec<ClipboardEntry> {
    let st = store().lock().unwrap();
    st.filter(query.as_deref())
}

#[tauri::command]
pub fn clipboard_copy(id: String, paste: bool) -> bool {
    let entry = {
        let st = store().lock().unwrap();
        st.entries.iter().find(|e| e.id == id).cloned()
    };
    let Some(entry) = entry else {
        return false;
    };
    if entry.text.is_empty() {
        return false;
    }
    {
        let mut sh = self_hash().lock().unwrap();
        *sh = Some(entry.content_hash.clone());
    }
    let ok = if paste {
        matches!(
            crate::flow::paste::paste(&entry.text, cfg!(target_os = "linux")),
            crate::flow::paste::Outcome::Pasted | crate::flow::paste::Outcome::Copied
        )
    } else {
        crate::flow::paste::copy(&entry.text)
    };
    ok
}

#[tauri::command]
pub fn clipboard_toggle_keep(id: String) -> Option<ClipboardEntry> {
    let mut st = store().lock().unwrap();
    let item = st.entries.iter_mut().find(|e| e.id == id)?;
    item.kept = !item.kept;
    let updated = item.clone();
    save_to(&store_path(), &st);
    Some(updated)
}

#[tauri::command]
pub fn clipboard_delete(id: String) -> bool {
    let mut st = store().lock().unwrap();
    let before = st.entries.len();
    st.entries.retain(|e| e.id != id);
    let removed = st.entries.len() < before;
    if removed {
        save_to(&store_path(), &st);
    }
    removed
}

#[tauri::command]
pub fn clipboard_clear(include_kept: Option<bool>) -> bool {
    let mut st = store().lock().unwrap();
    if include_kept.unwrap_or(false) {
        st.entries.clear();
    } else {
        st.entries.retain(|e| e.kept);
    }
    save_to(&store_path(), &st);
    true
}

#[cfg(target_os = "windows")]
mod win {
    use super::*;
    use std::sync::OnceLock;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::DataExchange::{
        AddClipboardFormatListener, IsClipboardFormatAvailable, RegisterClipboardFormatW,
        RemoveClipboardFormatListener,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        RegisterClassW, TranslateMessage, HWND_MESSAGE, MSG, WINDOW_EX_STYLE, WINDOW_STYLE,
        WM_CLIPBOARDUPDATE, WNDCLASSW,
    };

    static APP: OnceLock<AppHandle> = OnceLock::new();

    pub fn is_excluded_clipboard() -> bool {
        unsafe {
            for name in [
                w!("ExcludeClipboardContentFromMonitorProcessing"),
                w!("org.nspasteboard.ConcealedType"),
                w!("org.nspasteboard.TransientType"),
            ] {
                let fmt = RegisterClipboardFormatW(name);
                if fmt != 0 && IsClipboardFormatAvailable(fmt).is_ok() {
                    return true;
                }
            }
            false
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_CLIPBOARDUPDATE {
            if let Some(app) = APP.get() {
                super::handle_clipboard_change(app);
            }
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub fn run_listener(app: AppHandle) {
        let _ = APP.set(app);
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).map(Into::into).unwrap_or_default();
            let class_name = w!("CoucouClipboardListener");
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wnd_proc),
                hInstance: hinst,
                lpszClassName: class_name,
                ..Default::default()
            };
            RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_name,
                PCWSTR::null(),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst),
                None,
            );
            let Ok(hwnd) = hwnd else {
                crate::log::line("clipboard: could not create message window");
                return;
            };
            let _ = AddClipboardFormatListener(hwnd);
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = RemoveClipboardFormatListener(hwnd);
            let _ = DestroyWindow(hwnd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedup_preserves_kept_and_orders_newest_first() {
        let mut st = ClipboardStore::default();
        assert!(st.record_text("https://coucou.app", "2026-12-03", 1000, 50, 30));
        assert!(st.record_text("hello world", "2026-12-04", 2000, 50, 30));
        assert_eq!(st.entries[0].kind, "text");
        assert_eq!(st.entries[1].kind, "link");
        st.entries[1].kept = true;

        // Re-copying the link moves it to top and keeps `kept = true`.
        assert!(st.record_text("https://coucou.app", "2026-12-04", 3000, 50, 30));
        assert_eq!(st.entries.len(), 2);
        assert_eq!(st.entries[0].text, "https://coucou.app");
        assert!(st.entries[0].kept);
    }

    #[test]
    fn filter_and_prune_keep_pinned_entries() {
        let mut st = ClipboardStore::default();
        assert!(st.record_text("old pinned", "2026-01-01", 1000, 50, 30));
        st.entries[0].kept = true;
        assert!(st.record_text("old unpinned", "2026-01-01", 1000, 50, 30));
        let now = 40 * 86_400_000;
        st.prune(now, 50, 30);
        assert_eq!(st.entries.len(), 1);
        assert_eq!(st.entries[0].text, "old pinned");
        assert_eq!(st.filter(Some("pinned")).len(), 1);
        assert_eq!(st.filter(Some("missing")).len(), 0);
    }
}
