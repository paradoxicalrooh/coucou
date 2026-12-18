//! Windows Toast notifications bridge via WinRT `UserNotificationListener`.
//! Gracefully reports unpackaged `AccessDenied` / unsupported environments without panicking.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WinNotificationItem {
    pub id: u32,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub timestamp: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToastListenerStatus {
    pub available: bool,
    pub access_status: String,
    pub reason: Option<String>,
}

static ITEMS: LazyLock<Mutex<Vec<WinNotificationItem>>> = LazyLock::new(|| Mutex::new(Vec::new()));
static STATUS: LazyLock<Mutex<ToastListenerStatus>> = LazyLock::new(|| {
    Mutex::new(ToastListenerStatus {
        available: false,
        access_status: "unspecified".into(),
        reason: None,
    })
});
static BANNER_ENABLED: AtomicBool = AtomicBool::new(true);
static LAST_FETCH: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));

pub fn sync_settings(settings: &crate::settings::Settings) {
    BANNER_ENABLED.store(settings.bell.toast_banners_enabled, Ordering::Relaxed);
}

#[tauri::command]
pub async fn notification_list() -> Vec<WinNotificationItem> {
    #[cfg(target_os = "windows")]
    {
        let available = STATUS.lock().unwrap().available;
        let stale = match *LAST_FETCH.lock().unwrap() {
            Some(t) if t.elapsed() < Duration::from_secs(5) => false,
            _ => true,
        };
        if available && stale {
            let fresh = tokio::task::spawn_blocking(win_impl::fetch_toasts)
                .await
                .unwrap_or_default();
            *LAST_FETCH.lock().unwrap() = Some(Instant::now());
            *ITEMS.lock().unwrap() = fresh.clone();
            return fresh;
        }
    }
    ITEMS.lock().unwrap().clone()
}

#[tauri::command]
pub fn toast_listener_status() -> ToastListenerStatus {
    STATUS.lock().unwrap().clone()
}

pub fn start_listener(app: AppHandle) {
    #[cfg(target_os = "windows")]
    {
        tauri::async_runtime::spawn(async move {
            let (status, initial) = tokio::task::spawn_blocking(win_impl::init_and_fetch)
                .await
                .unwrap_or_else(|_| {
                    (
                        ToastListenerStatus {
                            available: false,
                            access_status: "error".into(),
                            reason: Some("Notification listener initialization failed.".into()),
                        },
                        Vec::new(),
                    )
                });
            *STATUS.lock().unwrap() = status.clone();
            *ITEMS.lock().unwrap() = initial.clone();
            *LAST_FETCH.lock().unwrap() = Some(Instant::now());

            if !status.available {
                return;
            }

            let mut known_ids: std::collections::HashSet<u32> =
                initial.iter().map(|i| i.id).collect();
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                if !BANNER_ENABLED.load(Ordering::Relaxed) {
                    continue;
                }
                let fresh = tokio::task::spawn_blocking(win_impl::fetch_toasts)
                    .await
                    .unwrap_or_default();
                *LAST_FETCH.lock().unwrap() = Some(Instant::now());
                let mut newest: Option<WinNotificationItem> = None;
                for item in &fresh {
                    if !known_ids.contains(&item.id) {
                        newest = Some(item.clone());
                    }
                }
                known_ids = fresh.iter().map(|i| i.id).collect();
                let changed = {
                    let mut guard = ITEMS.lock().unwrap();
                    if *guard != fresh {
                        *guard = fresh.clone();
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    let _ = app.emit("win-notifications-updated", &fresh);
                }
                if let Some(banner) = newest {
                    let _ = app.emit("win-notification", &banner);
                }
            }
        });
    }
    #[cfg(not(target_os = "windows"))]
    let _ = app;
}

#[cfg(target_os = "windows")]
mod win_impl {
    use super::{ToastListenerStatus, WinNotificationItem};
    use windows::UI::Notifications::Management::{
        UserNotificationListener, UserNotificationListenerAccessStatus,
    };
    use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds};

    pub fn init_and_fetch() -> (ToastListenerStatus, Vec<WinNotificationItem>) {
        let Ok(listener) = UserNotificationListener::Current() else {
            return (
                ToastListenerStatus {
                    available: false,
                    access_status: "unavailable".into(),
                    reason: Some("Windows UserNotificationListener is unavailable on this host.".into()),
                },
                Vec::new(),
            );
        };

        let access = match listener.RequestAccessAsync().and_then(|op| op.get()) {
            Ok(a) => a,
            Err(_) => {
                return (
                    ToastListenerStatus {
                        available: false,
                        access_status: "denied".into(),
                        reason: Some(
                            "Notification listener access requires a packaged MSIX identity or Notification Access permission."
                                .into(),
                        ),
                    },
                    Vec::new(),
                );
            }
        };

        match access {
            UserNotificationListenerAccessStatus::Allowed => (
                ToastListenerStatus {
                    available: true,
                    access_status: "allowed".into(),
                    reason: None,
                },
                fetch_toasts(),
            ),
            UserNotificationListenerAccessStatus::Denied => (
                ToastListenerStatus {
                    available: false,
                    access_status: "denied".into(),
                    reason: Some(
                        "Enable Notifications access for Coucou in Windows Privacy settings."
                            .into(),
                    ),
                },
                Vec::new(),
            ),
            _ => (
                ToastListenerStatus {
                    available: false,
                    access_status: "unspecified".into(),
                    reason: Some(
                        "Notification access could not be granted (unpackaged mode).".into(),
                    ),
                },
                Vec::new(),
            ),
        }
    }

    pub fn fetch_toasts() -> Vec<WinNotificationItem> {
        let Ok(listener) = UserNotificationListener::Current() else {
            return Vec::new();
        };
        let Ok(op) = listener.GetNotificationsAsync(NotificationKinds::Toast) else {
            return Vec::new();
        };
        let Ok(list) = op.get() else {
            return Vec::new();
        };

        let generic_key = KnownNotificationBindings::ToastGeneric().ok();
        let mut out = Vec::new();
        for item in &list {
            let id = item.Id().unwrap_or(0);
            let app_name = item
                .AppInfo()
                .ok()
                .and_then(|a| a.DisplayInfo().ok())
                .and_then(|d| d.DisplayName().ok())
                .map(|s| s.to_string())
                .unwrap_or_else(|| "Windows".into());

            let mut lines: Vec<String> = Vec::new();
            if let (Some(key), Ok(notif)) = (&generic_key, item.Notification()) {
                if let Ok(visual) = notif.Visual() {
                    if let Ok(binding) = visual.GetBinding(key) {
                        if let Ok(texts) = binding.GetTextElements() {
                            for te in &texts {
                                if let Ok(txt) = te.Text() {
                                    let s = txt.to_string().trim().to_string();
                                    if !s.is_empty() {
                                        lines.push(s);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let title = lines.first().cloned().unwrap_or_default();
            let body = if lines.len() > 1 {
                lines[1..].join(" ")
            } else {
                String::new()
            };

            let ts = item
                .CreationTime()
                .map(|dt| {
                    // WinRT DateTime is 100ns intervals since 1601-01-01; convert to unix secs.
                    ((dt.UniversalTime / 10_000_000) - 11_644_473_600).max(0)
                })
                .unwrap_or(0);

            if !title.is_empty() || !body.is_empty() {
                out.push(WinNotificationItem {
                    id,
                    app_name,
                    title,
                    body,
                    timestamp: ts,
                });
            }
        }
        out.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
        out.truncate(20);
        out
    }
}
