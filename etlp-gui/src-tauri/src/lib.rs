//! Tauri application entry point for etlp GUI.

pub mod backup;
pub mod commands;
pub mod config_patch;
pub mod elevated_fs;

use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{
    LogicalSize, Manager, PhysicalPosition, PhysicalSize, WindowEvent,
};
use tauri_plugin_autostart::MacosLauncher;

use commands::GuiState;

const MAIN_WINDOW_LABEL: &str = "main";
const WINDOW_TITLE: &str = "Genshin";
const DEFAULT_WINDOW_WIDTH: f64 = 1120.0;
const DEFAULT_WINDOW_HEIGHT: f64 = 700.0;
const MIN_WINDOW_WIDTH: f64 = 900.0;
const MIN_WINDOW_HEIGHT: f64 = 650.0;
const WINDOW_DESTROY_DELAY_SECS: u64 = 60;
const UPDATE_DEFER_POLL_SECS: u64 = 15;
pub const CUSTOM_APP_ICON_FILE: &str = "custom-app-icon.png";
pub const TRAY_ICON_ID: &str = "main";
const WINDOW_STATE_FILE: &str = "window-state.json";
pub const SERVER_STATE_FILE: &str = "server-state.json";

#[derive(Debug, serde::Deserialize, serde::Serialize)]
struct ServerState {
    running: bool,
}

#[derive(Debug, serde::Deserialize, serde::Serialize)]
struct WindowState {
    width: u32,
    height: u32,
    x: Option<i32>,
    y: Option<i32>,
}

// ── Language helpers ──────────────────────────────────────────────────────────

/// Detects whether the system UI language is Chinese using platform-native
/// APIs (via sys-locale). Falls back to LANG/LC_ALL/LANGUAGE env vars for
/// environments where the native API is unavailable.
pub fn sys_is_chinese() -> bool {
    // sys-locale uses NSLocale on macOS, GetUserDefaultLocaleName on Windows,
    // and setlocale() on Linux — all more reliable than env vars for GUI apps.
    let native = sys_locale::get_locale()
        .or_else(|| sys_locale::get_locales().next())
        .unwrap_or_default()
        .to_lowercase();
    if !native.is_empty() {
        return native.starts_with("zh");
    }
    // Fallback: check common locale env vars.
    for key in ["LANG", "LANGUAGE", "LC_ALL", "LC_MESSAGES"] {
        let val = std::env::var(key).unwrap_or_default().to_lowercase();
        if val.starts_with("zh") {
            return true;
        }
    }
    false
}

struct TrayLabels {
    tooltip: &'static str,
    show: &'static str,
    reload: &'static str,
    about: &'static str,
    quit: &'static str,
}

impl TrayLabels {
    fn detect() -> Self {
        if sys_is_chinese() {
            Self {
                tooltip: "原神",
                show: "显示主窗口",
                reload: "重载配置",
                about: "关于",
                quit: "退出",
            }
        } else {
            Self {
                tooltip: "Genshin",
                show: "Show Window",
                reload: "Reload Config",
                about: "About",
                quit: "Quit",
            }
        }
    }
}

// ── PATH augmentation (macOS) ─────────────────────────────────────────────────

#[cfg(target_os = "macos")]
fn augment_path() {
    const EXTRA: &[&str] = &[
        "/opt/homebrew/bin",
        "/opt/homebrew/sbin",
        "/usr/local/bin",
        "/usr/local/sbin",
    ];
    let current = std::env::var("PATH").unwrap_or_default();
    let mut parts: Vec<&str> = current.split(':').collect();
    for &p in EXTRA.iter().rev() {
        if !parts.contains(&p) {
            parts.insert(0, p);
        }
    }
    // SAFETY: called before any threads spawn.
    unsafe { std::env::set_var("PATH", parts.join(":")) };
}

#[cfg(not(target_os = "macos"))]
fn augment_path() {}

// ── Tray icon decoding ────────────────────────────────────────────────────────

/// The tray icon asset and whether it should render as a monochrome template.
///
/// macOS renders the black glyph as a template image for light/dark adaptation.
/// Linux uses the pre-rendered light emblem for dark panels. Windows uses the
/// full-colour squircle-rounded app icon for high visibility across both light
/// and dark taskbars and within the overflow drawer.
pub(crate) fn tray_icon_asset() -> (&'static [u8], bool) {
    #[cfg(target_os = "macos")]
    {
        (include_bytes!("../icons/tray-icon.png"), true)
    }
    #[cfg(target_os = "linux")]
    {
        (include_bytes!("../icons/tray-icon-linux.png"), false)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        (include_bytes!("../icons/tray-icon-windows.png"), false)
    }
}

/// Decode the bundled tray PNG into `(rgba_bytes, width, height)`.
///
/// Returns an error instead of panicking so a corrupt/unsupported asset only
/// costs the custom tray icon rather than the whole process.
pub fn decode_png_icon(
    bytes: &[u8],
) -> Result<(Vec<u8>, u32, u32), Box<dyn std::error::Error>> {
    use image::ImageDecoder as _;
    let cursor = std::io::Cursor::new(bytes);
    let decoder = image::codecs::png::PngDecoder::new(cursor)?;
    let (w, h) = decoder.dimensions();
    let mut buf = vec![0u8; usize::try_from(decoder.total_bytes())?];
    decoder.read_image(&mut buf)?;
    Ok((buf, w, h))
}

fn decode_tray_icon(
    bytes: &[u8],
) -> Result<(Vec<u8>, u32, u32), Box<dyn std::error::Error>> {
    decode_png_icon(bytes)
}

// ── Tray menu builder ─────────────────────────────────────────────────────────

fn build_tray_menu(
    app: &impl tauri::Manager<tauri::Wry>,
    labels: &TrayLabels,
) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let about = MenuItemBuilder::with_id("about", labels.about).build(app)?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let show = MenuItemBuilder::with_id("show", labels.show).build(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let reload =
        MenuItemBuilder::with_id("reload", labels.reload).build(app)?;
    let sep3 = PredefinedMenuItem::separator(app)?;
    let quit = MenuItemBuilder::with_id("quit", labels.quit).build(app)?;

    MenuBuilder::new(app)
        .items(&[&about, &sep1, &show, &sep2, &reload, &sep3, &quit])
        .build()
}

