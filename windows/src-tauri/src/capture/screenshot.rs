//! Windows virtual-screen DXGI/GDI screenshot capture, borderless drag-area
//! selection overlay, PNG encoding (via existing `miniz_oxide`), clipboard image
//! copy, and 30-day JSON-backed capture history.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use miniz_oxide::deflate::compress_to_vec_zlib;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State as TauriState};

use crate::platform::{self, config_dir};
use crate::settings::CaptureSettings;
use crate::Shared;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureItem {
    pub id: String,
    pub kind: String,
    pub file_name: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
    pub created_at: i64,
}

static HISTORY: LazyLock<Mutex<Vec<CaptureItem>>> = LazyLock::new(|| Mutex::new(load_history()));

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn history_file() -> PathBuf {
    config_dir().join("captures.json")
}

fn load_history() -> Vec<CaptureItem> {
    fs::read_to_string(history_file())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_history(items: &[CaptureItem]) {
    let path = history_file();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(items) {
        let _ = fs::write(path, json);
    }
}

pub fn captures_folder(cfg: &CaptureSettings) -> PathBuf {
    let custom = cfg.save_folder.trim();
    if !custom.is_empty() {
        return PathBuf::from(custom);
    }
    platform::picture_dirs()
        .into_iter()
        .find(|d| d.exists())
        .unwrap_or_else(config_dir)
        .join("Coucou Captures")
}

fn stamp_name() -> String {
    let t = platform::local_time();
    format!(
        "{:04}-{:02}-{:02} {:02}.{:02}.{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

pub fn record_capture_item(item: CaptureItem, retention_days: u32) {
    let cutoff = now_secs() - (retention_days.max(1) as i64) * 86_400;
    let mut guard = HISTORY.lock().unwrap();
    guard.retain(|it| it.created_at >= cutoff && Path::new(&it.path).exists());
    guard.insert(0, item);
    guard.truncate(120);
    save_history(&guard);
}

#[tauri::command]
pub fn capture_history_list(state: TauriState<'_, Shared>) -> Vec<CaptureItem> {
    let days = state.settings.lock().unwrap().capture.retention_days.max(1);
    let cutoff = now_secs() - (days as i64) * 86_400;
    let mut guard = HISTORY.lock().unwrap();
    let before = guard.len();
    guard.retain(|it| it.created_at >= cutoff && Path::new(&it.path).exists());
    if guard.len() != before {
        save_history(&guard);
    }
    guard.clone()
}

#[tauri::command]
pub fn capture_delete(id: String) -> Vec<CaptureItem> {
    let mut guard = HISTORY.lock().unwrap();
    if let Some(idx) = guard.iter().position(|x| x.id == id) {
        let removed = guard.remove(idx);
        let _ = fs::remove_file(&removed.path);
        save_history(&guard);
    }
    guard.clone()
}

#[tauri::command]
pub fn capture_open_file(path: String) {
    let p = Path::new(&path);
    if p.exists() {
        let _ = open::that_detached(p);
    }
}

#[tauri::command]
pub fn capture_copy_image(path: String) -> Result<(), String> {
    copy_png_to_clipboard(Path::new(&path))
}

#[tauri::command]
pub async fn capture_fullscreen(
    app: AppHandle,
    state: TauriState<'_, Shared>,
) -> Result<Option<CaptureItem>, String> {
    let cfg = state.settings.lock().unwrap().capture.clone();
    tokio::time::sleep(Duration::from_millis(120)).await;
    let item = tokio::task::spawn_blocking(move || take_capture(&cfg, None))
        .await
        .map_err(|e| e.to_string())??;
    if let Some(it) = &item {
        let _ = app.emit("capture-ready", it);
    }
    Ok(item)
}

#[tauri::command]
pub async fn capture_area(
    app: AppHandle,
    state: TauriState<'_, Shared>,
) -> Result<Option<CaptureItem>, String> {
    let cfg = state.settings.lock().unwrap().capture.clone();
    tokio::time::sleep(Duration::from_millis(120)).await;
    let rect = tokio::task::spawn_blocking(select_screen_region)
        .await
        .map_err(|e| e.to_string())?;
    let Some((x, y, w, h)) = rect else {
        return Ok(None);
    };
    tokio::time::sleep(Duration::from_millis(60)).await;
    let item = tokio::task::spawn_blocking(move || take_capture(&cfg, Some((x, y, w, h))))
        .await
        .map_err(|e| e.to_string())??;
    if let Some(it) = &item {
        let _ = app.emit("capture-ready", it);
    }
    Ok(item)
}

/// Captures the virtual desktop into memory as PNG bytes (never touches disk).
pub fn capture_screen_png_bytes() -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(target_os = "windows")]
    {
        let (rx, ry, rw, rh) = win_impl::virtual_screen_rect();
        if rw <= 1 || rh <= 1 {
            return None;
        }
        let rgba = win_impl::capture_rgba(rx, ry, rw, rh).ok()?;
        let width = rw as u32;
        let height = rh as u32;
        let png = encode_png_rgba(width, height, &rgba);
        Some((width, height, png))
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

/// Captures the virtual screen downscaled to at most `max_width` pixels wide and encodes as PNG
/// so vision LLM requests stay fast and within payload limits without extra image dependencies.
pub fn capture_screen_scaled_png_bytes(max_width: u32) -> Option<(u32, u32, Vec<u8>)> {
    #[cfg(target_os = "windows")]
    {
        let (rx, ry, rw, rh) = win_impl::virtual_screen_rect();
        if rw <= 1 || rh <= 1 {
            return None;
        }
        let rgba = win_impl::capture_rgba(rx, ry, rw, rh).ok()?;
        let sw = rw as u32;
        let sh = rh as u32;
        let (dw, dh, out) = downscale_rgba_nearest(sw, sh, &rgba, max_width.max(320));
        let png = encode_png_rgba(dw, dh, &out);
        Some((dw, dh, png))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = max_width;
        None
    }
}

/// Captures the virtual screen downscaled to at most `max_edge` pixels wide, encoded as
/// JPEG (via Windows WIC, zero extra crates), and iteratively resized if base64 exceeds
/// `max_b64_bytes` (e.g. 256 KB like DeskDive) for fast realtime Live WebSocket streaming.
pub fn capture_screen_realtime_jpeg_base64(max_edge: u32, max_b64_bytes: usize) -> Option<(&'static str, String)> {
    #[cfg(target_os = "windows")]
    {
        let (rx, ry, rw, rh) = win_impl::virtual_screen_rect();
        if rw <= 1 || rh <= 1 {
            return None;
        }
        let rgba = win_impl::capture_rgba(rx, ry, rw, rh).ok()?;
        let mut cur_w = rw as u32;
        let mut cur_h = rh as u32;
        let (nw, nh, mut buf) = downscale_rgba_nearest(cur_w, cur_h, &rgba, max_edge.max(320));
        cur_w = nw;
        cur_h = nh;
        for _ in 0..4 {
            if let Ok(jpg) = encode_jpeg_rgba(cur_w, cur_h, &buf, 0.80) {
                let b64_len = jpg.len().div_ceil(3) * 4;
                if b64_len <= max_b64_bytes || cur_w <= 480 {
                    return Some(("image/jpeg", crate::claude::base64_for(&jpg)));
                }
                let next_w = ((cur_w * 3) / 4).max(320);
                let (nw2, nh2, buf2) = downscale_rgba_nearest(cur_w, cur_h, &buf, next_w);
                cur_w = nw2;
                cur_h = nh2;
                buf = buf2;
            } else {
                break;
            }
        }
        let png = encode_png_rgba(cur_w, cur_h, &buf);
        Some(("image/png", crate::claude::base64_for(&png)))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (max_edge, max_b64_bytes);
        None
    }
}

/// Encodes an RGBA8 top-down buffer as JPEG using Windows built-in WIC (zero new crates).
#[cfg(target_os = "windows")]
pub fn encode_jpeg_rgba(width: u32, height: u32, rgba: &[u8], quality: f32) -> Result<Vec<u8>, String> {
    use windows::core::PCWSTR;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR,
        IWICImagingFactory, WICBitmapEncoderNoCache,
    };
    use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, PROPBAG2};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, StructuredStorage::GetHGlobalFromStream,
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_R4};

    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return Err("Invalid RGBA buffer for JPEG encode.".into());
    }

    // Pack RGBA8 -> 24bpp BGR (no alpha) with 4-byte aligned stride.
    let stride = ((width as usize * 3) + 3) & !3;
    let mut bgr = vec![0u8; stride * height as usize];
    for y in 0..height as usize {
        let src_row = y * width as usize * 4;
        let dst_row = y * stride;
        for x in 0..width as usize {
            let s = src_row + x * 4;
            let d = dst_row + x * 3;
            bgr[d] = rgba[s + 2];     // B
            bgr[d + 1] = rgba[s + 1]; // G
            bgr[d + 2] = rgba[s];     // R
        }
    }

    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let factory: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("WIC factory: {e}"))?;
        let stream = CreateStreamOnHGlobal(Default::default(), true)
            .map_err(|e| format!("CreateStreamOnHGlobal: {e}"))?;
        let encoder = factory
            .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())
            .map_err(|e| format!("CreateEncoder: {e}"))?;
        encoder
            .Initialize(&stream, WICBitmapEncoderNoCache)
            .map_err(|e| format!("encoder.Initialize: {e}"))?;
        let mut frame = None;
        let mut props = None;
        encoder
            .CreateNewFrame(&mut frame, &mut props)
            .map_err(|e| format!("CreateNewFrame: {e}"))?;
        let frame = frame.ok_or_else(|| "WIC returned null frame".to_string())?;
        if let Some(bag) = props.as_ref() {
            let key: Vec<u16> = "ImageQuality\0".encode_utf16().collect();
            let pb = PROPBAG2 {
                pstrName: windows::core::PWSTR(key.as_ptr() as *mut u16),
                ..Default::default()
            };
            let q = quality.clamp(0.2, 0.98);
            let var = VARIANT {
                Anonymous: VARIANT_0 {
                    Anonymous: std::mem::ManuallyDrop::new(VARIANT_0_0 {
                        vt: VT_R4,
                        wReserved1: 0,
                        wReserved2: 0,
                        wReserved3: 0,
                        Anonymous: VARIANT_0_0_0 { fltVal: q },
                    }),
                },
            };
            let _ = bag.Write(1, &pb, &var);
            let _ = PCWSTR::null();
        }
        frame
            .Initialize(props.as_ref())
            .map_err(|e| format!("frame.Initialize: {e}"))?;
        frame
            .SetSize(width, height)
            .map_err(|e| format!("frame.SetSize: {e}"))?;
        let mut pf = GUID_WICPixelFormat24bppBGR;
        frame
            .SetPixelFormat(&mut pf)
            .map_err(|e| format!("frame.SetPixelFormat: {e}"))?;
        frame
            .WritePixels(height, stride as u32, &bgr)
            .map_err(|e| format!("frame.WritePixels: {e}"))?;
        frame.Commit().map_err(|e| format!("frame.Commit: {e}"))?;
        encoder.Commit().map_err(|e| format!("encoder.Commit: {e}"))?;

        let hmem = GetHGlobalFromStream(&stream)
            .map_err(|e| format!("GetHGlobalFromStream: {e}"))?;
        let len = GlobalSize(hmem);
        let ptr = GlobalLock(hmem);
        if ptr.is_null() || len == 0 {
            return Err("Empty JPEG output stream.".into());
        }
        let slice = std::slice::from_raw_parts(ptr as *const u8, len);
        let out = slice.to_vec();
        let _ = GlobalUnlock(hmem);
        Ok(out)
    }
}

