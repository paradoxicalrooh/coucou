Here is the **complete, fully rewritten Master Guide** updated to match your exact Notch tab map, clean-UI rules, real `agy --print /usage` output, and all requested features.

Save this as **`AGENT_GUIDE.md`** in `coucou/windows/` (and paste **Section 4** directly into Antigravity).

---

# Coucou Windows (`windows/`) — Master Engineering & Antigravity Guide

> **Platform Scope:** `windows/` only (Tauri 2: Rust backend + TypeScript/Web frontend)  
> **Do NOT modify:** `NotchBuddy/` (macOS) or `android/`  
> **Deferred / Out of Scope:** PC/Desktop File Search & Open in Default App  

---

## 1. High-Level Design (HLD)

### Core UX & Architecture Rule
* **Notch / Dynamic Island = Clean Results & Direct Actions Only:**
  * Every tab and pill displays live results or clean action triggers—**no settings toggles, gear submenus, or config dropdowns inside the notch tabs/pills**.
* **Dedicated Settings Pages = All Configuration:**
  * All feature/sub-feature toggles, default CLI selection, thresholds, wake-word phrase, weather location, capture output folder, and timer durations live in **Settings** (opened from the existing right-aligned Settings button) and are indexed in **Settings Search**.

### Notch Layout & System Architecture

```text
+---------------------------------------------------------------------------------------------------+
|                             [ Clean Notch / Dynamic Island (Results Only) ]                       |
|                                                                                                   |
|  Left/Main Navigation & Pills                                        Right-Aligned (Keep As Is)   |
|  ├── Home          : Agent Window | Uses of Active Agent | System Stats (CPU/RAM/Net/Disk/Bat/Up) |
|  ├── Chat          : Keep As Is (triggered manually or via Custom Wake Word)                      |
|  ├── Terminal Pill : "[Default CLI Name] [Prompt Input...]" -> Spawns Default CLI from Settings   |
|  ├── Music Pill    : [Artwork/Disk/Spectrum/String] [SMTC Controls] [Lyrics] (Wheel -> Volume)    |
|  ├── Clipboard     : History grouped by Day + Keyboard Search                                     |
|  ├── Bell (Notif.) : Live Toasts | Bluetooth + Earbud Battery | Focus Timer/Tasks/Stopwatch |     |
|  │                   Weather | Volume/Brightness | Active Camera / Mic / Location Indicators      |
|  └── Capture       : Clean Triggers -> [Screenshot (Full / Area)] [Record Video (SysAudio + Mic)] |
|                                                                      [Settings] [Volume] [Close]  |
+---------------------------------------------------------------------------------------------------+
                                   ^ Tauri Events (push)        | invoke(...) Commands
                                   |                            v
+---------------------------------------------------------------------------------------------------+
|                               Rust Core Backend (windows/src-tauri/)                              |
|                                                                                                   |
|  [ Settings Store ]     Unified config JSON + Settings Search registration                        |
|  [ Usage & Terminal ]   Antigravity `agy --print /usage` poller + AgentProfile CLI launcher       |
|  [ System Monitor ]     CPU / RAM / Net / Disk / Battery / Uptime (`sysinfo` + Win32)             |
|  [ Media & Audio ]      WinRT SMTC (Multi-App) + CoreAudio Vol + WASAPI Loopback FFT + Lyrics     |
|  [ Clipboard Watcher ]  Win32 `AddClipboardFormatListener` -> SQLite/JSON by Day                  |
|  [ Bell Services ]      BT/GATT Battery + UserNotificationListener + Privacy Registry + Weather   |
|  [ Capture Engine ]     Region Overlay + WGC Screenshot + WGC/WASAPI -> FFmpeg Screen Recorder    |
|  [ Wake-Word Worker ]   cpal WASAPI 16kHz Thread + VAD + Offline KWS/STT                          |
+---------------------------------------------------------------------------------------------------+
```

### Runtime Principles
1. **Non-blocking & Lazy Polling:** Expensive telemetry (WASAPI FFT visualizer, high-frequency system stats, privacy registry polling) runs only while the relevant tab/pill is active or expanded.
2. **Zero Console Flash:** All background CLI invocations (`agy`, `where.exe`, `ffmpeg`) use Win32 `CREATE_NO_WINDOW` (`0x08000000`) and explicit `.args([...])` (never `cmd /c`).
3. **Graceful Degradation on Windows APIs:** Missing optional tools (`agy`, `ffmpeg`) or unpackaged Windows toast limitations (`UserNotificationListener`) degrade cleanly with clear status states—never crashing the island.