/// On Windows portable builds, lazily ensure `HKCU\Software\Classes\AppUserModelId\{identifier}`
/// exists with `DisplayName` and optional `IconUri` once per process before the
/// first desktop notification is sent. `notify()` skips this helper when
/// `sync_notify_mode` is `off`, so `off` mode performs zero registry operations.
#[cfg(target_os = "windows")]
fn ensure_portable_aumid(app: &tauri::AppHandle) {
    static INIT: std::sync::Once = std::sync::Once::new();
    if !etlp_server::platform::is_portable() {
        return;
    }
    INIT.call_once(|| {
        const EMBEDDED_APP_ICON: &[u8] =
            include_bytes!("../../public/app-icon.png");
        let cfg = app.config();
        let identifier = cfg.identifier.as_str();
        let display_name = cfg.product_name.as_deref().unwrap_or("etlp");
        let icon_uri = etlp_server::platform::data_dir().and_then(|dir| {
            let path = dir.join("app_icon.png");
            if !path.exists()
                && let Err(e) = std::fs::create_dir_all(&dir)
                    .and_then(|()| std::fs::write(&path, EMBEDDED_APP_ICON))
            {
                tracing::warn!(
                    "failed to materialize portable notification icon at {}: {e}",
                    path.display()
                );
                return None;
            }
            Some(path.to_string_lossy().into_owned())
        });
        if let Err(e) =
            register_hkcu_aumid(identifier, display_name, icon_uri.as_deref())
        {
            tracing::warn!("portable AUMID registration failed: {e}");
        }
    });
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn register_hkcu_aumid(
    identifier: &str,
    display_name: &str,
    icon_uri: Option<&str>,
) -> Result<(), String> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE,
        REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegQueryValueExW,
        RegSetValueExW,
    };
    use windows::core::PCWSTR;

    struct RegKeyGuard(HKEY);
    impl Drop for RegKeyGuard {
        fn drop(&mut self) {
            // SAFETY: handle was created by RegCreateKeyExW and is owned here.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn to_wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn read_reg_sz(hkey: HKEY, name: &str) -> Option<String> {
        let wide_name = to_wide_nul(name);
        let mut val_type = REG_VALUE_TYPE::default();
        let mut byte_len: u32 = 0;
        // SAFETY: querying required buffer size for a string registry value.
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wide_name.as_ptr()),
                None,
                Some(&mut val_type),
                None,
                Some(&mut byte_len),
            )
        };
        if status.is_err() || val_type != REG_SZ || byte_len == 0 {
            return None;
        }
        let u16_len = (byte_len as usize).div_ceil(2);
        let mut buf: Vec<u16> = vec![0; u16_len];
        let mut actual_bytes = byte_len;
        // SAFETY: buffer is sized to hold `actual_bytes` bytes.
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                PCWSTR(wide_name.as_ptr()),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr().cast::<u8>()),
                Some(&mut actual_bytes),
            )
        };
        if status.is_err() {
            return None;
        }
        let len = (actual_bytes as usize / 2).min(buf.len());
        let trimmed = buf
            .get(..len)
            .map(|s| {
                let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
                s.get(..end).unwrap_or(s)
            })
            .unwrap_or(&[]);
        Some(String::from_utf16_lossy(trimmed))
    }

    fn write_reg_sz(hkey: HKEY, name: &str, value: &str) -> Result<(), String> {
        let wide_name = to_wide_nul(name);
        let wide_val = to_wide_nul(value);
        let byte_slice = unsafe {
            std::slice::from_raw_parts(
                wide_val.as_ptr().cast::<u8>(),
                wide_val.len() * std::mem::size_of::<u16>(),
            )
        };
        // SAFETY: wide_name and byte_slice are valid null-terminated UTF-16.
        let status = unsafe {
            RegSetValueExW(
                hkey,
                PCWSTR(wide_name.as_ptr()),
                None,
                REG_SZ,
                Some(byte_slice),
            )
        };
        if status.is_ok() {
            Ok(())
        } else {
            Err(format!("RegSetValueExW({name}) failed: {status:?}"))
        }
    }

    let subkey = to_wide_nul(&format!(
        "Software\\Classes\\AppUserModelId\\{identifier}"
    ));
    let mut hkey = HKEY::default();
    // SAFETY: creating/opening HKCU AppUserModelId key (no elevation required).
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey.as_ptr()),
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_READ | KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.is_err() {
        return Err(format!("RegCreateKeyExW failed: {status:?}"));
    }
    let guard = RegKeyGuard(hkey);

    if read_reg_sz(guard.0, "DisplayName").as_deref() != Some(display_name) {
        write_reg_sz(guard.0, "DisplayName", display_name)?;
    }
    if let Some(icon) = icon_uri
        && read_reg_sz(guard.0, "IconUri").as_deref() != Some(icon)
    {
        write_reg_sz(guard.0, "IconUri", icon)?;
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn ensure_portable_aumid(_app: &tauri::AppHandle) {}

/// Read the active sync notification mode from the running server config,
/// falling back to the config file on disk or the default (`failure_only`).
fn current_sync_notify_mode(
    app: &tauri::AppHandle,
) -> etlp_config::SyncNotifyMode {
    let state = app.state::<GuiState>();
    let running_cfg = state
        .app_state
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref().cloned());
    if let Some(app_state) = running_cfg
        && let Ok(cfg) = app_state.config.read()
    {
        return cfg.gui.sync_notify_mode;
    }
    etlp_server::platform::config_dir()
        .and_then(|d| etlp_config::Config::load_from_dir(&d).ok())
        .map(|c| c.gui.sync_notify_mode)
        .unwrap_or_default()
}

/// Maximum number of active WinRT toast handles retained in memory so clicks
/// in Windows Notification Center remain responsive without unbounded growth.
#[cfg(target_os = "windows")]
const MAX_ACTIVE_TOASTS: usize = 10;

#[cfg(target_os = "windows")]
struct MtaUsageGuard;