pub fn downscale_rgba_nearest(sw: u32, sh: u32, rgba: &[u8], max_width: u32) -> (u32, u32, Vec<u8>) {
    if sw <= max_width || sw == 0 || sh == 0 {
        return (sw, sh, rgba.to_vec());
    }
    let dw = max_width;
    let dh = ((sh as u64 * dw as u64) / sw as u64).max(1) as u32;
    let mut out = vec![0u8; (dw * dh * 4) as usize];
    for y in 0..dh {
        let sy = ((y as u64 * sh as u64) / dh as u64).min((sh - 1) as u64) as usize;
        for x in 0..dw {
            let sx = ((x as u64 * sw as u64) / dw as u64).min((sw - 1) as u64) as usize;
            let src_idx = (sy * sw as usize + sx) * 4;
            let dst_idx = (y as usize * dw as usize + x as usize) * 4;
            if src_idx + 4 <= rgba.len() {
                out[dst_idx..dst_idx + 4].copy_from_slice(&rgba[src_idx..src_idx + 4]);
            }
        }
    }
    (dw, dh, out)
}

fn take_capture(
    cfg: &CaptureSettings,
    region: Option<(i32, i32, i32, i32)>,
) -> Result<Option<CaptureItem>, String> {
    #[cfg(target_os = "windows")]
    {
        let (rx, ry, rw, rh) = match region {
            Some(r) => r,
            None => win_impl::virtual_screen_rect(),
        };
        if rw <= 1 || rh <= 1 {
            return Ok(None);
        }
        let rgba = win_impl::capture_rgba(rx, ry, rw, rh)?;
        let width = rw as u32;
        let height = rh as u32;
        let png = encode_png_rgba(width, height, &rgba);

        let dir = captures_folder(cfg);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let file_name = format!("Capture {}.png", stamp_name());
        let file_path = dir.join(&file_name);
        fs::write(&file_path, &png).map_err(|e| e.to_string())?;

        if cfg.copy_to_clipboard {
            let _ = copy_rgba_to_clipboard(width as usize, height as usize, &rgba);
        }

        let created_at = now_secs();
        let item = CaptureItem {
            id: format!("cap-{created_at}-{width}x{height}"),
            kind: "screenshot".into(),
            file_name,
            path: file_path.to_string_lossy().to_string(),
            width,
            height,
            size_bytes: png.len() as u64,
            created_at,
        };
        record_capture_item(item.clone(), cfg.retention_days);
        Ok(Some(item))
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (cfg, region);
        Err("Screen capture is currently implemented on Windows.".into())
    }
}