---

## 2. Consistency Guide (Code & Visual Style)

> **Rule 0:** Before coding, inspect root `CLAUDE.md`, `windows/package.json`, `windows/src-tauri/Cargo.toml`, and `windows/src-tauri/src/lib.rs` (or `main.rs`) to match existing crates, state locks, and frontend patterns.

### Coding Style Consistency
* **Rust (`windows/src-tauri/`):**
  * Use `#[tauri::command]` returning `Result<T, String>` (or the repo’s existing error type).
  * Share state via Tauri `State<'_, AppState>` (`Arc<Mutex<...>>` / `tokio::sync::RwLock`).
  * Gate all Win32/WinRT code with `#[cfg(target_os = "windows")]` so `linux/` or cross-platform checks remain clean.
  * Annotate DTOs with `#[serde(rename_all = "camelCase")]`.
* **Frontend (`windows/src/`):**
  * Match existing component structure, CSS/Tailwind tokens, and IPC wrappers.
  * Keep existing **Chat** tab and **Right-aligned Controls (Settings, Volume, Close)** intact.
  * Add i18n keys to **all** locale files (English fallback strings where translations aren't provided yet) and register every new toggle/control in **Settings Search**.

### Visual Style Consistency
* **Surface & Shape:** Dark translucent glass/obsidian squircle (`1px` subtle inner border `rgba(255,255,255,0.08–0.14)`), smooth `180–240ms cubic-bezier` transitions matching Mochi and the existing notch.
* **Status Color Semantics:**
  * **Blue:** Active / listening / working / location sensor.
  * **Green:** Healthy / completed / camera active / low quota usage.
  * **Orange / Amber:** Attention / mic active / approaching quota (`70–89%` used).
  * **Red:** Critical quota (`>= 90%` used) / recording active / error.
* **Typography:** `font-variant-numeric: tabular-nums` on all percentages, speeds, timers, volume/brightness readouts, and lyrics timestamps.

---

## 3. Low-Level Design (LLD) — By Tab & Feature

### 3.1 Home Tab (`Home`)
Contains: **Agent Window** (existing) + **Uses of Active Agent** + **System Stats**.

#### A. Uses of Active Agent (`windows/src-tauri/src/usage/`)
* Shows the usage meter for the active/configured agent (reading `defaultTerminalAgent` from `Settings → Agents`, or displaying all enabled meters if configured in Settings).
* **Antigravity (`agy --print /usage`, `>= 1.1.11`) Verified Output:**
  ```text
  Quota:
  Gemini Models  Weekly Limit Remaining     80%   2026-12-09 17:58 IST
  Gemini Models  Five Hour Limit Remaining  100%  2026-12-04 02:36 IST
  ```
* **CRITICAL SEMANTIC RULE:** `agy` outputs **Limit Remaining %** (`100%` = unused, `0%` = exhausted).
  * Parser strips ANSI codes, matches:
    `^(?P<group>.+?)\s+(?P<kind>Weekly|Five\s+Hour)\s+Limit\s+Remaining\s+(?P<pct>\d{1,3})%\s+(?P<reset>.+?)\s*$`
  * Computes both `remainingPercent` (`80`) and `usedPercent = 100.0 - remainingPercent` (`20`).
  * Align display with Coucou’s Claude/Codex meters (check Phase 0) and apply depletion colors from `usedPercent` (`>=70%` orange, `>=90%` red).
  * Poll every `180s` (`10s` timeout, `CREATE_NO_WINDOW`) + unit tests with the fixture above.

#### B. System Stats (`windows/src-tauri/src/system/stats.rs`)
* **Metrics:**
  * `cpuPercent` (total CPU usage %)
  * `memoryUsedGb`, `memoryTotalGb`, `memoryPercent`
  * `netDownBps`, `netUpBps` (delta bytes/sec across active NICs)
  * `disks`: `[{ mount, name, freeGb, totalGb, usedPercent }]`
  * `battery`: `{ present, percent, isCharging, remainingMinutes }` (`GetSystemPowerStatus`)
  * `uptimeSeconds` (`GetTickCount64` / `sysinfo::System::uptime`)
* **Polling:** Background task polls every `1.5s` **only while Home is open** (slowing or pausing when collapsed/hidden), emitting `coucou://system-stats`.

---

### 3.2 Chat Tab (`Chat`) + Custom Wake Word (`Settings → Voice`)
* **Chat Tab:** **Keep completely as is.**
* **Custom Wake Word (`windows/src-tauri/src/voice/wake_word.rs`):**
  * Settings in **Settings → Voice**: `enabled`, `phrase` (custom text, e.g., `"Hey Mochi"`), `sensitivity`, `inputDeviceId`.
  * Audio thread via `cpal` (WASAPI `16 kHz` mono) + RMS/VAD energy gate (near `0%` idle CPU) + offline streaming KWS/STT (`sherpa-rs` KWS or `vosk`) matching normalized `phrase`.
  * Emits `coucou://wake-word-detected` -> opens notch into clean Voice Listening state for Chat/Command.

---

### 3.3 Terminal Pill (`Terminal`) + Agent Picker (`Settings → Agents`)
* **Notch Terminal Pill UX (Clean):**
  * Keeps the exact existing input-box layout currently used for Claude sessions, **dynamically displaying the configured Default CLI name** (e.g., `Antigravity`, `Claude Code`, `Codex`) instead of hardcoded `"Claude"`, and spawning that CLI when submitted.
* **Settings → Agents (`windows/src-tauri/src/terminal/agents.rs`):**
  * `AgentProfile` registry: `claude`, `antigravity` (`agy`), `codex`, `gemini`, `cursor`, `copilot`, `custom`.
  * `list_agent_profiles()` checks `PATH` via `where.exe` (`CREATE_NO_WINDOW`) and marks `isInstalled`.
  * Dedicated **"Default Terminal CLI"** picker + custom command/args fields in **Settings → Agents**.

---

### 3.4 Music Pill (`Music`) + Dedicated Sub-Feature Settings (`Settings → Music`)
* **Music Pill UX (Clean):**
  * Displays `[Artwork / Disk / Spectrum / String]`, track info + source app badge, `[Play/Pause / Prev / Next / Seek]`, `[Live Lyrics]`, and mouse-wheel **Scroll-to-Volume** (showing a brief numeric `Vol XX%` HUD).
* **Settings → Music (`MusicSettings`):**
  * Dedicated toggles for every feature & sub-feature:
    `enabled`, `universalSmtc` (all SMTC apps vs Spotify-only), `scrollVolumeEnabled`, `scrollVolumeStep`, `artworkStyle` (`static | disk | spectrum | string`), `liveLyricsEnabled`, `wordByWordLyricsEnabled`.
* **Backend (`windows/src-tauri/src/media/`):**
  * `smtc.rs`: Multi-app `GlobalSystemMediaTransportControlsSessionManager` (Spotify, Apple Music, VLC, Chrome/Edge/Firefox YouTube, etc.), emitting `sourceApp`, `title`, `artist`, `album`, `thumbnailBase64`, `positionMs`, `durationMs`, `lastUpdatedMs`.
  * `volume.rs`: Core Audio `IAudioEndpointVolume` `adjust_system_volume(delta_percent)`.
  * `visualizer.rs`: `disk` via CSS rotation; `spectrum` / `string` via WASAPI loopback + `rustfft` (16–24 bands at 30fps, active **only** when expanded).
  * `lyrics.rs`: Synced LRC + enhanced LRC `<mm:ss.xx>word` parser (`lrclib.net` + local cache) with frontend `requestAnimationFrame` timeline interpolation.

---

### 3.5 Clipboard Tab (`Clipboard`)
* **Clipboard Tab UX (Clean):**
  * Search input at top (auto-focused when tab opens for instant keyboard search) + entries **grouped by day** (`Today`, `Yesterday`, `Dec 01, 2026`).
  * Keyboard navigation (`Up/Down`, `Enter` to copy & optionally paste back, `Del` to remove item).
* **Backend (`windows/src-tauri/src/clipboard/history.rs`):**
  * Hidden Win32 message-only window (`HWND_MESSAGE`) calling `AddClipboardFormatListener` and listening for `WM_CLIPBOARDUPDATE`.
  * Captures text, links, and image thumbnails (hashed to deduplicate consecutive copies; respects Windows clipboard exclusion format `ExcludeClipboardContentFromMonitorProcessing`).
  * Persisted in local SQLite/JSON (`%APPDATA%/coucou/clipboard.db`); retention/clear controls in **Settings → Clipboard**.

---

### 3.6 Notifications Bell Hub (`Notifications Bell`) & Notch Banners

Contains 5 integrated modules inside the Bell panel, plus transient notch banners when appropriate:

1. **Windows Notifications (`windows/src-tauri/src/notifications/win_toast.rs`):**
   * Short auto-dismissing banner on the notch when a Windows toast arrives + scrollable list in the Bell panel.
   * **Windows Packaging Caveat:** `Windows.UI.Notifications.Management.UserNotificationListener` requires **MSIX / sparse package identity** on Windows 10/11. In unpackaged `tauri dev`, detect `AccessDenied` / missing package identity cleanly and show `"Requires packaged app permission"` status in Settings without crashing.
2. **Bluetooth Devices & Earbud Battery (`windows/src-tauri/src/devices/bluetooth.rs`):**
   * Watch connections via `Windows.Devices.Bluetooth` / `DeviceWatcher`.
   * Read battery via PnP property `DEVPKEY_Device_Battery` (`{104EA319-6EE2-4701-BD47-8DDBF425BBE5} 2`, supports AirPods/earbuds over HFP) with BLE GATT Battery Service (`0x180F`) fallback.
   * **Instant Connect Banner:** As soon as earbuds connect, emit `coucou://bluetooth-connected` to show a brief notch banner with device name + battery %; also list connected devices in Bell.
3. **Focus Timer, Task List & Stopwatch (`windows/src-tauri/src/focus/`):**
   * Pomodoro state machine (`work`, `shortBreak`, `longBreak`) + persistent task checklist + elapsed stopwatch.
   * Compact remaining-time pill when a focus timer or stopwatch is running. Work/break durations configurable in **Settings → Focus**.
4. **Weather, Volume & Brightness (`windows/src-tauri/src/environment/`):**
   * **Weather:** Periodic fetch from Open-Meteo (zero API key needed; city/lat-lon & °C/°F configured in Settings).
   * **Volume & Brightness:** Core Audio `IAudioEndpointVolume` + WMI `WmiMonitorBrightness` / `WmiMonitorBrightnessMethods` (internal displays) with DDC/CI (`Dxva2`) fallback (external monitors).
5. **Privacy / Running Sensor Indicators (`windows/src-tauri/src/privacy/sensors.rs`):**
   * Poll Registry `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{webcam,microphone,location}` (both packaged subkeys and `NonPackaged`) for entries with `LastUsedTimeStop == 0`.
   * Expose active state + app name (`cameraActive`, `micActive`, `locationActive`, `activeApps`) -> render crisp status dots + active sensor list inside Bell (and optional tiny indicator dots on the notch edge).

---

### 3.7 Capture Tab (`Capture`)
* **Capture Tab UX (Clean):**
  * Minimal action surface with 3 clean triggers: **Full Screen Screenshot**, **Area Screenshot**, and **Record Screen** (plus live recording timer + Stop button while recording).
  * Output folder, image format, FPS, and system-audio / mic toggles live in **Settings → Capture**.
* **Backend (`windows/src-tauri/src/capture/`):**
  * **Screenshots (`screenshot.rs`):** Transparent borderless overlay spanning virtual screen bounds (`SM_XVIRTUALSCREEN..SM_CYVIRTUALSCREEN`) for region selection + **Windows Graphics Capture (WGC)** / DXGI / BitBlt -> save PNG and copy to Windows clipboard.
  * **Screen Recording (`recorder.rs`):** WGC frames + WASAPI Loopback (system audio) + WASAPI Capture (mic) muxed via `ffmpeg.exe` (`CREATE_NO_WINDOW`, auto-detected on `PATH` or configured path in Settings; show clean `"FFmpeg required"` notice in Settings if absent).

---

### 3.8 Right-Aligned Controls
* **Settings, Volume, and Close:** **Keep strictly as they are.**

---

## 4. Antigravity Execution Guide (Copy-Paste Runbook)

Paste everything inside the block below directly into **Antigravity** opened inside `coucou/windows/`:

```markdown
# Antigravity Mission: Coucou Windows (`windows/`) Complete Feature Pack

Work strictly inside `windows/` of `Louis-CFM/coucou` (Tauri 2 + Rust + TypeScript).
Do NOT modify `NotchBuddy/` (macOS) or `android/`.
Do NOT implement PC File Search (out of scope).
Do NOT alter existing **Chat** tab functionality or right-aligned **Settings / Volume / Close** controls.

## Non-Negotiable Architecture & UI Rules
1. **Clean Notch & Pills = Results / Triggers Only:** No settings toggles or config dropdowns inside notch tabs/pills.
2. **All Configuration Lives in Dedicated Settings Pages:**
   - `Settings -> Agents`: Default Terminal CLI selector (`claude`, `antigravity`, `codex`, `gemini`, `cursor`, `copilot`, `custom`) + Active/Antigravity Usage meter toggle.
   - `Settings -> Music`: Master toggle + sub-feature toggles (`universalSmtc`, `scrollVolumeEnabled`, `scrollVolumeStep`, `artworkStyle`, `liveLyricsEnabled`, `wordByWordLyricsEnabled`).
   - `Settings -> Voice`: Wake Word enable toggle, custom phrase input, sensitivity, mic device selector.
   - `Settings -> Notifications / Focus / Capture / Weather / Clipboard`: Retention, durations, weather city/units, capture directory/audio sources.
3. Register all new settings in **Settings Search** and add i18n keys to all locale files (English fallback where needed).
4. Wrap all Win32/WinRT APIs in `#[cfg(target_os = "windows")]`.
5. Never use `cmd /c`; pass explicit args to `Command::new(...)` and ALWAYS set `.creation_flags(0x08000000)` (`CREATE_NO_WINDOW`) on background CLIs (`agy`, `where.exe`, `ffmpeg`).
6. Match Coucou's dark translucent squircle aesthetics, status colors (blue/green/orange/red), and `tabular-nums` on all numeric readouts.

---

## Phase 0 — Quick Recon (Max 3 Minutes, Read-Only)
Inspect only:
1. Root `CLAUDE.md`, `windows/package.json`, `windows/src-tauri/Cargo.toml`, `windows/src-tauri/src/lib.rs` (or `main.rs`).
2. Existing notch layout/tabs (`Home`, `Chat`, `Terminal`, right-aligned `Settings / Volume / Close`), `Settings -> Agents`, and Settings Search.
3. Existing Windows SMTC / Spotify media implementation.
4. Existing Claude/Codex plan usage pill (verify `% used` vs `% remaining` display convention and thresholds).

Print a concise 10-line file map, then execute Phases 1–7 sequentially.

---

## Phase 1: Terminal Pill + Default CLI Picker (`Settings -> Agents`)
1. Create `windows/src-tauri/src/terminal/agents.rs`:
   - `AgentProfile` registry (`claude`, `antigravity` -> `agy`, `codex`, `gemini`, `cursor`, `copilot`, `custom`).
   - Probe `PATH` via `where.exe` (`CREATE_NO_WINDOW`).
   - Update `notch > terminal` launcher to execute `settings.default_terminal_agent` instead of hardcoded `claude`.
2. Update the **Terminal Pill** UI so it cleanly shows the configured **Default CLI Name** alongside the existing prompt input box.
3. Add the **Default Terminal CLI** selector (with installed status badges + custom cmd/args) inside `Settings -> Agents`.

---

## Phase 2: Home Tab — Antigravity Usage Meter & System Stats
1. Create `windows/src-tauri/src/usage/antigravity.rs` for `agy --print /usage` (`>= 1.1.11`):
   Verified stdout fixture:
   ```text
   Quota:
   Gemini Models  Weekly Limit Remaining     80%   2026-12-09 17:58 IST
   Gemini Models  Five Hour Limit Remaining  100%  2026-12-04 02:36 IST
   ```
   - Strip ANSI escapes; parse `Weekly` and `Five Hour` `Limit Remaining` percentages and reset timestamps.
   - **CRITICAL:** `agy` reports **Remaining %**. Compute `used_percent = 100.0 - remaining_percent`. Match Claude/Codex pill conventions while driving color warnings from depletion (`>=70%` orange, `>=90%` red).
   - Add unit tests using the fixture above + `0%`, `100%`, and ANSI cases.
   - Poll every `180s` (`10s` timeout, `CREATE_NO_WINDOW`) when enabled.
2. Create `windows/src-tauri/src/system/stats.rs` (`sysinfo` + `GetSystemPowerStatus` + `GetTickCount64`) emitting CPU %, Memory, Net down/up speed, Disk storage, Battery, and Uptime every `1.5s` while `Home` is visible.
3. Update **Home Tab** cleanly: keep existing Agent Window, display **Uses of Active Agent** (Claude/Codex/Antigravity), and render compact **System Stats**.

---

## Phase 3: Music Pill — Universal SMTC + Scroll Volume + Visualizer + Live Lyrics
1. Expand existing Spotify SMTC code into `windows/src-tauri/src/media/`:
   - `smtc.rs`: Toggleable `universalSmtc` (Spotify, Apple Music, VLC, Chrome/Edge/Firefox YouTube, any SMTC app) + `play_pause/next/previous/seek` + `positionMs`, `durationMs`, `lastUpdatedMs`.
   - `volume.rs`: Core Audio `IAudioEndpointVolume` `adjust_system_volume(delta_percent)`. Bind mouse wheel on Music Pill when `scrollVolumeEnabled == true` with brief numeric HUD.
   - `visualizer.rs`: `static` / `disk` (CSS rotation) / `spectrum` & `string` (WASAPI loopback + `rustfft` 16–24 bands at 30fps, active ONLY when visible/expanded).
   - `lyrics.rs`: Synced LRC + enhanced LRC word-timing (`lrclib.net` + local cache) with `requestAnimationFrame` timeline interpolation.
2. Add all sub-feature toggles inside `Settings -> Music`; keep the Music Pill itself clean.

---

## Phase 4: Clipboard Tab — Daily History & Keyboard Search
1. Create `windows/src-tauri/src/clipboard/history.rs`:
   - `HWND_MESSAGE` window + `AddClipboardFormatListener` (`WM_CLIPBOARDUPDATE`) capturing text/links/image thumbnails (deduplicated, honoring Windows clipboard exclusion formats), persisted in local DB grouped by date.
2. Add **Clipboard Tab** with instant auto-focused keyboard search (`Up/Down/Enter` to copy/paste, `Del` to remove) grouped by `Today`, `Yesterday`, and date headers.

---

## Phase 5: Notifications Bell Hub & Notch Banners
Implement modular backend services under `windows/src-tauri/src/`:
1. **Bluetooth & Earbud Battery (`devices/bluetooth.rs`):** `DeviceWatcher` + `DEVPKEY_Device_Battery` + BLE GATT `0x180F`. Emit `coucou://bluetooth-connected` on connect to flash a brief earbud battery banner on the notch, and list devices in Bell.
2. **Windows Notifications (`notifications/win_toast.rs`):** `UserNotificationListener` with short notch banner + Bell list. Gracefully handle unpackaged `tauri dev` `AccessDenied` (package identity requirement) without crashing.
3. **Focus Timer, Tasks & Stopwatch (`focus/`):** Pomodoro (`work`/`break`), task checklist, and stopwatch with minimal running timer indicator.
4. **Weather, Volume & Brightness (`environment/`):** Open-Meteo weather (no API key), Core Audio volume, and WMI (`WmiMonitorBrightness`) / DDC-CI brightness controls inside Bell.
5. **Camera / Location / Mic Indicators (`privacy/sensors.rs`):** Poll `HKCU\SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\{webcam,microphone,location}` for `LastUsedTimeStop == 0` and show active sensor indicators cleanly in Bell.

---

## Phase 6: Capture Tab — Full/Area Screenshot & Screen Recording
1. Create `windows/src-tauri/src/capture/`:
   - `screenshot.rs`: Borderless virtual-screen selection overlay (`SM_XVIRTUALSCREEN..SM_CYVIRTUALSCREEN`) + WGC/DXGI capture -> save PNG & copy to clipboard.
   - `recorder.rs`: WGC video + WASAPI Loopback (system sound) + WASAPI Capture (mic) muxed via `ffmpeg` (`CREATE_NO_WINDOW`; detect cleanly and show friendly status in Settings if missing).
2. Add **Capture Tab** with clean triggers (`Full Screen`, `Area`, `Record Video`) and output/audio settings in `Settings -> Capture`.

---

## Phase 7: Custom Wake Word (`Settings -> Voice`)
1. Create `windows/src-tauri/src/voice/wake_word.rs` (`cpal` 16kHz WASAPI + RMS/VAD gate + offline KWS/STT `sherpa-rs`/`vosk`) matching configurable `wakeWord` phrase.
2. Emit `coucou://wake-word-detected` to trigger clean Voice Listening state; put all controls in `Settings -> Voice`.

---

## Verification Gate (Run After Each Phase)
1. `cd windows/src-tauri && cargo check && cargo test`
2. `cd windows && npm run build` (or project package manager build/typecheck script)
3. Launch `tauri dev` and verify:
   - Zero console flashes from `agy`, `where.exe`, or `ffmpeg`.
   - Notch tabs match the exact layout (`Home`, `Chat`, `Terminal`, `Music`, `Clipboard`, `Notifications Bell`, `Capture`, right-aligned `Settings / Volume / Close`) with zero settings clutter on the notch itself.
```