#[cfg(target_os = "windows")]
fn ensure_mta_alive() {
    use std::sync::OnceLock;
    use windows::Win32::System::Com::CoIncrementMTAUsage;

    static MTA_KEEPALIVE: OnceLock<MtaUsageGuard> = OnceLock::new();
    let _ = MTA_KEEPALIVE.get_or_init(|| {
        // SAFETY: Process-lifetime MTA keepalive so WinRT toast callbacks
        // continue firing after `spawn_blocking` workers return.
        let _ = unsafe { CoIncrementMTAUsage() };
        MtaUsageGuard
    });
}

#[cfg(target_os = "windows")]
struct RoInitGuard(bool);

#[cfg(target_os = "windows")]
impl RoInitGuard {
    fn init_mta() -> Result<Self, windows::core::Error> {
        use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
        use windows::Win32::System::WinRT::{
            RO_INIT_MULTITHREADED, RoInitialize,
        };

        // SAFETY: Initializes WinRT on the current thread; `Ok(())` covers
        // both `S_OK` and `S_FALSE`, each requiring a matching `RoUninitialize`.
        match unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            Ok(()) => Ok(Self(true)),
            Err(err) if err.code() == RPC_E_CHANGED_MODE => Ok(Self(false)),
            Err(err) => Err(err),
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for RoInitGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Balances the `RoInitialize` call on this thread; the
            // process MTA stays alive via `ensure_mta_alive()`.
            unsafe {
                windows::Win32::System::WinRT::RoUninitialize();
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn active_toasts() -> &'static std::sync::Mutex<
    std::collections::VecDeque<(
        u64,
        windows::UI::Notifications::ToastNotification,
    )>,
> {
    static STORE: std::sync::OnceLock<
        std::sync::Mutex<
            std::collections::VecDeque<(
                u64,
                windows::UI::Notifications::ToastNotification,
            )>,
        >,
    > = std::sync::OnceLock::new();
    STORE.get_or_init(|| {
        std::sync::Mutex::new(std::collections::VecDeque::new())
    })
}

#[cfg(target_os = "windows")]
fn next_toast_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[cfg(target_os = "windows")]
fn store_active_toast(
    id: u64,
    toast: windows::UI::Notifications::ToastNotification,
) {
    let mut evicted = Vec::new();
    if let Ok(mut guard) = active_toasts().lock() {
        while guard.len() >= MAX_ACTIVE_TOASTS {
            if let Some(old) = guard.pop_front() {
                evicted.push(old);
            }
        }
        guard.push_back((id, toast));
    }
    // Release COM objects outside the mutex so any synchronous teardown
    // callback cannot re-enter the non-reentrant lock.
    drop(evicted);
}

#[cfg(target_os = "windows")]
fn remove_active_toast(
    id: u64,
) -> Vec<windows::UI::Notifications::ToastNotification> {
    let mut removed = Vec::new();
    if let Ok(mut guard) = active_toasts().lock() {
        while let Some(pos) =
            guard.iter().position(|(entry_id, _)| *entry_id == id)
        {
            if let Some((_, toast)) = guard.remove(pos) {
                removed.push(toast);
            }
        }
    }
    removed
}

#[cfg(target_os = "windows")]
fn escape_toast_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            // Strip XML 1.0 illegal control characters while preserving tabs/newlines.
            c if c < '\u{20}' && c != '\t' && c != '\n' && c != '\r' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn send_windows_clickable_toast(
    app: &tauri::AppHandle,
    title: &str,
    body: &str,
) -> windows::core::Result<()> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{
        ToastDismissalReason, ToastDismissedEventArgs, ToastFailedEventArgs,
        ToastNotification, ToastNotificationManager,
    };
    use windows::core::{HSTRING, IInspectable};

    ensure_mta_alive();
    let _ro_guard = RoInitGuard::init_mta()?;

    let xml = format!(
        "<toast><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text></binding></visual></toast>",
        escape_toast_xml(title),
        escape_toast_xml(body),
    );
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;

    let toast = ToastNotification::CreateToastNotification(&doc)?;
    let toast_id = next_toast_id();

    let app_for_activate = app.clone();
    let activate_handler =
        TypedEventHandler::<ToastNotification, IInspectable>::new(
            move |_, _| {
                // Keep the toast alive until the handler returns; COM release
                // also happens outside the mutex.
                let _keep = remove_active_toast(toast_id);
                let app_on_main = app_for_activate.clone();
                let _ = app_for_activate.run_on_main_thread(move || {
                    show_overview_page(&app_on_main);
                });
                Ok(())
            },
        );
    toast.Activated(&activate_handler)?;

    let dismiss_handler = TypedEventHandler::<
        ToastNotification,
        ToastDismissedEventArgs,
    >::new(move |_, args| {
        let should_remove = args
            .as_ref()
            .and_then(|a| a.Reason().ok())
            .is_some_and(|reason| {
                reason == ToastDismissalReason::UserCanceled
                    || reason == ToastDismissalReason::ApplicationHidden
            });
        let _keep = should_remove.then(|| remove_active_toast(toast_id));
        Ok(())
    });
    toast.Dismissed(&dismiss_handler)?;

    let fail_handler = TypedEventHandler::<
        ToastNotification,
        ToastFailedEventArgs,
    >::new(move |_, _| {
        let _keep = remove_active_toast(toast_id);
        Ok(())
    });
    toast.Failed(&fail_handler)?;

    let aumid = HSTRING::from(app.config().identifier.as_str());
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&aumid)?;

    // Store before `Show` so immediate callbacks can cleanly find/remove it.
    store_active_toast(toast_id, toast.clone());
    if let Err(err) = notifier.Show(&toast) {
        drop(remove_active_toast(toast_id));
        return Err(err);
    }
    Ok(())
}

/// Show a best-effort system notification using an already-read mode, so the
/// AUMID-registration decision and the sync-body formatting observe the same
/// mode snapshot. Failures are ignored so notification problems never affect
/// the app.
fn notify_with_mode(
    app: &tauri::AppHandle,
    title: &str,
    body: &str,
    mode: etlp_config::SyncNotifyMode,
) {
    if mode != etlp_config::SyncNotifyMode::Off {
        ensure_portable_aumid(app);
    }
    #[cfg(target_os = "windows")]
    if send_windows_clickable_toast(app, title, body).is_ok() {
        return;
    }
    use tauri_plugin_notification::NotificationExt as _;
    let _ = app.notification().builder().title(title).body(body).show();
}

/// Show a best-effort system notification. Failures (e.g. permissions denied)
/// are ignored so notification problems never affect the app.
fn notify(app: &tauri::AppHandle, title: &str, body: &str) {
    let mode = current_sync_notify_mode(app);
    notify_with_mode(app, title, body, mode);
}

/// On Windows, re-register the autostart entry to keep the exe path and
/// `--autostart` argument up to date in the registry Run key.
///
/// `tauri-plugin-autostart` stores the exe path and args in the registry when
/// `enable()` is called. Re-calling `enable()` keeps the stored path and
/// args in sync with the current build. No-op on non-Windows builds.
#[cfg(target_os = "windows")]
fn refresh_portable_autostart(app: &tauri::AppHandle) {
    use tauri_plugin_autostart::ManagerExt as _;
    let launcher = app.autolaunch();
    if let Ok(true) = launcher.is_enabled()
        && let Err(e) = launcher.enable()
    {
        eprintln!("[etlp] autostart path refresh failed: {e}");
    }
}

#[cfg(not(target_os = "windows"))]
fn refresh_portable_autostart(_app: &tauri::AppHandle) {}

/// One-time migration from the legacy AppleScript launch-at-login backend to
/// LaunchAgent.
///
/// The AppleScript backend could neither disable itself reliably (`osascript`
/// returned status 1) nor read its own state, so the preference was mirrored in
/// `gui.autostart`. LaunchAgent fixes both, so this:
///   1. carries a saved `autostart = true` forward by registering the agent,
///   2. best-effort removes any stale login item the AppleScript backend left,
///   3. drops the now-redundant `gui.autostart` key from the config.
///
/// A marker file guards the migration so it runs at most once. Every step is
/// best-effort: failures are logged (and surfaced to the user for the login-item
/// cleanup) but never block startup.
fn migrate_autostart(app: &tauri::AppHandle, legacy_pref: bool) {
    let Some(cfg_dir) = etlp_server::platform::config_dir() else {
        return;
    };
    let marker = cfg_dir.join(".autostart_launchagent_migrated");
    if marker.exists() {
        return;
    }

    // 1. Carry a saved "on" preference forward to the reliable backend.
    if legacy_pref {
        use tauri_plugin_autostart::ManagerExt;
        let launcher = app.autolaunch();
        if !launcher.is_enabled().unwrap_or(false)
            && let Err(e) = launcher.enable()
        {
            eprintln!("[etlp] autostart migrate enable failed: {e}");
        }
    }

    // 2. Remove any stale login item the AppleScript backend left behind.
    if let Err(e) = remove_legacy_login_item() {
        eprintln!("[etlp] autostart legacy login-item cleanup failed: {e}");
        let (title, body) = if sys_is_chinese() {
            (
                "开机自启方式已更新",
                "若“系统设置 → 通用 → 登录项”中仍残留 Genshin 项，请手动移除。",
            )
        } else {
            (
                "Launch-at-login updated",
                "If a stale \"Genshin\" entry remains under System Settings → \
                 General → Login Items, please remove it manually.",
            )
        };
        let app_handle = app.clone();
        let title = title.to_owned();
        let body = body.to_owned();
        drop(tauri::async_runtime::spawn_blocking(move || {
            notify(&app_handle, &title, &body);
        }));
    }

    // 3. Drop the redundant persisted preference; OS state is now the truth.
    let path = etlp_config::existing_config_path(&cfg_dir)
        .unwrap_or_else(|| cfg_dir.join("config.toml"));
    if path.exists()
        && let Err(e) = config_patch::patch_field(
            &path,
            "gui",
            "autostart",
            &serde_json::Value::Null,
        )
    {
        eprintln!("[etlp] autostart config strip failed: {e}");
    }

    // 4. Record completion so the migration runs only once.
    if let Err(e) = std::fs::write(&marker, b"1") {
        eprintln!("[etlp] autostart migration marker write failed: {e}");
    }
}

/// Remove the legacy macOS login item the AppleScript autostart backend
/// registered, if present.
///
/// The `exists` guard makes the call succeed whether or not the item is there;
/// it errors only when Automation permission for System Events is denied — the
/// case the caller surfaces to the user. No-op on non-macOS platforms.
#[cfg(target_os = "macos")]
fn remove_legacy_login_item() -> std::io::Result<()> {
    let status = std::process::Command::new("osascript")
        .arg("-e")
        .arg("tell application \"System Events\"")
        .arg("-e")
        .arg(
            "if exists login item \"Genshin\" then \
             delete login item \"Genshin\"",
        )
        .arg("-e")
        .arg("end tell")
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other(format!(
            "osascript exited with {status}"
        )))
    }
}