fn select_screen_region() -> Option<(i32, i32, i32, i32)> {
    #[cfg(target_os = "windows")]
    {
        win_impl::select_region()
    }
    #[cfg(not(target_os = "windows"))]
    {
        None
    }
}

fn copy_rgba_to_clipboard(w: usize, h: usize, rgba: &[u8]) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        win_impl::copy_rgba_cf_dib(w, h, rgba)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (w, h, rgba);
        Err("Clipboard image copy is currently implemented on Windows.".into())
    }
}

fn copy_png_to_clipboard(path: &Path) -> Result<(), String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    let (w, h, rgba) = decode_simple_png_or_err(&data)?;
    copy_rgba_to_clipboard(w as usize, h as usize, &rgba)
}

/// Minimal PNG decoder for uncompressed/zlib truecolor RGBA PNGs written by `encode_png_rgba`.
fn decode_simple_png_or_err(data: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    if data.len() < 33 || &data[0..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("Invalid PNG file".into());
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut idat = Vec::new();
    while pos + 12 <= data.len() {
        let len = u32::from_be_bytes(data[pos..pos + 4].try_into().unwrap()) as usize;
        let typ = &data[pos + 4..pos + 8];
        let body_start = pos + 8;
        let body_end = body_start.saturating_add(len);
        if body_end + 4 > data.len() {
            break;
        }
        let body = &data[body_start..body_end];
        if typ == b"IHDR" && body.len() >= 8 {
            width = u32::from_be_bytes(body[0..4].try_into().unwrap());
            height = u32::from_be_bytes(body[4..8].try_into().unwrap());
        } else if typ == b"IDAT" {
            idat.extend_from_slice(body);
        } else if typ == b"IEND" {
            break;
        }
        pos = body_end + 4;
    }
    let raw = miniz_oxide::inflate::decompress_to_vec_zlib(&idat).map_err(|e| format!("{e:?}"))?;
    let stride = (width as usize) * 4;
    let mut rgba = Vec::with_capacity(stride * (height as usize));
    for y in 0..(height as usize) {
        let row_start = y * (stride + 1);
        if row_start + 1 + stride > raw.len() {
            return Err("Corrupt PNG scanline".into());
        }
        rgba.extend_from_slice(&raw[row_start + 1..row_start + 1 + stride]);
    }
    Ok((width, height, rgba))
}

/// Pure-Rust RGBA -> PNG encoder using the already-linked `miniz_oxide` crate.
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let stride = (width as usize) * 4;
    let mut scanlines = Vec::with_capacity((stride + 1) * (height as usize));
    for y in 0..(height as usize) {
        scanlines.push(0u8); // filter type 0 (None)
        let start = y * stride;
        scanlines.extend_from_slice(&rgba[start..start + stride]);
    }
    let compressed = compress_to_vec_zlib(&scanlines, 6);

    let mut out = Vec::with_capacity(compressed.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    push_png_chunk(&mut out, b"IHDR", &ihdr);
    push_png_chunk(&mut out, b"IDAT", &compressed);
    push_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(body);
    let mut crc = crc32_update(0xFFFF_FFFF, tag);
    crc = crc32_update(crc, body) ^ 0xFFFF_FFFF;
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    crc
}

/// Pure small helper using std Open fallback without external crate.
mod open {
    use std::path::Path;
    use std::process::Command;

    pub fn that_detached(path: &Path) -> std::io::Result<()> {
        #[cfg(target_os = "windows")]
        {
            let mut cmd = Command::new("explorer.exe");
            crate::platform::no_console(&mut cmd);
            cmd.arg(path);
            let _ = cmd.spawn()?;
            Ok(())
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = Command::new("xdg-open").arg(path).spawn()?;
            Ok(())
        }
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use windows::core::w;
    use windows::Win32::Foundation::{
        COLORREF, GlobalFree, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreatePen, CreateSolidBrush,
        DeleteDC, DeleteObject, EndPaint, FillRect, GetDC, GetDIBits, InvalidateRect, Rectangle,
        ReleaseDC, SelectObject, SetBkMode, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
        DIB_RGB_COLORS, PAINTSTRUCT, PS_DASH, SRCCOPY, TRANSPARENT,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture, VK_ESCAPE};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
        GetSystemMetrics, LoadCursorW, PostQuitMessage, RegisterClassW, SetForegroundWindow,
        SetLayeredWindowAttributes, ShowWindow, TranslateMessage, UnregisterClassW, CS_HREDRAW,
        CS_VREDRAW, IDC_CROSS, LWA_ALPHA, MSG, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN,
        WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
    };

    pub fn copy_rgba_cf_dib(w: usize, h: usize, rgba: &[u8]) -> Result<(), String> {
        if w == 0 || h == 0 || rgba.len() < w * h * 4 {
            return Err("Invalid image buffer".into());
        }
        const CF_DIB: u32 = 8;
        let header_size = std::mem::size_of::<BITMAPINFOHEADER>();
        let pixel_bytes = w * h * 4;
        let total = header_size + pixel_bytes;

        unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, total).map_err(|e| e.to_string())?;
            let ptr = GlobalLock(hmem) as *mut u8;
            if ptr.is_null() {
                let _ = GlobalFree(Some(hmem));
                return Err("GlobalLock failed".into());
            }
            let bmi = BITMAPINFOHEADER {
                biSize: header_size as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down BGRA
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: pixel_bytes as u32,
                ..Default::default()
            };
            std::ptr::copy_nonoverlapping(&bmi as *const BITMAPINFOHEADER as *const u8, ptr, header_size);
            let dst = std::slice::from_raw_parts_mut(ptr.add(header_size), pixel_bytes);
            for (s, d) in rgba.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = s[3];
            }
            let _ = GlobalUnlock(hmem);

            if OpenClipboard(None).is_err() {
                let _ = GlobalFree(Some(hmem));
                return Err("OpenClipboard failed".into());
            }
            let _ = EmptyClipboard();
            let res = SetClipboardData(CF_DIB, Some(windows::Win32::Foundation::HANDLE(hmem.0)));
            let _ = CloseClipboard();
            if res.is_err() {
                let _ = GlobalFree(Some(hmem));
                return Err("SetClipboardData(CF_DIB) failed".into());
            }
        }
        Ok(())
    }

    pub fn virtual_screen_rect() -> (i32, i32, i32, i32) {
        unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        }
    }

    pub fn capture_rgba(x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>, String> {
        unsafe {
            let hdc_screen = GetDC(None);
            if hdc_screen.is_invalid() {
                return Err("GetDC failed".into());
            }
            let hdc_mem = CreateCompatibleDC(Some(hdc_screen));
            let hbm = CreateCompatibleBitmap(hdc_screen, w, h);
            if hdc_mem.is_invalid() || hbm.is_invalid() {
                let _ = ReleaseDC(None, hdc_screen);
                return Err("Bitmap creation failed".into());
            }
            let old = SelectObject(hdc_mem, hbm.into());
            let ok = BitBlt(hdc_mem, 0, 0, w, h, Some(hdc_screen), x, y, SRCCOPY | CAPTUREBLT);

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
            if ok.is_ok() {
                let _ = GetDIBits(
                    hdc_mem,
                    hbm,
                    0,
                    h as u32,
                    Some(buf.as_mut_ptr() as *mut _),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
            }
            SelectObject(hdc_mem, old);
            let _ = DeleteObject(hbm.into());
            let _ = DeleteDC(hdc_mem);
            let _ = ReleaseDC(None, hdc_screen);

            ok.map_err(|e| format!("BitBlt failed: {e}"))?;
            // Convert BGRA -> RGBA and force alpha 255
            for px in buf.chunks_exact_mut(4) {
                px.swap(0, 2);
                px[3] = 255;
            }
            Ok(buf)
        }
    }

    #[derive(Default)]
    struct SelState {
        dragging: bool,
        start: POINT,
        end: POINT,
        result: Option<(i32, i32, i32, i32)>,
        vx: i32,
        vy: i32,
    }

    static SEL: Mutex<SelState> = Mutex::new(SelState {
        dragging: false,
        start: POINT { x: 0, y: 0 },
        end: POINT { x: 0, y: 0 },
        result: None,
        vx: 0,
        vy: 0,
    });
    static CANCELLED: AtomicBool = AtomicBool::new(false);

    pub fn select_region() -> Option<(i32, i32, i32, i32)> {
        let (vx, vy, vw, vh) = virtual_screen_rect();
        if vw <= 0 || vh <= 0 {
            return None;
        }
        {
            let mut g = SEL.lock().unwrap();
            *g = SelState { vx, vy, ..Default::default() };
        }
        CANCELLED.store(false, Ordering::SeqCst);

        unsafe {
            let class_name = w!("CoucouCaptureOverlay");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                hCursor: LoadCursorW(None, IDC_CROSS).unwrap_or_default(),
                lpszClassName: class_name,
                ..Default::default()
            };
            let _ = RegisterClassW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
                class_name,
                w!(""),
                WS_POPUP,
                vx,
                vy,
                vw,
                vh,
                None,
                None,
                Some(HINSTANCE::default()),
                None,
            )
            .ok()?;

            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 140, LWA_ALPHA);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnregisterClassW(class_name, None);
        }

        if CANCELLED.load(Ordering::SeqCst) {
            return None;
        }
        SEL.lock().unwrap().result
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let x = (lparam.0 & 0xFFFF) as i16 as i32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
        match msg {
            WM_LBUTTONDOWN => {
                let mut g = SEL.lock().unwrap();
                g.dragging = true;
                g.start = POINT { x, y };
                g.end = POINT { x, y };
                let _ = SetCapture(hwnd);
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let repaint = {
                    let mut g = SEL.lock().unwrap();
                    if g.dragging {
                        g.end = POINT { x, y };
                        true
                    } else {
                        false
                    }
                };
                if repaint {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                let mut g = SEL.lock().unwrap();
                g.dragging = false;
                g.end = POINT { x, y };
                let rx = g.start.x.min(g.end.x) + g.vx;
                let ry = g.start.y.min(g.end.y) + g.vy;
                let rw = (g.start.x - g.end.x).abs();
                let rh = (g.start.y - g.end.y).abs();
                if rw >= 8 && rh >= 8 {
                    g.result = Some((rx, ry, rw, rh));
                }
                drop(g);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                CANCELLED.store(true, Ordering::SeqCst);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_KEYDOWN if wparam.0 as u16 == VK_ESCAPE.0 => {
                CANCELLED.store(true, Ordering::SeqCst);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let bg = CreateSolidBrush(COLORREF(0x0010_0C08));
                FillRect(hdc, &ps.rcPaint, bg);
                let _ = DeleteObject(bg.into());

                let (dragging, start, end) = {
                    let g = SEL.lock().unwrap();
                    (g.dragging, g.start, g.end)
                };
                if dragging {
                    let pen = CreatePen(PS_DASH, 2, COLORREF(0x00F8_BD38));
                    let fill = CreateSolidBrush(COLORREF(0x0040_3020));
                    let old_pen = SelectObject(hdc, pen.into());
                    let old_brush = SelectObject(hdc, fill.into());
                    let _ = SetBkMode(hdc, TRANSPARENT);
                    let _ = Rectangle(
                        hdc,
                        start.x.min(end.x),
                        start.y.min(end.y),
                        start.x.max(end.x),
                        start.y.max(end.y),
                    );
                    SelectObject(hdc, old_pen);
                    SelectObject(hdc, old_brush);
                    let _ = DeleteObject(pen.into());
                    let _ = DeleteObject(fill.into());
                }
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_valid_rgba_png() {
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255,
            0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let png = encode_png_rgba(2, 2, &rgba);
        assert_eq!(&png[0..8], b"\x89PNG\r\n\x1a\n");
        let (w, h, decoded) = decode_simple_png_or_err(&png).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(decoded, rgba);
    }
}