/// No-op stub on platforms without a legacy AppleScript login item.
#[cfg(not(target_os = "macos"))]
fn remove_legacy_login_item() -> std::io::Result<()> {
    Ok(())
}

/// Show or hide the macOS dock icon by switching the activation policy.
///
/// `Regular` shows the dock icon; `Accessory` hides it so the app keeps running
/// in the menu-bar tray with no dock presence. No-op on non-macOS platforms.
#[cfg(target_os = "macos")]
fn set_dock_visible(app: &tauri::AppHandle, visible: bool) {
    let policy = if visible {
        tauri::ActivationPolicy::Regular
    } else {
        tauri::ActivationPolicy::Accessory
    };
    let _ = app.set_activation_policy(policy);
}

#[cfg(not(target_os = "macos"))]
fn set_dock_visible(_app: &tauri::AppHandle, _visible: bool) {}

/// Create the main WebView window on demand with the same geometry, frame,
/// icon, and opaque dark material previously declared in `tauri.conf.json`.
fn create_main_window(app: &tauri::AppHandle) -> Option<tauri::WebviewWindow> {
    if let Some(existing) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        return Some(existing);
    }

    app.state::<GuiState>().mark_main_window_not_ready();

    let builder = tauri::WebviewWindowBuilder::new(
        app,
        MAIN_WINDOW_LABEL,
        tauri::WebviewUrl::App(std::path::PathBuf::from("index.html")),
    )
    .title(WINDOW_TITLE)
    .inner_size(DEFAULT_WINDOW_WIDTH, DEFAULT_WINDOW_HEIGHT)
    .min_inner_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
    .visible(false)
    .transparent(false);

    #[cfg(target_os = "macos")]
    let builder = builder
        .title_bar_style(tauri::TitleBarStyle::Overlay)
        .hidden_title(true);

    let window = match builder.build() {
        Ok(w) => w,
        Err(e) => {
            eprintln!("[etlp] create main window failed: {e}");
            return app.get_webview_window(MAIN_WINDOW_LABEL);
        }
    };

    restore_window_state(app, &window);
    // Windows owns the frame in React; macOS keeps native traffic lights and
    // Linux keeps the native frame.
    apply_window_frame(&window);

    // Set the high-resolution squircle icon explicitly so Windows taskbar
    // renders a sharp, matching rounded icon at all DPIs.
    #[cfg(target_os = "windows")]
    if let Ok((icon_buf, icon_w, icon_h)) =
        decode_png_icon(include_bytes!("../icons/icon-windows-rounded.png"))
    {
        let icon = tauri::image::Image::new_owned(icon_buf, icon_w, icon_h);
        let _ = window.set_icon(icon);
    }

    // Default to the opaque classic dark shell on startup; the frontend syncs
    // the user's saved `uiStyle` via `set_window_visual_style` once mounted.
    apply_window_material(&window, "classic");

    Some(window)
}

/// Reveal the main window (creating it on demand if it was not yet created or
/// was destroyed while idle) and restore the dock icon together, keeping the
/// dock state in sync with window visibility.
fn show_main_window(app: &tauri::AppHandle) {
    // Invalidate any pending delayed-destroy timer immediately.
    app.state::<GuiState>().bump_window_hide_epoch();
    set_dock_visible(app, true);
    if let Some(w) = app
        .get_webview_window(MAIN_WINDOW_LABEL)
        .or_else(|| create_main_window(app))
    {
        // Restore from a minimised state first: `show()` only un-hides a
        // hidden window and is a no-op while the window is minimised, so a
        // tray click would otherwise fail to bring a minimised window back.
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Schedule destruction of the hidden main WebView window after
/// `WINDOW_DESTROY_DELAY_SECS` to release WebView2/WebKit memory while the app
/// remains resident in the system tray. Reopening the window cancels the timer
/// via `window_hide_epoch`, and an active in-app update defers destruction
/// until the update finishes.
fn schedule_window_destroy(app: &tauri::AppHandle) {
    let epoch = app.state::<GuiState>().bump_window_hide_epoch();
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(
            WINDOW_DESTROY_DELAY_SECS,
        ))
        .await;

        loop {
            let state = app_handle.state::<GuiState>();
            if state.current_window_hide_epoch() != epoch {
                return;
            }
            if state.is_update_in_progress() {
                tokio::time::sleep(std::time::Duration::from_secs(
                    UPDATE_DEFER_POLL_SECS,
                ))
                .await;
                continue;
            }
            // Serialize the final epoch/visibility checks with
            // `show_main_window` on the main thread to eliminate any TOCTOU
            // race where a freshly reopened window could be destroyed.
            let app_on_main = app_handle.clone();
            if let Err(e) = app_handle.run_on_main_thread(move || {
                let state = app_on_main.state::<GuiState>();
                if state.current_window_hide_epoch() != epoch
                    || state.is_update_in_progress()
                {
                    return;
                }
                if let Some(window) =
                    app_on_main.get_webview_window(MAIN_WINDOW_LABEL)
                {
                    if window.is_visible().unwrap_or(false) {
                        return;
                    }
                    if let Err(e) = window.destroy() {
                        eprintln!(
                            "[etlp] destroy idle main window failed: {e}"
                        );
                    } else {
                        state.mark_main_window_not_ready();
                        tracing::info!(
                            "destroyed idle main window to release WebView memory"
                        );
                    }
                }
            }) {
                eprintln!("[etlp] schedule main-thread window destroy failed: {e}");
            }
            break;
        }
    });
}

fn show_about_modal(app: &tauri::AppHandle) {
    use tauri::Emitter as _;

    let existed = app.get_webview_window(MAIN_WINDOW_LABEL).is_some();
    if !existed {
        app.state::<GuiState>().set_pending_about();
    }
    show_main_window(app);
    if existed {
        let _ = app.emit("show-about", ());
    }
}

#[cfg(target_os = "windows")]
fn show_overview_page(app: &tauri::AppHandle) {
    use tauri::Emitter as _;

    let window_exists = app.get_webview_window(MAIN_WINDOW_LABEL).is_some();
    let emit_live = app
        .state::<GuiState>()
        .request_overview_navigation(window_exists);
    show_main_window(app);
    if emit_live {
        let _ = app.emit("navigate-overview", ());
    }
}

fn window_state_path(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    match app.path().app_config_dir() {
        Ok(dir) => Some(dir.join(WINDOW_STATE_FILE)),
        Err(e) => {
            eprintln!("[etlp] window state dir: {e}");
            None
        }
    }
}

fn read_window_state(app: &tauri::AppHandle) -> Option<WindowState> {
    let path = window_state_path(app)?;
    let body = std::fs::read_to_string(&path).ok()?;
    serde_json::from_str(&body)
        .map_err(|e| eprintln!("[etlp] read window state: {e}"))
        .ok()
}

fn write_window_state(app: &tauri::AppHandle, state: &WindowState) {
    let Some(path) = window_state_path(app) else {
        return;
    };
    if let Some(parent) = path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        eprintln!("[etlp] create window state dir: {e}");
        return;
    }
    let Ok(body) = serde_json::to_string_pretty(state) else {
        return;
    };
    if let Err(e) = std::fs::write(path, body) {
        eprintln!("[etlp] write window state: {e}");
    }
}

fn server_state_path(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    match app.path().app_config_dir() {
        Ok(dir) => Some(dir.join(SERVER_STATE_FILE)),
        Err(e) => {
            eprintln!("[etlp] server state dir: {e}");
            None
        }
    }
}

pub(crate) fn read_server_state(app: &tauri::AppHandle) -> bool {
    let Some(path) = server_state_path(app) else {
        return true;
    };
    let Ok(body) = std::fs::read_to_string(&path) else {
        return true;
    };
    serde_json::from_str::<ServerState>(&body)
        .map(|s| s.running)
        .unwrap_or(true)
}

pub(crate) fn write_server_state(app: &tauri::AppHandle, running: bool) {
    let Some(path) = server_state_path(app) else {
        return;
    };
    if let Some(parent) = path.parent()
        && let Err(e) = std::fs::create_dir_all(parent)
    {
        eprintln!("[etlp] create server state dir: {e}");
        return;
    }
    let state = ServerState { running };
    if let Ok(body) = serde_json::to_string_pretty(&state)
        && let Err(e) = std::fs::write(path, body)
    {
        eprintln!("[etlp] write server state: {e}");
    }
}

fn restore_window_state(app: &tauri::AppHandle, window: &tauri::WebviewWindow) {
    let Some(state) = read_window_state(app) else {
        let _ = window.set_size(LogicalSize::new(
            DEFAULT_WINDOW_WIDTH,
            DEFAULT_WINDOW_HEIGHT,
        ));
        return;
    };

    let width = state.width.max(900);
    let height = state.height.max(650);
    let _ = window.set_size(PhysicalSize::new(width, height));

    if let (Some(x), Some(y)) = (state.x, state.y)
        && saved_position_is_visible(window, x, y)
    {
        let _ = window.set_position(PhysicalPosition::new(x, y));
    }
}

fn saved_position_is_visible(
    window: &tauri::WebviewWindow,
    x: i32,
    y: i32,
) -> bool {
    window
        .available_monitors()
        .map(|monitors| {
            monitors.iter().any(|monitor| {
                let position = monitor.position();
                let size = monitor.size();
                let right = position.x.saturating_add_unsigned(size.width);
                let bottom = position.y.saturating_add_unsigned(size.height);
                x >= position.x && x < right && y >= position.y && y < bottom
            })
        })
        .unwrap_or(true)
}

fn persist_window_state(window: &tauri::Window) {
    let Ok(size) = window.inner_size() else {
        return;
    };
    if size.width < 900 || size.height < 650 {
        return;
    }
    let position = window.outer_position().ok();
    let state = WindowState {
        width: size.width,
        height: size.height,
        x: position.map(|p| p.x),
        y: position.map(|p| p.y),
    };
    write_window_state(window.app_handle(), &state);
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn apply_window_material(window: &tauri::WebviewWindow, style: &str) {
    // Keep the native window opaque (alpha = 255) on all styles so WebView2
    // stays on its opaque compositing fast path; sync the base color to match
    // the active flat theme.
    let color = match style {
        "charcoal" => tauri::window::Color(24, 24, 27, 255),
        "slate" => tauri::window::Color(25, 29, 38, 255),
        "vesper" => tauri::window::Color(16, 16, 16, 255),
        "github-dark" => tauri::window::Color(13, 17, 23, 255),
        "vscode" => tauri::window::Color(30, 30, 30, 255),
        "one-dark" => tauri::window::Color(40, 44, 52, 255),
        "tokyo-night" => tauri::window::Color(26, 27, 38, 255),
        "catppuccin" => tauri::window::Color(30, 30, 46, 255),
        "dracula" => tauri::window::Color(40, 42, 54, 255),
        "everforest" => tauri::window::Color(45, 53, 59, 255),
        "nord" => tauri::window::Color(46, 52, 64, 255),
        _ => tauri::window::Color(13, 13, 15, 255),
    };
    if let Err(e) = window.set_background_color(Some(color)) {
        eprintln!("[etlp] opaque background: {e}");
    }
}

#[cfg(target_os = "windows")]
fn apply_window_frame(window: &tauri::WebviewWindow) {
    if let Err(e) = window.set_decorations(false) {
        eprintln!("[etlp] undecorated window: {e}");
    }
}

#[cfg(not(target_os = "windows"))]
fn apply_window_frame(_window: &tauri::WebviewWindow) {}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn apply_window_material(_window: &tauri::WebviewWindow, _style: &str) {}

#[tauri::command]
fn set_window_visual_style(window: tauri::WebviewWindow, style: String) {
    apply_window_material(&window, &style);
}

// ── Windows UAC elevation ─────────────────────────────────────────────────────

/// Check whether `portable.bin` is present alongside the exe but the directory
/// is not writable, and if so relaunch the process via the UAC "runas" verb.
///
/// Returns `true` if an elevated copy was launched (caller should exit).
/// Returns `false` when elevation is not needed or the user cancelled UAC.
#[cfg(target_os = "windows")]
fn try_request_elevation() -> bool {
    use std::os::windows::ffi::OsStrExt as _;
    use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::{PCWSTR, w};

    // Only intervene when portable mode was requested but is not active
    // (i.e. portable.bin marker exists but exe dir is not writable).
    if !etlp_server::platform::portable_requested() {
        return false;
    }
    if etlp_server::platform::is_portable() {
        return false; // already writable — nothing to do
    }
    // Already elevated but still can't write — a different problem; don't loop.
    // SAFETY: returns BOOL with no preconditions.
    if unsafe { IsUserAnAdmin() }.as_bool() {
        return false;
    }

    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let mut exe_wide: Vec<u16> = exe.as_os_str().encode_wide().collect();
    exe_wide.push(0);

    // Reconstruct the argument string (skip argv[0]).
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args_joined = args.join(" ");
    let args_wide: Vec<u16> = if args_joined.is_empty() {
        Vec::new()
    } else {
        let mut v: Vec<u16> = args_joined.encode_utf16().collect();
        v.push(0);
        v
    };

    // SAFETY: exe_wide and args_wide are valid null-terminated UTF-16 buffers
    // that outlive the call; all other parameters are constants or null.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(exe_wide.as_ptr()),
            if args_wide.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(args_wide.as_ptr())
            },
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };

    // ShellExecuteW returns a value > 32 on success.
    result.0.addr() > 32
}

#[cfg(not(target_os = "windows"))]
fn try_request_elevation() -> bool {
    false
}

// ── Entry point ───────────────────────────────────────────────────────────────

pub fn run() {
    augment_path();

    // Windows Portable: if portable.bin is present but the exe directory is not
    // writable, request UAC elevation and relaunch. The elevated copy will have
    // write access; this process exits immediately after the UAC prompt.
    // If the user cancels UAC the app continues normally with the %APPDATA%
    // directory fallback (no data is lost — config never existed there yet).
    if try_request_elevation() {
        std::process::exit(0);
    }

    // SAFETY: single-threaded at this point.
    unsafe { std::env::set_var(etlp_server::platform::ENV_RUNTIME, "app") };

    // Announce portable mode via environment variable so child processes
    // (e.g. updater.exe) can inherit the layout information.
    if etlp_server::platform::is_portable() {
        // SAFETY: single-threaded at this point.
        unsafe { std::env::set_var(etlp_server::platform::ENV_PORTABLE, "1") };
    }

    // Initialise logging to a file in the data directory so the Logs tab can
    // tail it. Do this before any Tauri threads start.
    let data_dir = etlp_server::platform::data_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    if let Err(e) = std::fs::create_dir_all(&data_dir) {
        eprintln!(
            "[etlp] create data dir failed: path={} error={e}",
            data_dir.display()
        );
    }
    // Relocate legacy flat-layout files (etlp.log, mpv.log, bangumi cache) into
    // the new log/ and cache/ sub-directories before opening any of them.
    etlp_server::platform::migrate_layout(&data_dir);
    let log_dir = etlp_server::platform::log_dir_in(&data_dir);
    if let Err(e) = std::fs::create_dir_all(&log_dir) {
        eprintln!(
            "[etlp] create log dir failed: path={} error={e}",
            log_dir.display()
        );
    }
    let log_file = log_dir.join(commands::APP_LOG_FILE);

    // Read the config early so we can honour dev.log_level from the very first
    // log line and decide whether to start hidden.  Failures are silently
    // ignored here — the server will re-read and report the error on startup.
    let initial_config = etlp_server::platform::config_dir()
        .and_then(|d| etlp_config::Config::load_from_dir(&d).ok());
    let initial_log_level = initial_config
        .as_ref()
        .map(|c| c.dev.log_level.clone())
        .unwrap_or_else(|| "info".to_owned());
    // Silent start: when enabled, launch straight to the tray without showing
    // the main window (pairs with OS autostart for a quiet login).
    // Manual launches (clicking the shortcut / exe) always display the main
    // window so the user is never left wondering where the UI is.
    let is_autostart = std::env::args().any(|a| a == "--autostart");
    let is_explicit_silent = std::env::args().any(|a| {
        a == "--silent"
            || a == "-silent"
            || a == "--minimized"
            || a == "--hidden"
    });
    let silent_start_pref = initial_config
        .as_ref()
        .map(|c| c.gui.silent_start)
        .unwrap_or(false);
    let silent_start =
        is_explicit_silent || (is_autostart && silent_start_pref);
    // Saved launch-at-login preference; reconciled against the OS in `setup` so
    // the persisted value stays the source of truth even if the registration
    // drifted (e.g. the macOS backend that cannot read its own state back).
    let want_autostart = initial_config
        .as_ref()
        .map(|c| c.gui.autostart)
        .unwrap_or(false);

    let rotation = initial_config
        .as_ref()
        .map(|c| {
            etlp_logging::LogRotation::from_mb(
                c.dev.log_max_size_mb,
                c.dev.log_max_files,
            )
        })
        .unwrap_or_default();
    let initial_mix_log = initial_config
        .as_ref()
        .map(|c| c.dev.mix_log)
        .unwrap_or(true);
    let masker = etlp_logging::Masker::new(initial_mix_log);
    if let Some(cfg) = initial_config.as_ref() {
        masker.set_users(&[&cfg.bangumi.username, &cfg.trakt.user_name]);
    }
    let log_handle = etlp_logging::init(
        masker,
        &initial_log_level,
        Some(log_file.as_path()),
        rotation,
    )
    .ok();

    if let Some(d) = etlp_server::platform::config_dir() {
        eprintln!("[etlp] config dir: {}", d.display());
    }
    eprintln!("[etlp] data   dir: {}", data_dir.display());
    eprintln!("[etlp] log    file: {}", log_file.display());

    // Decode the fixed tray PNG to raw RGBA at startup. User-customized app
    // icons intentionally do not affect the system tray/menu-bar icon.
    let (tray_icon_bytes, tray_is_template) = tray_icon_asset();
    let tray_rgba: Option<(Vec<u8>, u32, u32)> =
        decode_tray_icon(tray_icon_bytes)
            .map_err(|e| eprintln!("[etlp] tray icon decode failed: {e}"))
            .ok();

    let gui_state = {
        let s = GuiState::default();
        if let Ok(mut lf) = s.log_file.lock() {
            *lf = log_file;
        }
        if let Ok(mut h) = s.log_handle.lock() {
            *h = log_handle;
        }
        s
    };

    let labels = TrayLabels::detect();

    let result = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            if !args.iter().any(|a| a == "--autostart") {
                show_main_window(app);
            }
        }))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--autostart"]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .manage(gui_state)
        .setup(move |app| {
            // Migrate the legacy AppleScript launch-at-login backend to
            // LaunchAgent (best-effort, runs once). LaunchAgent reports its own
            // state reliably, so afterwards the OS registration is the single
            // source of truth and there is no per-startup reconcile.
            migrate_autostart(app.handle(), want_autostart);

            // Keep the portable autostart registry entry pointing at the
            // current exe location (no-op on non-Windows / non-portable).
            refresh_portable_autostart(app.handle());

            // ── Sync result notification & in-memory history consumer ─────────
            let (sync_tx, mut sync_rx) = tokio::sync::mpsc::unbounded_channel::<
                etlp_server::SyncBatchSummary,
            >();
            let sync_history = {
                let state = app.state::<GuiState>();
                if let Ok(mut slot) = state.sync_notify_tx.lock() {
                    *slot = Some(sync_tx);
                }
                state.sync_history.clone()
            };
            let notify_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Some(batch) = sync_rx.recv().await {
                    let actionable = batch.retain_actionable();
                    if actionable.is_empty() {
                        continue;
                    }
                    commands::push_recent_syncs(&sync_history, &actionable);
                    let mode = current_sync_notify_mode(&notify_app);
                    if let Some(formatted) =
                        etlp_server::sync_notify::format_notification(
                            &actionable,
                            mode,
                            sys_is_chinese(),
                        )
                    {
                        let app_handle = notify_app.clone();
                        drop(tauri::async_runtime::spawn_blocking(move || {
                            notify_with_mode(
                                &app_handle,
                                &formatted.title,
                                &formatted.body,
                                mode,
                            );
                        }));
                    }
                }
            });

            // ── Tray icon ──────────────────────────────────────────────────────
            let menu = build_tray_menu(app.handle(), &labels)?;

            let mut tray_builder = TrayIconBuilder::with_id(TRAY_ICON_ID);
            if let Some((tray_buf, tray_w, tray_h)) = tray_rgba {
                let tray_img =
                    tauri::image::Image::new_owned(tray_buf, tray_w, tray_h);
                tray_builder = tray_builder
                    .icon(tray_img)
                    .icon_as_template(tray_is_template);
            }

            let _tray = tray_builder
                .tooltip(labels.tooltip)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => show_main_window(app),
                    "reload" => {
                        let app_c = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let state = app_c.state::<GuiState>();
                            let _ =
                                commands::restart_server(app_c.clone(), state)
                                    .await;
                        });
                    }
                    "about" => {
                        show_about_modal(app);
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    use tauri::tray::{
                        MouseButton, MouseButtonState, TrayIconEvent,
                    };
                    // Left-click: bring the window to front.
                    // Do NOT rebuild the menu here — rebuilding while the menu
                    // animation is in progress causes visible flicker on macOS.
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main_window(tray.app_handle());
                    }
                })
                .build(app)?;

            // On silent start, keep the app in the tray without creating any
            // WebView window so WebView2/WebKit processes are never spawned
            // until the user explicitly opens the UI.
            if silent_start {
                set_dock_visible(app.handle(), false);
            } else {
                show_main_window(app.handle());
            }

            let server_wanted = read_server_state(app.handle());
            if server_wanted {
                let app_handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = app_handle.state::<GuiState>();
                    match commands::start_server(app_handle.clone(), state)
                        .await
                    {
                        Ok(port) => {
                            tracing::info!(port, "service started");
                        }
                        Err(e) => {
                            tracing::error!("service failed to start: {e}");
                            if silent_start {
                                let body = if sys_is_chinese() {
                                    format!("服务启动失败：{e}")
                                } else {
                                    format!("Failed to start service: {e}")
                                };
                                let notify_handle = app_handle.clone();
                                drop(tauri::async_runtime::spawn_blocking(
                                    move || {
                                        notify(&notify_handle, "etlp", &body);
                                    },
                                ));
                            }
                        }
                    }
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::start_server,
            commands::stop_server,
            commands::restart_server,
            commands::get_server_status,
            commands::get_config,
            commands::update_config_field,
            commands::reload_config,
            commands::open_config_folder,
            commands::edit_config,
            commands::refresh_trakt_auth,
            commands::refresh_bangumi_auth,
            commands::test_trakt_auth,
            commands::test_bangumi_auth,
            commands::get_log_lines,
            commands::tail_log,
            commands::read_log_before,
            commands::clear_log_position,
            commands::clear_log_file,
            commands::open_log_folder,
            commands::get_log_paths,
            commands::get_cache_size,
            commands::clear_cache,
            commands::list_config_backups,
            commands::backup_config,
            commands::restore_config,
            commands::delete_config_backup,
            commands::reveal_config_backup,
            commands::reset_config,
            commands::pick_player_path,
            commands::pick_folder,
            commands::path_exists,
            commands::default_download_dir,
            commands::get_app_version,
            commands::check_update,
            commands::download_and_apply_update,
            commands::check_is_portable,
            commands::list_system_fonts,
            commands::set_autostart,
            commands::get_autostart,
            commands::get_custom_app_icon,
            commands::pick_custom_app_icon,
            commands::reset_custom_app_icon,
            commands::validate_bangumi_mapping,
            commands::export_bangumi_map,
            commands::import_bangumi_map,
            commands::import_bangumi_map_url,
            commands::validate_regex,
            commands::take_pending_about,
            commands::take_pending_overview,
            commands::get_recent_syncs,
            commands::clear_recent_syncs,
            set_window_visual_style,
        ])
        .on_window_event(|window, event| {
            match event {
                WindowEvent::Resized(_)
                | WindowEvent::Moved(_)
                | WindowEvent::ScaleFactorChanged { .. } => {
                    persist_window_state(window);
                }

                WindowEvent::CloseRequested { api, .. } => {
                    // Closing the window hides it immediately for instant
                    // reopen during the grace period, then destroys the WebView
                    // after 60s of inactivity so the tray process stays tiny.
                    persist_window_state(window);
                    let _ = window.hide();
                    set_dock_visible(window.app_handle(), false);
                    api.prevent_close();
                    schedule_window_destroy(window.app_handle());
                }

                WindowEvent::Destroyed => {
                    window
                        .app_handle()
                        .state::<GuiState>()
                        .mark_main_window_not_ready();
                }

                _ => {}
            }
        })
        .build(tauri::generate_context!());

    match result {
        Ok(app) => {
            app.run(|_app_handle, event| {
                if let tauri::RunEvent::ExitRequested { api, code, .. } = event
                    && code.is_none()
                {
                    api.prevent_exit();
                }
            });
        }
        Err(e) => {
            eprintln!("[etlp] fatal: failed to run application: {e}");
            std::process::exit(1);
        }
    }
}
