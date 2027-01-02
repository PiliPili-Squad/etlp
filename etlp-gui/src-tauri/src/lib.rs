//! Tauri application entry point for etlp GUI.

pub mod backup;
pub mod commands;
pub mod config_patch;
pub mod elevated_fs;
pub mod webview_memory;

use tauri::menu::{MenuBuilder, MenuItemBuilder, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{
    Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WindowEvent,
};
use tauri_plugin_autostart::MacosLauncher;

use commands::GuiState;

pub(crate) const MAIN_WINDOW_LABEL: &str = "main";
const WINDOW_TITLE: &str = "Kiseki";
const DEFAULT_WINDOW_WIDTH: f64 = 1120.0;
const DEFAULT_WINDOW_HEIGHT: f64 = 700.0;
const MIN_WINDOW_WIDTH: f64 = 680.0;
const MIN_WINDOW_HEIGHT: f64 = 500.0;
const WINDOW_DESTROY_DELAY_SECS: u64 = 60;
const UPDATE_DEFER_POLL_SECS: u64 = 15;
pub const CUSTOM_APP_ICON_FILE: &str = "custom-app-icon.png";
pub const TRAY_ICON_ID: &str = "main";
const WINDOW_STATE_FILE: &str = "window-state.json";
const WINDOW_STATE_DEBOUNCE_MS: u64 = 400;
const MIN_PERSIST_WIDTH: u32 = 680;
const MIN_PERSIST_HEIGHT: u32 = 500;
pub const SERVER_STATE_FILE: &str = "server-state.json";
pub const APP_LANG_FILE: &str = "app-lang.json";
const CLOSE_TRAY_NOTICE_MARKER: &str = ".close_tray_notice_shown";

#[derive(Debug, serde::Deserialize, serde::Serialize)]
struct ServerState {
    running: bool,
}

#[derive(Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
struct AppLangState {
    lang: String,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize,
)]
struct WindowState {
    width: u32,
    height: u32,
    x: Option<i32>,
    y: Option<i32>,
}

#[derive(Default)]
struct WindowStateBuffer {
    path: Option<std::path::PathBuf>,
    pending: Option<WindowState>,
    last_written: Option<WindowState>,
    dirty_epoch: u64,
}

/// Coalesces, deduplicates, and atomically persists normal window geometry.
///
/// Lock order is strictly `disk_lock` -> `inner`. `record` never acquires
/// `disk_lock`, so UI thread move/resize events stay completely non-blocking.
#[derive(Default)]
struct WindowStateSaver {
    inner: std::sync::Mutex<WindowStateBuffer>,
    disk_lock: std::sync::Mutex<()>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlushOutcome {
    Clean,
    Superseded,
    Written,
}

fn filter_valid_window_state(
    minimized: bool,
    maximized: bool,
    width: u32,
    height: u32,
    pos: Option<(i32, i32)>,
) -> Option<WindowState> {
    if minimized
        || maximized
        || width < MIN_PERSIST_WIDTH
        || height < MIN_PERSIST_HEIGHT
    {
        return None;
    }
    // Win32 reports (-32000, -32000) for iconic windows during transitions.
    if matches!(pos, Some((-32000, -32000))) {
        return None;
    }
    Some(WindowState {
        width,
        height,
        x: pos.map(|(x, _)| x),
        y: pos.map(|(_, y)| y),
    })
}

impl WindowStateSaver {
    fn set_path(&self, path: std::path::PathBuf) {
        let mut buf = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        buf.path = Some(path);
    }

    fn seed(&self, path: std::path::PathBuf, state: WindowState) {
        let mut buf = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        buf.path = Some(path);
        buf.last_written = Some(state);
        buf.pending = None;
    }

    /// Record a new valid geometry. Returns `Some(epoch)` when a fresh
    /// debounced write should be scheduled, or `None` when deduplicated.
    fn record(
        &self,
        path: Option<std::path::PathBuf>,
        state: WindowState,
    ) -> Option<u64> {
        let mut buf = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(p) = path {
            buf.path = Some(p);
        }
        let current = buf.pending.or(buf.last_written);
        if current == Some(state) {
            return None;
        }
        buf.pending = Some(state);
        buf.dirty_epoch = buf.dirty_epoch.saturating_add(1);
        Some(buf.dirty_epoch)
    }

    fn flush_if_epoch(&self, expected_epoch: u64) -> FlushOutcome {
        self.flush_inner(Some(expected_epoch))
    }

    fn flush_now(&self) -> FlushOutcome {
        self.flush_inner(None)
    }

    fn flush_inner(&self, expected_epoch: Option<u64>) -> FlushOutcome {
        let _disk_guard =
            self.disk_lock.lock().unwrap_or_else(|e| e.into_inner());
        let (path, state, epoch) = {
            let mut buf = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(expected) = expected_epoch
                && buf.dirty_epoch != expected
            {
                return FlushOutcome::Superseded;
            }
            let Some(state) = buf.pending else {
                return FlushOutcome::Clean;
            };
            let Some(path) = buf.path.clone() else {
                return FlushOutcome::Clean;
            };
            if buf.last_written == Some(state) {
                buf.pending = None;
                return FlushOutcome::Clean;
            }
            (path, state, buf.dirty_epoch)
        };

        let Ok(body) = serde_json::to_string_pretty(&state) else {
            return FlushOutcome::Clean;
        };
        if let Err(e) = commands::write_file_atomic(&path, &body) {
            eprintln!("[etlp] write window state: {e}");
            return FlushOutcome::Clean;
        }

        let mut buf = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        buf.last_written = Some(state);
        if buf.dirty_epoch == epoch {
            buf.pending = None;
        }
        FlushOutcome::Written
    }
}

// ── Language helpers ──────────────────────────────────────────────────────────

/// All 20 frontend-supported locales for system tray menu labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TrayLocale {
    ZhCn = 1,
    ZhTw = 2,
    En = 3,
    Ja = 4,
    Ko = 5,
    De = 6,
    It = 7,
    Fr = 8,
    Ar = 9,
    Es = 10,
    Ru = 11,
    Pt = 12,
    Sk = 13,
    Uk = 14,
    Sr = 15,
    Tr = 16,
    He = 17,
    Th = 18,
    Pl = 19,
    Id = 20,
}

impl TrayLocale {
    /// Resolve a locale tag (or POSIX colon-separated `LANGUAGE` list) onto
    /// the closest supported tray locale, mirroring frontend `resolveLocale`.
    #[must_use]
    pub fn from_locale_tag(tag: &str) -> Self {
        let primary = tag.split(':').next().unwrap_or(tag);
        let cleaned = primary
            .split('.')
            .next()
            .unwrap_or(primary)
            .split('@')
            .next()
            .unwrap_or(primary)
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-");
        if cleaned.starts_with("zh") {
            let is_hant = cleaned.contains("-tw")
                || cleaned.contains("-hk")
                || cleaned.contains("-mo")
                || cleaned.contains("-hant");
            return if is_hant { Self::ZhTw } else { Self::ZhCn };
        }
        let base = cleaned.split('-').next().unwrap_or(cleaned.as_str());
        match base {
            "ja" => Self::Ja,
            "ko" => Self::Ko,
            "de" => Self::De,
            "it" => Self::It,
            "fr" => Self::Fr,
            "ar" => Self::Ar,
            "es" => Self::Es,
            "ru" => Self::Ru,
            "pt" => Self::Pt,
            "sk" => Self::Sk,
            "uk" => Self::Uk,
            "sr" => Self::Sr,
            "tr" => Self::Tr,
            "he" | "iw" => Self::He,
            "th" => Self::Th,
            "pl" => Self::Pl,
            "id" | "in" => Self::Id,
            _ => Self::En,
        }
    }

    #[must_use]
    pub const fn to_notify_lang(self) -> etlp_server::NotifyLang {
        match self {
            Self::ZhCn => etlp_server::NotifyLang::ZhHans,
            Self::ZhTw => etlp_server::NotifyLang::ZhHant,
            _ => etlp_server::NotifyLang::En,
        }
    }

    const fn from_u8(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::ZhCn),
            2 => Some(Self::ZhTw),
            3 => Some(Self::En),
            4 => Some(Self::Ja),
            5 => Some(Self::Ko),
            6 => Some(Self::De),
            7 => Some(Self::It),
            8 => Some(Self::Fr),
            9 => Some(Self::Ar),
            10 => Some(Self::Es),
            11 => Some(Self::Ru),
            12 => Some(Self::Pt),
            13 => Some(Self::Sk),
            14 => Some(Self::Uk),
            15 => Some(Self::Sr),
            16 => Some(Self::Tr),
            17 => Some(Self::He),
            18 => Some(Self::Th),
            19 => Some(Self::Pl),
            20 => Some(Self::Id),
            _ => None,
        }
    }
}

/// Detect the OS locale mapped onto the closest supported [`TrayLocale`].
/// Uses native OS APIs (via `sys-locale`), falling back to POSIX env vars
/// (`LC_ALL` > `LC_MESSAGES` > `LANGUAGE` > `LANG`).
pub fn detect_system_tray_locale() -> TrayLocale {
    let native = sys_locale::get_locale()
        .or_else(|| sys_locale::get_locales().next())
        .unwrap_or_default();
    if !native.trim().is_empty() {
        return TrayLocale::from_locale_tag(&native);
    }
    for key in ["LC_ALL", "LC_MESSAGES", "LANGUAGE", "LANG"] {
        let val = std::env::var(key).unwrap_or_default();
        if !val.trim().is_empty() {
            return TrayLocale::from_locale_tag(&val);
        }
    }
    TrayLocale::En
}

/// Resolve a persisted app language tag (`"system"`, `"zh-CN"`, `"ja"`, etc.)
/// into the active [`TrayLocale`].
#[must_use]
pub fn resolve_tray_locale_tag(
    tag: &str,
    system_locale: TrayLocale,
) -> TrayLocale {
    let trimmed = tag.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("system") {
        system_locale
    } else {
        TrayLocale::from_locale_tag(trimmed)
    }
}

fn normalize_persisted_lang_tag(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("system") {
        "system".to_owned()
    } else {
        trimmed.to_owned()
    }
}

// 0 = uninitialized; 1..=20 = TrayLocale discriminant.
static APP_TRAY_LOCALE_CACHE: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(0);

fn store_tray_locale_cache(locale: TrayLocale) {
    APP_TRAY_LOCALE_CACHE
        .store(locale as u8, std::sync::atomic::Ordering::Relaxed);
}

/// Active 20-locale tray language (in-memory cache, zero disk I/O).
pub fn current_tray_locale() -> TrayLocale {
    TrayLocale::from_u8(
        APP_TRAY_LOCALE_CACHE.load(std::sync::atomic::Ordering::Relaxed),
    )
    .unwrap_or_else(detect_system_tray_locale)
}

/// Active three-tier native notification/error language derived from the
/// shared in-memory language cache.
pub fn current_app_lang() -> etlp_server::NotifyLang {
    current_tray_locale().to_notify_lang()
}

fn app_lang_dir(app: &tauri::AppHandle) -> Option<std::path::PathBuf> {
    if etlp_server::platform::is_portable() {
        etlp_server::platform::data_dir()
    } else {
        app.path().app_config_dir().ok()
    }
}

fn read_app_lang_tag_in_dir(dir: &std::path::Path) -> Option<String> {
    let body = std::fs::read_to_string(dir.join(APP_LANG_FILE)).ok()?;
    serde_json::from_str::<AppLangState>(&body)
        .ok()
        .map(|s| normalize_persisted_lang_tag(&s.lang))
}

fn write_app_lang_tag_in_dir(
    dir: &std::path::Path,
    tag: &str,
) -> Result<(), String> {
    let normalized = normalize_persisted_lang_tag(tag);
    let state = AppLangState { lang: normalized };
    let body = serde_json::to_string_pretty(&state)
        .map_err(|e| format!("serialize app lang: {e}"))?;
    let dest = dir.join(APP_LANG_FILE);
    config_patch::write_file_bytes_atomic(&dest, body.as_bytes())
        .map_err(|e| format!("write app lang: {e}"))
}

pub(crate) fn init_app_language(app: &tauri::AppHandle) -> TrayLocale {
    let tag = app_lang_dir(app)
        .and_then(|dir| read_app_lang_tag_in_dir(&dir))
        .unwrap_or_else(|| "system".to_owned());
    let resolved = resolve_tray_locale_tag(&tag, detect_system_tray_locale());
    store_tray_locale_cache(resolved);
    resolved
}

fn apply_app_language(app: &tauri::AppHandle, lang: &str) -> TrayLocale {
    let normalized = normalize_persisted_lang_tag(lang);
    if let Some(dir) = app_lang_dir(app) {
        let existing = read_app_lang_tag_in_dir(&dir);
        if existing.as_deref() != Some(normalized.as_str())
            && let Err(e) = write_app_lang_tag_in_dir(&dir, &normalized)
        {
            eprintln!("[etlp] persist app lang failed: {e}");
        }
    }
    let prev = current_tray_locale();
    let next =
        resolve_tray_locale_tag(&normalized, detect_system_tray_locale());
    store_tray_locale_cache(next);
    if next != prev
        && let Some(tray) = app.tray_by_id(TRAY_ICON_ID)
    {
        let labels = TrayLabels::for_locale(next);
        if let Ok(menu) = build_tray_menu(app, &labels)
            && let Err(e) = tray.set_menu(Some(menu))
        {
            eprintln!("[etlp] refresh tray menu language failed: {e}");
        }
    }
    next
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrayLabels {
    tooltip: &'static str,
    show: &'static str,
    reload: &'static str,
    about: &'static str,
    quit: &'static str,
}

impl TrayLabels {
    const fn for_locale(locale: TrayLocale) -> Self {
        match locale {
            TrayLocale::ZhCn => Self {
                tooltip: "Kiseki",
                show: "显示主窗口",
                reload: "重载配置",
                about: "关于",
                quit: "退出",
            },
            TrayLocale::ZhTw => Self {
                tooltip: "Kiseki",
                show: "顯示主視窗",
                reload: "重新載入設定",
                about: "關於",
                quit: "結束",
            },
            TrayLocale::En => Self {
                tooltip: "Kiseki",
                show: "Show Window",
                reload: "Reload Config",
                about: "About",
                quit: "Quit",
            },
            TrayLocale::Ja => Self {
                tooltip: "Kiseki",
                show: "ウィンドウを表示",
                reload: "設定を再読み込み",
                about: "Kiseki について",
                quit: "終了",
            },
            TrayLocale::Ko => Self {
                tooltip: "Kiseki",
                show: "창 표시",
                reload: "설정 다시 불러오기",
                about: "정보",
                quit: "종료",
            },
            TrayLocale::De => Self {
                tooltip: "Kiseki",
                show: "Fenster anzeigen",
                reload: "Konfiguration neu laden",
                about: "Über",
                quit: "Beenden",
            },
            TrayLocale::It => Self {
                tooltip: "Kiseki",
                show: "Mostra finestra",
                reload: "Ricarica configurazione",
                about: "Informazioni",
                quit: "Esci",
            },
            TrayLocale::Fr => Self {
                tooltip: "Kiseki",
                show: "Afficher la fenêtre",
                reload: "Recharger la configuration",
                about: "À propos",
                quit: "Quitter",
            },
            TrayLocale::Ar => Self {
                tooltip: "Kiseki",
                show: "إظهار النافذة",
                reload: "إعادة تحميل الإعدادات",
                about: "حول",
                quit: "خروج",
            },
            TrayLocale::Es => Self {
                tooltip: "Kiseki",
                show: "Mostrar ventana",
                reload: "Recargar configuración",
                about: "Acerca de",
                quit: "Salir",
            },
            TrayLocale::Ru => Self {
                tooltip: "Kiseki",
                show: "Показать окно",
                reload: "Перезагрузить конфигурацию",
                about: "О программе",
                quit: "Выход",
            },
            TrayLocale::Pt => Self {
                tooltip: "Kiseki",
                show: "Mostrar janela",
                reload: "Recarregar configuração",
                about: "Sobre",
                quit: "Sair",
            },
            TrayLocale::Sk => Self {
                tooltip: "Kiseki",
                show: "Zobraziť okno",
                reload: "Znova načítať nastavenia",
                about: "O aplikácii",
                quit: "Ukončiť",
            },
            TrayLocale::Uk => Self {
                tooltip: "Kiseki",
                show: "Показати вікно",
                reload: "Перезавантажити налаштування",
                about: "Про програму",
                quit: "Вихід",
            },
            TrayLocale::Sr => Self {
                tooltip: "Kiseki",
                show: "Прикажи прозор",
                reload: "Поново учитај подешавања",
                about: "О програму",
                quit: "Излаз",
            },
            TrayLocale::Tr => Self {
                tooltip: "Kiseki",
                show: "Pencereyi Göster",
                reload: "Yapılandırmayı Yenile",
                about: "Hakkında",
                quit: "Çıkış",
            },
            TrayLocale::He => Self {
                tooltip: "Kiseki",
                show: "הצג חלון",
                reload: "טען הגדרות מחדש",
                about: "אודות",
                quit: "יציאה",
            },
            TrayLocale::Th => Self {
                tooltip: "Kiseki",
                show: "แสดงหน้าต่าง",
                reload: "โหลดการตั้งค่าใหม่",
                about: "เกี่ยวกับ",
                quit: "ออก",
            },
            TrayLocale::Pl => Self {
                tooltip: "Kiseki",
                show: "Pokaż okno",
                reload: "Przeładuj konfigurację",
                about: "O programie",
                quit: "Zakończ",
            },
            TrayLocale::Id => Self {
                tooltip: "Kiseki",
                show: "Tampilkan Jendela",
                reload: "Muat Ulang Konfigurasi",
                about: "Tentang",
                quit: "Keluar",
            },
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

/// Pre-rendered 32px Kiseki icon used as the notification icon source.
/// Windows displays toast attribution icons at about 16px; feeding the 32px
/// source keeps that scaling at 2:1 instead of the 128px app icon's 8:1.
#[cfg(any(target_os = "windows", test))]
const EMBEDDED_NOTIFICATION_ICON_PNG: &[u8] =
    include_bytes!("../icons/32x32.png");

/// Previous 128px app icon source, retained only to recreate legacy toast icon
/// file names so Windows notification caches that still point at a deleted
/// pre-32px file find the refreshed icon again.
#[cfg(any(target_os = "windows", test))]
const LEGACY_APP_ICON_PNG: &[u8] = include_bytes!("../../public/app-icon.png");

/// Width of the low-alpha white rim added to the dedicated notification icon.
#[cfg(any(target_os = "windows", test))]
const TOAST_ICON_BORDER_PX: u32 = 2;

/// Legacy 128px icon rim width used by earlier builds.
#[cfg(any(target_os = "windows", test))]
const LEGACY_TOAST_ICON_BORDER_PX: u32 = 8;

#[cfg(any(target_os = "windows", test))]
fn toast_icon_border_px(width: u32, height: u32) -> u32 {
    TOAST_ICON_BORDER_PX.min(width / 8).min(height / 8)
}

#[cfg(any(target_os = "windows", test))]
fn build_icon_png_with_rim(
    source_png: &[u8],
    rim_px: u32,
    rim_alpha: u8,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    use image::ImageEncoder as _;

    let mut icon = image::load_from_memory_with_format(
        source_png,
        image::ImageFormat::Png,
    )?
    .to_rgba8();
    let (width, height) = icon.dimensions();
    let border = rim_px.min(width / 8).min(height / 8);
    if border > 0 {
        let right_start = width.saturating_sub(border);
        let bottom_start = height.saturating_sub(border);
        let border_rgba = [255u8, 255, 255, rim_alpha];
        for y in 0..height {
            for x in 0..width {
                if x < border
                    || y < border
                    || x >= right_start
                    || y >= bottom_start
                {
                    icon.put_pixel(x, y, image::Rgba(border_rgba));
                }
            }
        }
    }
    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    encoder.write_image(
        icon.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(out)
}

/// Build the dedicated notification icon from the pre-rendered 32px icon.
///
/// Windows 11 inspects border-pixel brightness (without accounting for alpha)
/// and auto-inverts dark toast attribution icons. Painting a near-invisible
/// alpha-1 white rim prevents that heuristic without adding a visible frame,
/// while keeping the bundled app/taskbar icons untouched.
#[cfg(any(target_os = "windows", test))]
fn build_notification_icon_png() -> Result<Vec<u8>, Box<dyn std::error::Error>>
{
    build_icon_png_with_rim(
        EMBEDDED_NOTIFICATION_ICON_PNG,
        toast_icon_border_px(32, 32),
        1,
    )
}

#[cfg(any(target_os = "windows", test))]
fn icon_hash_suffix(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    let digest = Sha256::digest(bytes);
    let mut suffix = String::with_capacity(16);
    for byte in digest.iter().take(8) {
        use std::fmt::Write as _;
        let _ = write!(suffix, "{byte:02x}");
    }
    suffix
}

/// Recreate the pre-32px content-hashed file names so Windows notification
/// icon caches pointing at the previously materialized files resolve again.
#[cfg(any(target_os = "windows", test))]
fn legacy_notification_icon_file_names() -> Vec<String> {
    let names = [1u8, 255u8];
    let mut out = Vec::new();
    for alpha in names {
        if let Ok(bytes) = build_icon_png_with_rim(
            LEGACY_APP_ICON_PNG,
            LEGACY_TOAST_ICON_BORDER_PX,
            alpha,
        ) {
            out.push(format!("toast_icon_{}.png", icon_hash_suffix(&bytes)));
        }
    }
    out
}

/// Overwrite every historical notification icon alias with the latest bytes so
/// Windows caches that resolved a previous `IconUri` path keep showing the
/// fresh icon instead of a missing file.
#[cfg(any(target_os = "windows", test))]
fn refresh_notification_icon_aliases(
    dir: &std::path::Path,
    current_name: &str,
    icon_bytes: &[u8],
) {
    let write_alias = |path: &std::path::Path| {
        if let Err(e) = std::fs::write(path, icon_bytes) {
            tracing::warn!(
                "failed to refresh notification icon alias at {}: {e}",
                path.display()
            );
        }
    };
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let is_legacy_family = name_str == "app_icon.png"
                || ((name_str.starts_with("toast_icon_")
                    || name_str.starts_with("app_icon_"))
                    && name_str.ends_with(".png"));
            if name_str != current_name && is_legacy_family {
                write_alias(&entry.path());
            }
        }
    }
    for legacy_name in legacy_notification_icon_file_names() {
        if legacy_name != current_name {
            write_alias(&dir.join(legacy_name));
        }
    }
}

/// Materialize the low-alpha-rim Kiseki toast icon under a content-hashed name
/// and refresh every historical alias with the same bytes.
///
/// A versioned name forces Windows to notice artwork changes, while refreshing
/// historical aliases keeps notification caches that still remember an older
/// `IconUri` path from rendering a missing-file placeholder.
#[cfg(any(target_os = "windows", test))]
fn materialize_notification_icon(
    dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    let icon_bytes = match build_notification_icon_png() {
        Ok(bytes) => bytes,
        Err(e) => {
            tracing::warn!("failed to build notification icon: {e}");
            return None;
        }
    };
    let suffix = icon_hash_suffix(&icon_bytes);
    let file_name = format!("toast_icon_{suffix}.png");
    let path = dir.join(&file_name);
    if let Err(e) = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&path, &icon_bytes))
    {
        tracing::warn!(
            "failed to materialize notification icon at {}: {e}",
            path.display()
        );
        return None;
    }
    refresh_notification_icon_aliases(dir, &file_name, &icon_bytes);
    Some(path)
}

/// On Windows, lazily ensure `HKCU\Software\Classes\AppUserModelId\{identifier}`
/// exists with `DisplayName` and optional `IconUri` once per process before the
/// first desktop notification is sent. This applies to both portable and
/// installed builds so the dedicated low-alpha-rim toast icon is used
/// regardless of how the app was packaged. `notify()` skips this helper when
/// `sync_notify_mode` is `off`, so `off` mode performs zero registry operations.
#[cfg(target_os = "windows")]
fn ensure_windows_aumid(app: &tauri::AppHandle) {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        let cfg = app.config();
        let identifier = cfg.identifier.as_str();
        let display_name = cfg.product_name.as_deref().unwrap_or("Kiseki");
        let data_dir = etlp_server::platform::data_dir();
        let icon_path =
            data_dir.as_deref().and_then(materialize_notification_icon);
        let icon_uri = icon_path
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());
        if let Err(e) =
            register_hkcu_aumid(identifier, display_name, icon_uri.as_deref())
        {
            tracing::warn!("windows AUMID registration failed: {e}");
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
    // Match the app icon's dark obsidian backdrop so the Windows settings
    // entry/tile does not fall back to a white icon background.
    const ICON_BACKGROUND: &str = "FF141415";
    if read_reg_sz(guard.0, "IconBackgroundColor").as_deref()
        != Some(ICON_BACKGROUND)
    {
        write_reg_sz(guard.0, "IconBackgroundColor", ICON_BACKGROUND)?;
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn ensure_windows_aumid(_app: &tauri::AppHandle) {}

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

#[cfg(any(target_os = "windows", test))]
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

/// Build the native Windows WinRT `ToastGeneric` XML for a formatted
/// notification.
///
/// Uses the clean N3 two-column `<group><subgroup>` layout (no duplicate
/// `appLogoOverride` app icon, no redundant action buttons, and a muted
/// `attribution` footer) when structured rows are present, or falls back to
/// plain `<text>` lines for ad-hoc notifications.
#[cfg(any(target_os = "windows", test))]
fn build_windows_toast_xml(
    title: &str,
    body: &str,
    rows: &[etlp_server::ToastRow],
    attribution: Option<&str>,
) -> String {
    use std::fmt::Write as _;

    let mut xml = String::with_capacity(256);
    xml.push_str("<toast><visual><binding template=\"ToastGeneric\">");
    let _ = write!(xml, "<text>{}</text>", escape_toast_xml(title));
    if rows.is_empty() {
        let _ = write!(xml, "<text>{}</text>", escape_toast_xml(body));
    } else {
        for row in rows {
            let label = if row.label.trim().is_empty() {
                " ".to_owned()
            } else {
                escape_toast_xml(&row.label)
            };
            let value = escape_toast_xml(&row.value);
            let _ = write!(
                xml,
                "<group>\
                 <subgroup hint-weight=\"26\"><text hint-style=\"captionSubtle\" hint-maxLines=\"1\">{label}</text></subgroup>\
                 <subgroup hint-weight=\"74\"><text hint-style=\"caption\" hint-maxLines=\"1\">{value}</text></subgroup>\
                 </group>",
            );
        }
    }
    if let Some(attr) = attribution.filter(|s| !s.trim().is_empty()) {
        let _ = write!(
            xml,
            "<text placement=\"attribution\">{}</text>",
            escape_toast_xml(attr),
        );
    }
    xml.push_str("</binding></visual></toast>");
    xml
}

#[cfg(target_os = "windows")]
#[derive(Clone, Copy)]
enum ToastClickAction {
    ShowOverview,
    RestoreMainWindow,
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn send_windows_clickable_toast(
    app: &tauri::AppHandle,
    title: &str,
    body: &str,
    rows: &[etlp_server::ToastRow],
    attribution: Option<&str>,
    dedup_group: Option<&str>,
    dedup_tag: Option<&str>,
    click_action: ToastClickAction,
) -> Result<(), (&'static str, windows::core::Error)> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{
        ToastDismissalReason, ToastDismissedEventArgs, ToastFailedEventArgs,
        ToastNotification, ToastNotificationManager,
    };
    use windows::core::{HSTRING, IInspectable};

    ensure_mta_alive();
    let _ro_guard = RoInitGuard::init_mta().map_err(|e| ("ro_init_mta", e))?;

    let xml = build_windows_toast_xml(title, body, rows, attribution);
    let doc = XmlDocument::new().map_err(|e| ("xml_document_new", e))?;
    doc.LoadXml(&HSTRING::from(xml))
        .map_err(|e| ("xml_load", e))?;

    let toast = ToastNotification::CreateToastNotification(&doc)
        .map_err(|e| ("create_toast", e))?;
    if let Some(group) = dedup_group.filter(|s| !s.trim().is_empty())
        && let Err(err) = toast.SetGroup(&HSTRING::from(group))
    {
        tracing::warn!(
            step = "set_group",
            group,
            error = %err,
            "windows toast SetGroup failed; continuing without group dedup"
        );
    }
    if let Some(tag) = dedup_tag.filter(|s| !s.trim().is_empty())
        && let Err(err) = toast.SetTag(&HSTRING::from(tag))
    {
        tracing::warn!(
            step = "set_tag",
            tag,
            error = %err,
            "windows toast SetTag failed; continuing without tag dedup"
        );
    }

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
                    match click_action {
                        ToastClickAction::ShowOverview => {
                            show_overview_page(&app_on_main);
                        }
                        ToastClickAction::RestoreMainWindow => {
                            show_main_window(&app_on_main);
                        }
                    }
                });
                Ok(())
            },
        );
    toast
        .Activated(&activate_handler)
        .map_err(|e| ("bind_activated", e))?;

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
    toast
        .Dismissed(&dismiss_handler)
        .map_err(|e| ("bind_dismissed", e))?;

    let fail_handler = TypedEventHandler::<
        ToastNotification,
        ToastFailedEventArgs,
    >::new(move |_, args| {
        let code = args
            .as_ref()
            .and_then(|a| a.ErrorCode().ok())
            .map(|hr| hr.0);
        tracing::warn!(
            toast_id,
            hresult = ?code,
            "windows toast Failed callback fired"
        );
        let _keep = remove_active_toast(toast_id);
        Ok(())
    });
    toast
        .Failed(&fail_handler)
        .map_err(|e| ("bind_failed", e))?;

    let aumid = HSTRING::from(app.config().identifier.as_str());
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&aumid)
        .map_err(|e| ("create_notifier", e))?;

    // Store before `Show` so immediate callbacks can cleanly find/remove it.
    store_active_toast(toast_id, toast.clone());
    if let Err(err) = notifier.Show(&toast) {
        drop(remove_active_toast(toast_id));
        return Err(("show_toast", err));
    }
    tracing::debug!(
        toast_id,
        rows = rows.len(),
        group = dedup_group.unwrap_or(""),
        tag = dedup_tag.unwrap_or(""),
        "windows toast dispatched"
    );
    Ok(())
}

fn should_register_windows_aumid(mode: etlp_config::SyncNotifyMode) -> bool {
    mode != etlp_config::SyncNotifyMode::Off
}

fn dispatch_notification_with<FReg, FSend>(
    mode: etlp_config::SyncNotifyMode,
    register_aumid: FReg,
    send: FSend,
) where
    FReg: FnOnce(),
    FSend: FnOnce(),
{
    if should_register_windows_aumid(mode) {
        register_aumid();
    }
    send();
}

fn close_tray_notice_copy(
    lang: etlp_server::NotifyLang,
) -> (&'static str, &'static str) {
    match lang {
        etlp_server::NotifyLang::ZhHans => {
            ("Kiseki 已收起至托盘", "后台运行中，点击托盘图标恢复")
        }
        etlp_server::NotifyLang::ZhHant => {
            ("Kiseki 已收起至系統列", "背景執行中，點擊系統列圖示恢復")
        }
        etlp_server::NotifyLang::En => (
            "Kiseki is in the tray",
            "Still running. Click tray icon to reopen.",
        ),
    }
}

fn run_close_tray_notice_in_dir<FExiting, FSend>(
    marker_dir: &std::path::Path,
    is_exiting: FExiting,
    send: FSend,
) -> bool
where
    FExiting: Fn() -> bool,
    FSend: FnOnce(),
{
    if is_exiting() {
        return false;
    }
    let marker = marker_dir.join(CLOSE_TRAY_NOTICE_MARKER);
    if marker.exists() {
        return false;
    }
    if is_exiting() {
        return false;
    }
    send();
    if let Err(e) = std::fs::create_dir_all(marker_dir) {
        tracing::warn!(
            path = %marker_dir.display(),
            error = %e,
            "create close-tray notice marker dir failed"
        );
    } else if let Err(e) = std::fs::write(&marker, b"1") {
        tracing::warn!(
            path = %marker.display(),
            error = %e,
            "write close-tray notice marker failed"
        );
    }
    true
}

fn notify_close_to_tray(app: &tauri::AppHandle) {
    let mode = current_sync_notify_mode(app);
    let (title, body) = close_tray_notice_copy(current_app_lang());
    dispatch_notification_with(
        mode,
        || ensure_windows_aumid(app),
        || {
            #[cfg(target_os = "windows")]
            {
                match send_windows_clickable_toast(
                    app,
                    title,
                    body,
                    &[],
                    None,
                    Some("kiseki-tray"),
                    Some("close-to-tray"),
                    ToastClickAction::RestoreMainWindow,
                ) {
                    Ok(()) => return,
                    Err((step, err)) => {
                        tracing::warn!(
                            step,
                            error = %err,
                            "close-to-tray windows toast failed; falling back to tauri_plugin_notification"
                        );
                    }
                }
            }
            use tauri_plugin_notification::NotificationExt as _;
            if let Err(err) =
                app.notification().builder().title(title).body(body).show()
            {
                tracing::warn!(
                    error = %err,
                    "close-to-tray fallback notification failed"
                );
            }
        },
    );
}

fn maybe_send_close_to_tray_notice(app: &tauri::AppHandle) {
    let Some(cfg_dir) = etlp_server::platform::config_dir() else {
        return;
    };
    let state = app.state::<GuiState>();
    run_close_tray_notice_in_dir(
        &cfg_dir,
        || state.is_app_exiting(),
        || notify_close_to_tray(app),
    );
}

/// Centralized programmatic application exit (tray quit, updater install).
/// Flushes any pending valid window geometry and marks `app_exiting` before
/// calling `app.exit(0)` so `CloseRequested` never hides to tray or emits the
/// close-to-tray notice.
pub(crate) fn request_app_exit(app: &tauri::AppHandle) {
    if let Some(saver) = app.try_state::<WindowStateSaver>() {
        saver.flush_now();
    }
    let state = app.state::<GuiState>();
    state.direct_replay_cancel.cancel();
    state.mark_app_exiting();
    app.exit(0);
}

/// Suppress duplicate OS notifications for `playback-failed` ONLY when the main
/// window exists, is visible, is not minimized, and holds foreground focus
/// (in which case the persistent global app shell delivers the in-app Toast).
pub(crate) const fn should_suppress_playback_os_notification(
    window_exists: bool,
    visible: bool,
    minimized: bool,
    focused: bool,
) -> bool {
    window_exists && visible && !minimized && focused
}

fn resolve_silent_start(
    initial_config: Option<&etlp_config::Config>,
    is_autostart: bool,
    is_explicit_silent: bool,
) -> bool {
    let silent_start_pref = initial_config
        .map(|c| c.gui.silent_start)
        .unwrap_or_else(|| etlp_config::GuiSection::default().silent_start);
    is_explicit_silent || (is_autostart && silent_start_pref)
}

/// Show a best-effort system notification using an already-read mode, so the
/// AUMID-registration decision and the sync-body formatting observe the same
/// mode snapshot. Failures are logged and fall back to `tauri-plugin-notification`
/// so notification problems never affect the app.
fn notify_formatted_with_mode(
    app: &tauri::AppHandle,
    formatted: &etlp_server::FormattedNotification,
    mode: etlp_config::SyncNotifyMode,
) {
    if should_register_windows_aumid(mode) {
        ensure_windows_aumid(app);
    }
    #[cfg(target_os = "windows")]
    {
        match send_windows_clickable_toast(
            app,
            &formatted.title,
            &formatted.body,
            &formatted.rows,
            Some(formatted.attribution.as_str()),
            Some(formatted.dedup_group.as_str()),
            Some(formatted.dedup_tag.as_str()),
            ToastClickAction::ShowOverview,
        ) {
            Ok(()) => return,
            Err((step, err)) => {
                tracing::warn!(
                    step,
                    error = %err,
                    "windows clickable toast failed; falling back to tauri_plugin_notification"
                );
            }
        }
    }
    use tauri_plugin_notification::NotificationExt as _;
    if let Err(err) = app
        .notification()
        .builder()
        .title(&formatted.title)
        .body(&formatted.body)
        .show()
    {
        tracing::warn!(
            error = %err,
            "fallback desktop notification failed"
        );
    }
}

/// Show a best-effort plain-text system notification using an already-read mode.
#[allow(dead_code)]
fn notify_with_mode(
    app: &tauri::AppHandle,
    title: &str,
    body: &str,
    mode: etlp_config::SyncNotifyMode,
) {
    if should_register_windows_aumid(mode) {
        ensure_windows_aumid(app);
    }
    #[cfg(target_os = "windows")]
    {
        match send_windows_clickable_toast(
            app,
            title,
            body,
            &[],
            None,
            None,
            None,
            ToastClickAction::ShowOverview,
        ) {
            Ok(()) => return,
            Err((step, err)) => {
                tracing::warn!(
                    step,
                    error = %err,
                    "windows clickable toast failed; falling back to tauri_plugin_notification"
                );
            }
        }
    }
    use tauri_plugin_notification::NotificationExt as _;
    if let Err(err) =
        app.notification().builder().title(title).body(body).show()
    {
        tracing::warn!(
            error = %err,
            "fallback desktop notification failed"
        );
    }
}

/// Show a best-effort system notification. Failures (e.g. permissions denied)
/// are ignored so notification problems never affect the app.
fn notify(app: &tauri::AppHandle, title: &str, body: &str) {
    let mode = current_sync_notify_mode(app);
    notify_with_mode(app, title, body, mode);
}

/// Localized title/body for a playback failure OS notification.
fn playback_notification_text(
    error: &commands::PlaybackErrorDto,
) -> (String, String) {
    playback_notification_text_for_lang(error, current_app_lang())
}

fn playback_notification_text_for_lang(
    error: &commands::PlaybackErrorDto,
    lang: etlp_server::NotifyLang,
) -> (String, String) {
    let title = lang
        .pick(
            "Kiseki · 播放失败",
            "Kiseki · 播放失敗",
            "Kiseki · Playback failed",
        )
        .to_owned();
    let reason = match (lang, error.code.as_str()) {
        (etlp_server::NotifyLang::ZhHans, "player_missing") => {
            "未找到播放器：请检查设置中的播放器路径或 PATH"
        }
        (etlp_server::NotifyLang::ZhHant, "player_missing") => {
            "找不到播放器：請檢查設定中的播放器路徑或 PATH"
        }
        (etlp_server::NotifyLang::En, "player_missing") => {
            "Player not found: check the player path or PATH in Settings"
        }
        (etlp_server::NotifyLang::ZhHans, "player_spawn_failed") => {
            "播放器启动失败：请检查播放器路径是否正确、是否有执行权限"
        }
        (etlp_server::NotifyLang::ZhHant, "player_spawn_failed") => {
            "播放器啟動失敗：請檢查播放器路徑是否正確、是否有執行權限"
        }
        (etlp_server::NotifyLang::En, "player_spawn_failed") => {
            "Player failed to launch: check the player path and execute permission"
        }
        (
            etlp_server::NotifyLang::ZhHans,
            "player_endpoint_in_use" | "player_endpoint_owner_mismatch",
        ) => "播放器 IPC 端点已被占用或无法验证",
        (
            etlp_server::NotifyLang::ZhHant,
            "player_endpoint_in_use" | "player_endpoint_owner_mismatch",
        ) => "播放器 IPC 端點已被佔用或無法驗證",
        (
            etlp_server::NotifyLang::En,
            "player_endpoint_in_use" | "player_endpoint_owner_mismatch",
        ) => "The player IPC endpoint is in use or could not be verified",
        (
            etlp_server::NotifyLang::ZhHans,
            "player_exited_early" | "player_exited",
        ) => "播放器启动后立即退出",
        (
            etlp_server::NotifyLang::ZhHant,
            "player_exited_early" | "player_exited",
        ) => "播放器啟動後立即結束",
        (
            etlp_server::NotifyLang::En,
            "player_exited_early" | "player_exited",
        ) => "The player exited immediately",
        (etlp_server::NotifyLang::ZhHans, "playback_parse_failed") => {
            "播放信息解析失败：请检查媒体服务器响应或网络"
        }
        (etlp_server::NotifyLang::ZhHant, "playback_parse_failed") => {
            "播放資訊解析失敗：請檢查媒體伺服器回應或網路"
        }
        (etlp_server::NotifyLang::En, "playback_parse_failed") => {
            "Failed to parse playback information: check the media server response or network"
        }
        (etlp_server::NotifyLang::ZhHans, "media_token_required") => {
            "远程播放需要配置媒体令牌"
        }
        (etlp_server::NotifyLang::ZhHant, "media_token_required") => {
            "遠端播放需要設定媒體權杖"
        }
        (etlp_server::NotifyLang::En, "media_token_required") => {
            "Remote playback requires a media token"
        }
        _ => error.reason.as_str(),
    };
    let item_name = if error.item_title.trim().is_empty() {
        lang.pick("未知条目", "未知條目", "Unknown item").to_owned()
    } else {
        error.item_title.clone()
    };
    let item = match error.episode {
        Some(episode) => format!("{item_name} · E{episode}"),
        None => item_name,
    };
    let body = match lang {
        etlp_server::NotifyLang::ZhHans | etlp_server::NotifyLang::ZhHant => {
            format!("{item}：{reason}")
        }
        etlp_server::NotifyLang::En => format!("{item}: {reason}"),
    };
    (title, body)
}

/// Argument passed when the OS launches Kiseki at login.
#[cfg(target_os = "windows")]
const AUTOSTART_LAUNCH_ARG: &str = "--autostart";

/// Format the Windows `Run` registry command line for an executable and args.
///
/// The executable path is always wrapped in quotes so install locations with
/// spaces (e.g. `C:\Program Files\Kiseki\Kiseki.exe`) are parsed correctly by
/// Windows at logon. `auto-launch` 0.5.0 writes the path unquoted.
#[cfg(any(target_os = "windows", test))]
fn windows_autostart_command(exe: &std::path::Path, args: &[&str]) -> String {
    let exe = format!("\"{}\"", exe.display());
    if args.is_empty() {
        exe
    } else {
        format!("{exe} {}", args.join(" "))
    }
}

/// Enable OS autostart. On Windows the plugin's unquoted `Run` value (and its
/// Task Manager `StartupApproved` bookkeeping) is overwritten with a correctly
/// quoted command line. Other platforms keep the plugin behaviour.
#[cfg(target_os = "windows")]
pub(crate) fn enable_autostart(app: &tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt as _;
    app.autolaunch()
        .enable()
        .map_err(|e| format!("enable autostart: {e}"))?;
    let result = (|| {
        let exe = std::env::current_exe()
            .map_err(|e| format!("resolve current exe: {e}"))?;
        let app_name = app.package_info().name.clone();
        write_windows_autostart_run_value(
            &app_name,
            &exe,
            &[AUTOSTART_LAUNCH_ARG],
        )
    })();
    if result.is_err() {
        let _ = app.autolaunch().disable();
    }
    result
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn enable_autostart(app: &tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt as _;
    app.autolaunch()
        .enable()
        .map_err(|e| format!("enable autostart: {e}"))
}

/// Disable OS autostart using the same value name the plugin registered.
pub(crate) fn disable_autostart(app: &tauri::AppHandle) -> Result<(), String> {
    use tauri_plugin_autostart::ManagerExt as _;
    app.autolaunch()
        .disable()
        .map_err(|e| format!("disable autostart: {e}"))
}

/// Query the OS autostart registration directly.
pub(crate) fn is_autostart_enabled(
    app: &tauri::AppHandle,
) -> Result<bool, String> {
    use tauri_plugin_autostart::ManagerExt as _;
    app.autolaunch()
        .is_enabled()
        .map_err(|e| format!("query autostart: {e}"))
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn write_windows_autostart_run_value(
    app_name: &str,
    exe: &std::path::Path,
    args: &[&str],
) -> Result<(), String> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RegCloseKey,
        RegOpenKeyExW, RegSetValueExW,
    };
    use windows::core::{PCWSTR, w};

    let name_wide: Vec<u16> =
        app_name.encode_utf16().chain(std::iter::once(0)).collect();
    let command = windows_autostart_command(exe, args);
    let cmd_wide: Vec<u16> =
        command.encode_utf16().chain(std::iter::once(0)).collect();
    let cmd_bytes: Vec<u8> =
        cmd_wide.iter().flat_map(|u| u.to_ne_bytes()).collect();

    let mut hkey = HKEY::default();
    // SAFETY: opening HKCU Run key for writing a REG_SZ value.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if opened.is_err() {
        return Err(format!("open HKCU Run key: {opened:?}"));
    }
    // SAFETY: hkey is valid; the name and UTF-16 command bytes live for the
    // duration of the call.
    let status = unsafe {
        RegSetValueExW(
            hkey,
            PCWSTR(name_wide.as_ptr()),
            Some(0),
            REG_SZ,
            Some(&cmd_bytes),
        )
    };
    // SAFETY: closing handle opened above.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if status.is_ok() {
        Ok(())
    } else {
        Err(format!("set HKCU Run\\{app_name}: {status:?}"))
    }
}

/// On Windows, re-register the autostart entry to keep the exe path and
/// `--autostart` argument up to date in the registry Run key (with quotes).
///
/// `tauri-plugin-autostart` stores the exe path and args in the registry when
/// `enable()` is called. Re-calling `enable()` keeps the stored path and
/// args in sync with the current build. No-op on non-Windows builds.
#[cfg(target_os = "windows")]
fn refresh_portable_autostart(app: &tauri::AppHandle) {
    if let Ok(true) = is_autostart_enabled(app)
        && let Err(e) = enable_autostart(app)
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
    if legacy_pref
        && !is_autostart_enabled(app).unwrap_or(false)
        && let Err(e) = enable_autostart(app)
    {
        eprintln!("[etlp] autostart migrate enable failed: {e}");
    }

    // 2. Remove any stale login item the AppleScript backend left behind.
    if let Err(e) = remove_legacy_login_item() {
        eprintln!("[etlp] autostart legacy login-item cleanup failed: {e}");
        let (title, body) = match current_app_lang() {
            etlp_server::NotifyLang::ZhHans => (
                "开机自启方式已更新",
                "若“系统设置 → 通用 → 登录项”中仍残留 Genshin 项，请手动移除。",
            ),
            etlp_server::NotifyLang::ZhHant => (
                "開機自啟方式已更新",
                "若「系統設定 → 一般 → 登入項目」中仍殘留 Genshin 項目，請手動移除。",
            ),
            etlp_server::NotifyLang::En => (
                "Launch-at-login updated",
                "If a stale \"Genshin\" entry remains under System Settings → \
                 General → Login Items, please remove it manually.",
            ),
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

const KISEKI_AUTOSTART_MIGRATED_MARKER: &str = ".autostart_kiseki_migrated";
const KISEKI_INHERIT_AUTOSTART_MARKER: &str = ".inherit_autostart";

/// One-time cross-brand autostart takeover from legacy `Genshin` / `etlp`
/// registrations to `Kiseki` across Windows (NSIS & Portable), macOS, and Linux.
///
/// Uses `etlp_server::platform::config_dir()` (`<exe_dir>\config` in Windows
/// Portable mode, `%APPDATA%\kiseki` / `~/.config/kiseki` in installed mode).
///
/// Always enables Kiseki autostart FIRST and confirms success before removing
/// legacy OS entries so a failed enable never silently drops user autostart.
fn migrate_kiseki_autostart(app: &tauri::AppHandle) {
    let Some(cfg_dir) = etlp_server::platform::config_dir() else {
        return;
    };
    migrate_kiseki_autostart_in_dir(
        &cfg_dir,
        has_legacy_kiseki_autostart,
        || enable_autostart(app),
        remove_legacy_kiseki_autostart,
    );
}

fn migrate_kiseki_autostart_in_dir<FDetect, FEnable, FRemove>(
    cfg_dir: &std::path::Path,
    detect_legacy_os: FDetect,
    enable_kiseki: FEnable,
    remove_legacy_os: FRemove,
) where
    FDetect: FnOnce() -> bool,
    FEnable: FnOnce() -> Result<(), String>,
    FRemove: FnOnce() -> Result<(), String>,
{
    let marker = cfg_dir.join(KISEKI_AUTOSTART_MIGRATED_MARKER);
    if marker.exists() {
        return;
    }

    if let Err(e) = std::fs::create_dir_all(cfg_dir) {
        eprintln!("[kiseki] autostart migration mkdir failed: {e}");
        return;
    }

    let inherit_marker = cfg_dir.join(KISEKI_INHERIT_AUTOSTART_MARKER);
    let had_inherit_marker = inherit_marker.exists();
    let had_legacy_os_entry = detect_legacy_os();

    let mut migration_complete = true;
    if had_inherit_marker || had_legacy_os_entry {
        match enable_kiseki() {
            Ok(()) => {
                if had_legacy_os_entry && let Err(e) = remove_legacy_os() {
                    eprintln!("[kiseki] legacy autostart cleanup failed: {e}");
                    // Retry cleanup on next launch (enable_kiseki is idempotent).
                    migration_complete = false;
                }
                if had_inherit_marker {
                    let _ = std::fs::remove_file(&inherit_marker);
                }
            }
            Err(e) => {
                eprintln!("[kiseki] autostart takeover enable failed: {e}");
                migration_complete = false;
            }
        }
    }

    if migration_complete && let Err(e) = std::fs::write(&marker, b"1") {
        eprintln!("[kiseki] autostart migration marker write failed: {e}");
    }
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn has_legacy_kiseki_autostart() -> bool {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegOpenKeyExW,
        RegQueryValueExW,
    };
    use windows::core::w;

    let mut hkey = HKEY::default();
    // SAFETY: opening HKCU Run key read-only with static wide literals.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if opened.is_err() {
        return false;
    }

    let mut byte_len: u32 = 0;
    // SAFETY: probing existence of legacy "Genshin" Run value on valid hkey.
    let status = unsafe {
        RegQueryValueExW(
            hkey,
            w!("Genshin"),
            None,
            None,
            None,
            Some(&mut byte_len),
        )
    };
    // SAFETY: closing handle opened above.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    status.is_ok()
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn remove_legacy_kiseki_autostart() -> Result<(), String> {
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, RegCloseKey, RegDeleteValueW,
        RegOpenKeyExW,
    };
    use windows::core::w;

    let mut hkey = HKEY::default();
    // SAFETY: opening HKCU Run key for deleting legacy "Genshin" value.
    let opened = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
            Some(0),
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if opened.is_err() {
        return Err(format!("open HKCU Run key: {opened:?}"));
    }

    // SAFETY: deleting legacy "Genshin" Run value on valid hkey.
    let status = unsafe { RegDeleteValueW(hkey, w!("Genshin")) };
    // SAFETY: closing handle opened above.
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if status.is_ok() || status == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("delete HKCU Run\\Genshin: {status:?}"))
    }
}

#[cfg(target_os = "macos")]
fn legacy_macos_launch_agents() -> Vec<std::path::PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let dir = home.join("Library").join("LaunchAgents");
    ["Genshin.plist", "com.pilipili.etlp.plist", "etlp.plist"]
        .into_iter()
        .map(|name| dir.join(name))
        .filter(|p| p.exists())
        .collect()
}

#[cfg(target_os = "macos")]
fn has_legacy_kiseki_autostart() -> bool {
    !legacy_macos_launch_agents().is_empty()
}

#[cfg(target_os = "macos")]
fn remove_legacy_kiseki_autostart() -> Result<(), String> {
    let mut first_err: Option<String> = None;
    for plist in legacy_macos_launch_agents() {
        let _ = std::process::Command::new("launchctl")
            .arg("unload")
            .arg(&plist)
            .status();
        if let Err(e) = std::fs::remove_file(&plist)
            && first_err.is_none()
        {
            first_err = Some(format!("remove {}: {e}", plist.display()));
        }
    }
    let _ = remove_legacy_login_item();
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(target_os = "linux")]
fn legacy_linux_autostart_files() -> Vec<std::path::PathBuf> {
    // `auto-launch` 0.5 hardcodes `~/.config/autostart` and ignores
    // `XDG_CONFIG_HOME`, so scan both `~/.config/autostart` and
    // `$XDG_CONFIG_HOME/autostart` (deduplicated).
    let mut dirs_to_check = Vec::new();
    if let Some(home) = dirs::home_dir() {
        dirs_to_check.push(home.join(".config").join("autostart"));
    }
    if let Some(cfg_base) = dirs::config_dir() {
        let xdg_dir = cfg_base.join("autostart");
        if !dirs_to_check.contains(&xdg_dir) {
            dirs_to_check.push(xdg_dir);
        }
    }
    let mut found = Vec::new();
    for dir in dirs_to_check {
        for name in [
            "Genshin.desktop",
            "etlp.desktop",
            "com.pilipili.etlp.desktop",
        ] {
            let candidate = dir.join(name);
            if candidate.exists() && !found.contains(&candidate) {
                found.push(candidate);
            }
        }
    }
    found
}

#[cfg(target_os = "linux")]
fn has_legacy_kiseki_autostart() -> bool {
    !legacy_linux_autostart_files().is_empty()
}

#[cfg(target_os = "linux")]
fn remove_legacy_kiseki_autostart() -> Result<(), String> {
    let mut first_err: Option<String> = None;
    for desktop in legacy_linux_autostart_files() {
        if let Err(e) = std::fs::remove_file(&desktop)
            && first_err.is_none()
        {
            first_err = Some(format!("remove {}: {e}", desktop.display()));
        }
    }
    match first_err {
        Some(e) => Err(e),
        None => Ok(()),
    }
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
)))]
fn has_legacy_kiseki_autostart() -> bool {
    false
}

#[cfg(not(any(
    target_os = "windows",
    target_os = "macos",
    target_os = "linux"
)))]
fn remove_legacy_kiseki_autostart() -> Result<(), String> {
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

    #[cfg(target_os = "windows")]
    let builder = builder.additional_browser_args(
        webview_memory::WINDOWS_ADDITIONAL_BROWSER_ARGS,
    );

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

    webview_memory::on_window_created(&window);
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
    apply_window_material(&window, "classic", None);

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
        webview_memory::on_window_shown(app);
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
                        trim_idle_working_set();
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

#[cfg(target_os = "windows")]
fn trim_idle_working_set() {
    use windows::Win32::System::Threading::{
        GetCurrentProcess, SetProcessWorkingSetSize,
    };

    // SAFETY: `GetCurrentProcess()` returns the pseudo-handle for the current
    // process, and passing `usize::MAX` (`(SIZE_T)-1`) for both limits is the
    // documented Win32 hint asking the memory manager to trim idle pages from
    // the working set without altering hard quotas.
    let res = unsafe {
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX)
    };
    if let Err(e) = res {
        tracing::debug!(error = %e, "idle working set trim skipped");
    }
}

#[cfg(not(target_os = "windows"))]
fn trim_idle_working_set() {}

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
    let path = window_state_path(app);
    let Some(state) = read_window_state(app) else {
        if let (Some(p), Some(saver)) =
            (path, app.try_state::<WindowStateSaver>())
        {
            saver.set_path(p);
        }
        let _ = window.set_size(LogicalSize::new(
            DEFAULT_WINDOW_WIDTH,
            DEFAULT_WINDOW_HEIGHT,
        ));
        return;
    };

    if let (Some(p), Some(saver)) = (path, app.try_state::<WindowStateSaver>())
    {
        saver.seed(p, state);
    }

    let width = state.width.max(MIN_PERSIST_WIDTH);
    let height = state.height.max(MIN_PERSIST_HEIGHT);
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

fn capture_valid_window_state(window: &tauri::Window) -> Option<WindowState> {
    let minimized = window.is_minimized().unwrap_or(false);
    let maximized = window.is_maximized().unwrap_or(false);
    let size = window.inner_size().ok()?;
    let pos = window.outer_position().ok().map(|p| (p.x, p.y));
    filter_valid_window_state(
        minimized,
        maximized,
        size.width,
        size.height,
        pos,
    )
}

fn schedule_window_state_save(window: &tauri::Window) {
    let app = window.app_handle();
    let Some(state) = capture_valid_window_state(window) else {
        return;
    };
    let Some(saver) = app.try_state::<WindowStateSaver>() else {
        return;
    };
    let path = window_state_path(app);
    let Some(epoch) = saver.record(path, state) else {
        return;
    };
    let app_handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(
            WINDOW_STATE_DEBOUNCE_MS,
        ))
        .await;
        drop(tauri::async_runtime::spawn_blocking(move || {
            if let Some(saver) = app_handle.try_state::<WindowStateSaver>() {
                saver.flush_if_epoch(epoch);
            }
        }));
    });
}

fn flush_window_state_now(window: &tauri::Window) {
    let app = window.app_handle();
    let Some(saver) = app.try_state::<WindowStateSaver>() else {
        return;
    };
    if let Some(state) = capture_valid_window_state(window) {
        let _ = saver.record(window_state_path(app), state);
    }
    saver.flush_now();
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn window_material_color(style: &str, light: bool) -> tauri::window::Color {
    if light {
        match style {
            "kiseki" => tauri::window::Color(247, 246, 241, 255),
            "classic" => tauri::window::Color(248, 248, 248, 255),
            "charcoal" => tauri::window::Color(244, 244, 243, 255),
            "slate" => tauri::window::Color(243, 245, 248, 255),
            "vesper" => tauri::window::Color(248, 246, 242, 255),
            "github-dark" => tauri::window::Color(255, 255, 255, 255),
            "vscode" => tauri::window::Color(248, 248, 248, 255),
            "one-dark" => tauri::window::Color(248, 249, 251, 255),
            "tokyo-night" => tauri::window::Color(243, 244, 248, 255),
            "catppuccin" => tauri::window::Color(239, 241, 245, 255),
            "dracula" => tauri::window::Color(248, 247, 251, 255),
            "everforest" => tauri::window::Color(247, 244, 232, 255),
            "nord" => tauri::window::Color(236, 239, 244, 255),
            _ => tauri::window::Color(248, 248, 248, 255),
        }
    } else {
        match style {
            "kiseki" => tauri::window::Color(16, 16, 15, 255),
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
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn apply_window_material(
    window: &tauri::WebviewWindow,
    style: &str,
    mode: Option<&str>,
) {
    // Keep the native window opaque (alpha = 255) on all styles so WebView2
    // stays on its opaque compositing fast path; sync the base color to match
    // the active flat theme.
    let color = window_material_color(style, mode == Some("light"));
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
fn apply_window_material(
    _window: &tauri::WebviewWindow,
    _style: &str,
    _mode: Option<&str>,
) {
}

#[tauri::command]
fn set_window_visual_style(
    app: tauri::AppHandle,
    style: String,
    mode: Option<String>,
) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW_LABEL) {
        apply_window_material(&window, &style, mode.as_deref());
    }
}

#[tauri::command]
fn set_app_language(app: tauri::AppHandle, lang: String) {
    let _ = apply_app_language(&app, &lang);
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

    // Losslessly migrate legacy non-portable `etlp` config and data directories
    // into `kiseki` BEFORE creating any directories, opening logs, or reading
    // config. No-op in Windows Portable mode.
    etlp_server::platform::migrate_legacy_etlp_dirs();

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
    let silent_start = resolve_silent_start(
        initial_config.as_ref(),
        is_autostart,
        is_explicit_silent,
    );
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
        masker.set_users(&[
            &cfg.bangumi.username,
            &cfg.trakt.user_name,
            cfg.dev.http_server_token.as_deref().unwrap_or("").trim(),
        ]);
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
        // Restore persisted recent-sync history before the window mounts so the
        // Overview list is populated on the very first render.
        let restored = commands::load_recent_syncs_on_startup(&s);
        eprintln!("[etlp] restored {restored} recent sync record(s)");
        s
    };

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
        .manage(WindowStateSaver::default())
        .setup(move |app| {
            // Load persisted app language before building the tray menu or
            // running startup notifications so silent-start honours the user's
            // chosen in-app language without needing a WebView.
            let initial_locale = init_app_language(app.handle());
            let labels = TrayLabels::for_locale(initial_locale);
            // Migrate the legacy AppleScript launch-at-login backend to
            // LaunchAgent (best-effort, runs once). LaunchAgent reports its own
            // state reliably, so afterwards the OS registration is the single
            // source of truth and there is no per-startup reconcile.
            migrate_autostart(app.handle(), want_autostart);

            // One-time cross-brand autostart takeover from legacy `Genshin` /
            // `etlp` entries to `Kiseki` (covers Windows NSIS & Portable,
            // macOS LaunchAgent, and Linux autostart desktop entries).
            migrate_kiseki_autostart(app.handle());

            // Keep the portable autostart registry entry pointing at the
            // current exe location (no-op on non-Windows / non-portable).
            refresh_portable_autostart(app.handle());

            // ── Sync result notification & in-memory history consumer ─────────
            let (sync_tx, mut sync_rx) = tokio::sync::mpsc::unbounded_channel::<
                etlp_server::SyncBatchSummary,
            >();
            {
                let state = app.state::<GuiState>();
                if let Ok(mut slot) = state.sync_notify_tx.lock() {
                    *slot = Some(sync_tx);
                }
            }
            let notify_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Some(batch) = sync_rx.recv().await {
                    let actionable = batch.retain_actionable();
                    if actionable.is_empty() {
                        continue;
                    }
                    let gui_state = notify_app.state::<GuiState>();
                    commands::push_recent_syncs(gui_state.inner(), &actionable);
                    let mode = current_sync_notify_mode(&notify_app);
                    if let Some(formatted) =
                        etlp_server::sync_notify::format_notification_with_lang(
                            &actionable,
                            mode,
                            current_app_lang(),
                        )
                    {
                        let app_handle = notify_app.clone();
                        drop(tauri::async_runtime::spawn_blocking(move || {
                            notify_formatted_with_mode(
                                &app_handle,
                                &formatted,
                                mode,
                            );
                        }));
                    }
                }
            });

            // ── Playback failure notification & Overview history consumer ─────
            let (playback_tx, mut playback_rx) =
                tokio::sync::mpsc::unbounded_channel::<
                    etlp_server::PlaybackFailure,
                >();
            {
                let state = app.state::<GuiState>();
                if let Ok(mut slot) = state.playback_notify_tx.lock() {
                    *slot = Some(playback_tx);
                }
            }
            let playback_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                while let Some(failure) = playback_rx.recv().await {
                    let gui_state = playback_app.state::<GuiState>();
                    let dto = commands::push_playback_error(
                        gui_state.inner(),
                        failure,
                    );
                    if let Err(e) = playback_app.emit("playback-failed", &dto) {
                        tracing::debug!(error = %e, "emit playback-failed");
                    }
                    let suppress_os = match playback_app
                        .get_webview_window("main")
                    {
                        Some(win) => should_suppress_playback_os_notification(
                            true,
                            win.is_visible().unwrap_or(false),
                            win.is_minimized().unwrap_or(true),
                            win.is_focused().unwrap_or(false),
                        ),
                        None => false,
                    };
                    if suppress_os {
                        tracing::debug!(
                            "suppressing duplicate OS playback-failed notification while main window is focused"
                        );
                        continue;
                    }
                    let (title, body) = playback_notification_text(&dto);
                    let app_handle = playback_app.clone();
                    drop(tauri::async_runtime::spawn_blocking(move || {
                        // Playback failures are independent of `[gui].sync_notify_mode`:
                        // register the Windows AUMID so the OS toast still fires reliably
                        // even if sync notifications have always been set to `off`.
                        notify_with_mode(
                            &app_handle,
                            &title,
                            &body,
                            etlp_config::SyncNotifyMode::FailureOnly,
                        );
                    }));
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
                    "quit" => request_app_exit(app),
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

            // Periodic WebView2 memory-target reevaluation (1 s, Windows
            // only) so the focused-idle threshold triggers without a frontend
            // timer.
            webview_memory::spawn_monitor(app.handle().clone());

            // On silent start, keep the app in the tray without creating any
            // WebView window so WebView2/WebKit processes are never spawned
            // until the user explicitly opens the UI.
            if silent_start {
                set_dock_visible(app.handle(), false);
            } else {
                show_main_window(app.handle());
            }

            // Background startup update check, independent of WebView lifetime
            // and silent-start state. Result is stored in GuiState and pushed
            // to the frontend when a newer release is found.
            let update_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                commands::run_startup_update_check(update_app).await;
            });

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
                            let body = match current_app_lang() {
                                etlp_server::NotifyLang::ZhHans => {
                                    format!("服务启动失败：{e}")
                                }
                                etlp_server::NotifyLang::ZhHant => {
                                    format!("服務啟動失敗：{e}")
                                }
                                etlp_server::NotifyLang::En => {
                                    format!("Failed to start service: {e}")
                                }
                            };
                            let notify_handle = app_handle.clone();
                            drop(tauri::async_runtime::spawn_blocking(
                                move || {
                                    notify(&notify_handle, "Kiseki", &body);
                                },
                            ));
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
            commands::start_window_drag,
            commands::get_config,
            commands::update_config_field,
            commands::update_proxy_url,
            commands::reload_config,
            commands::open_config_folder,
            commands::edit_config,
            commands::refresh_bangumi_auth,
            commands::test_trakt_auth,
            commands::test_bangumi_auth,
            commands::test_bangumi_credentials,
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
            commands::get_startup_update,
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
            commands::get_recent_syncs_page,
            commands::clear_recent_syncs,
            commands::query_timeline_session_availability,
            commands::clear_media_server_sessions,
            commands::trigger_timeline_direct_replay,
            commands::get_recent_playback_errors,
            commands::clear_recent_playback_errors,
            commands::start_trakt_device_auth,
            commands::cancel_trakt_device_auth,
            commands::get_trakt_account_status,
            commands::fetch_trakt_username,
            commands::switch_trakt_to_builtin,
            commands::build_sync_diagnostic_markdown,
            commands::get_onboarding_state,
            commands::complete_onboarding,
            commands::detect_players,
            set_window_visual_style,
            set_app_language,
            webview_memory::report_ui_activity,
        ])
        .on_window_event(|window, event| {
            match event {
                WindowEvent::Resized(_)
                | WindowEvent::Moved(_)
                | WindowEvent::ScaleFactorChanged { .. } => {
                    schedule_window_state_save(window);
                }

                WindowEvent::CloseRequested { api, .. } => {
                    let app_handle = window.app_handle();
                    let state = app_handle.state::<GuiState>();
                    if state.is_app_exiting() {
                        // Programmatic quit or update installer exit: flush any
                        // cached valid geometry and let the window close
                        // without hiding to tray or dispatching the notice.
                        flush_window_state_now(window);
                        return;
                    }
                    // Closing the window hides it immediately for instant
                    // reopen during the grace period, then destroys the WebView
                    // after 60s of inactivity so the tray process stays tiny.
                    flush_window_state_now(window);
                    let _ = window.hide();
                    webview_memory::on_window_hidden(app_handle);
                    set_dock_visible(app_handle, false);
                    // Hiding the window must not abort an in-flight Trakt
                    // device-code login: the background poll continues until
                    // authorized, expired, or explicitly cancelled.
                    api.prevent_close();
                    schedule_window_destroy(app_handle);

                    // Non-blocking one-shot close-to-tray notice: claim the
                    // atomic in-memory gate before offloading marker check +
                    // toast dispatch so the UI thread never touches disk and
                    // rapid close/reopen/close cannot duplicate notifications.
                    if state.try_claim_close_tray_notice() {
                        let notify_app = app_handle.clone();
                        drop(tauri::async_runtime::spawn_blocking(move || {
                            maybe_send_close_to_tray_notice(&notify_app);
                        }));
                    }
                }

                WindowEvent::Destroyed => {
                    webview_memory::on_window_destroyed();
                    let state = window.app_handle().state::<GuiState>();
                    state.mark_main_window_not_ready();
                    // The WebView is gone, but the Trakt device-auth poll (if
                    // any) intentionally keeps running in the background until
                    // it completes, expires, or is explicitly cancelled.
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

#[cfg(test)]
mod autostart_migration_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn windows_autostart_command_quotes_exe_path_with_spaces() {
        let spaced =
            std::path::Path::new(r"C:\Program Files\Kiseki\Kiseki.exe");
        assert_eq!(
            windows_autostart_command(spaced, &["--autostart"]),
            r#""C:\Program Files\Kiseki\Kiseki.exe" --autostart"#
        );

        let plain = std::path::Path::new(r"C:\Kiseki\Kiseki.exe");
        assert_eq!(
            windows_autostart_command(plain, &[]),
            r#""C:\Kiseki\Kiseki.exe""#
        );
    }

    #[test]
    fn portable_config_dir_takes_over_legacy_run_key_and_writes_marker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let portable_cfg = dir.path().join("config");
        let enabled = Cell::new(false);
        let removed = Cell::new(false);

        migrate_kiseki_autostart_in_dir(
            &portable_cfg,
            || true,
            || {
                enabled.set(true);
                Ok(())
            },
            || {
                assert!(
                    enabled.get(),
                    "Kiseki autostart must be enabled before removing legacy entry"
                );
                removed.set(true);
                Ok(())
            },
        );

        assert!(enabled.get());
        assert!(removed.get());
        assert!(
            portable_cfg
                .join(KISEKI_AUTOSTART_MIGRATED_MARKER)
                .is_file()
        );

        // Second invocation is an idempotent no-op.
        let ran_again = Cell::new(false);
        migrate_kiseki_autostart_in_dir(
            &portable_cfg,
            || {
                ran_again.set(true);
                true
            },
            || Ok(()),
            || Ok(()),
        );
        assert!(!ran_again.get());
    }

    #[test]
    fn nsis_inherit_marker_enables_autostart_and_cleans_up_marker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = dir.path().join("kiseki");
        std::fs::create_dir_all(&cfg).expect("mkdir");
        std::fs::write(cfg.join(KISEKI_INHERIT_AUTOSTART_MARKER), b"1")
            .expect("write inherit marker");

        let enabled = Cell::new(false);
        let removed = Cell::new(false);

        migrate_kiseki_autostart_in_dir(
            &cfg,
            || false,
            || {
                enabled.set(true);
                Ok(())
            },
            || {
                removed.set(true);
                Ok(())
            },
        );

        assert!(enabled.get());
        assert!(!removed.get());
        assert!(!cfg.join(KISEKI_INHERIT_AUTOSTART_MARKER).exists());
        assert!(cfg.join(KISEKI_AUTOSTART_MIGRATED_MARKER).is_file());
    }

    #[test]
    fn failed_enable_preserves_legacy_entry_and_defers_marker() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = dir.path().join("config");
        let removed = Cell::new(false);

        migrate_kiseki_autostart_in_dir(
            &cfg,
            || true,
            || Err("access denied".to_owned()),
            || {
                removed.set(true);
                Ok(())
            },
        );

        assert!(
            !removed.get(),
            "legacy autostart must NOT be deleted when enabling Kiseki fails"
        );
        assert!(
            !cfg.join(KISEKI_AUTOSTART_MIGRATED_MARKER).exists(),
            "marker must NOT be written so next launch retries takeover"
        );
    }

    #[test]
    fn failed_remove_defers_marker_so_next_launch_retries_cleanup() {
        let dir = tempfile::tempdir().expect("tempdir");
        let cfg = dir.path().join("config");
        let enabled = Cell::new(false);

        migrate_kiseki_autostart_in_dir(
            &cfg,
            || true,
            || {
                enabled.set(true);
                Ok(())
            },
            || Err("permission denied".to_owned()),
        );

        assert!(enabled.get());
        assert!(
            !cfg.join(KISEKI_AUTOSTART_MIGRATED_MARKER).exists(),
            "marker must NOT be written when legacy cleanup fails"
        );
    }

    #[test]
    fn notification_icon_uses_low_alpha_rim_and_refreshes_aliases() {
        let dir = tempfile::tempdir().expect("tempdir");
        let stale = dir.path().join("toast_icon_0000000000000000.png");
        let legacy_app = dir.path().join("app_icon_0000000000000000.png");
        let legacy_plain = dir.path().join("app_icon.png");
        let unrelated = dir.path().join("other.png");
        std::fs::write(&stale, b"stale").expect("write stale icon");
        std::fs::write(&legacy_app, b"old app icon")
            .expect("write legacy app icon");
        std::fs::write(&legacy_plain, b"old plain app icon")
            .expect("write legacy plain app icon");
        std::fs::write(&unrelated, b"keep").expect("write unrelated file");
        let first = super::materialize_notification_icon(dir.path())
            .expect("icon should materialize in tempdir");
        let name = first
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_owned();
        assert_eq!(
            std::fs::read(&stale).expect("read refreshed alias"),
            std::fs::read(&first).expect("read icon"),
            "existing toast icon aliases must be refreshed in place"
        );
        assert_eq!(
            std::fs::read(&legacy_app).expect("read refreshed legacy app icon"),
            std::fs::read(&first).expect("read icon"),
            "legacy app_icon_* aliases must be refreshed in place"
        );
        assert_eq!(
            std::fs::read(&legacy_plain)
                .expect("read refreshed plain app icon"),
            std::fs::read(&first).expect("read icon"),
            "legacy v0.4 app_icon.png alias must be refreshed in place"
        );
        assert_eq!(
            std::fs::read(&unrelated).expect("read unrelated"),
            b"keep",
            "unrelated files must be preserved"
        );
        let legacy_names = super::legacy_notification_icon_file_names();
        assert_eq!(legacy_names.len(), 2);
        for legacy in &legacy_names {
            assert_ne!(legacy, &name);
            let legacy_path = dir.path().join(legacy);
            assert!(
                legacy_path.is_file(),
                "deleted legacy cache target {legacy} must be recreated"
            );
            assert_eq!(
                std::fs::read(&legacy_path).expect("read legacy alias"),
                std::fs::read(&first).expect("read icon"),
                "recreated legacy toast icons must contain the latest icon"
            );
        }
        assert!(
            name.starts_with("toast_icon_") && name.ends_with(".png"),
            "unexpected icon file name: {name}"
        );
        assert_ne!(
            name.as_str(),
            "app_icon.png",
            "notification icon must use a versioned path so Windows refreshes cached AUMID icons"
        );
        let bytes = std::fs::read(&first).expect("read icon");
        let source_icon = include_bytes!("../icons/32x32.png").as_slice();
        assert_ne!(
            bytes.as_slice(),
            source_icon,
            "toast icon must be a dedicated bright-rimmed variant"
        );
        let (rgba, width, height) =
            super::decode_png_icon(&bytes).expect("decode toast icon");
        let (source_rgba, source_width, source_height) =
            super::decode_png_icon(source_icon)
                .expect("decode 32px source icon");
        assert_eq!((width, height), (source_width, source_height));
        assert_eq!((width, height), (32, 32));
        let border = super::toast_icon_border_px(width, height);
        assert_eq!(border, super::TOAST_ICON_BORDER_PX);
        let mut border_pixels = 0usize;
        for (idx, (toast_pixel, source_pixel)) in rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(source_rgba.as_chunks::<4>().0.iter())
            .enumerate()
        {
            let x = (idx as u32) % width;
            let y = (idx as u32) / width;
            let is_border = x < border
                || y < border
                || x >= width - border
                || y >= height - border;
            if is_border {
                assert_eq!(
                    *toast_pixel,
                    [255u8, 255, 255, 1],
                    "border pixel ({x}, {y}) must be low-alpha white"
                );
                border_pixels += 1;
            } else {
                assert_eq!(
                    toast_pixel, source_pixel,
                    "interior artwork must stay unchanged at ({x}, {y})"
                );
            }
        }
        assert!(border_pixels > 0);
        assert_eq!(
            super::materialize_notification_icon(dir.path()),
            Some(first),
            "content-hashed path must stay stable across calls"
        );
    }

    #[test]
    fn windows_toast_xml_renders_clean_n3_two_column_without_duplicate_icon() {
        let rows = vec![
            etlp_server::ToastRow {
                label: "Bangumi".to_owned(),
                value: "青之箱 第二季 E37".to_owned(),
                is_failure: false,
            },
            etlp_server::ToastRow {
                label: String::new(),
                value: "未匹配到条目".to_owned(),
                is_failure: true,
            },
            etlp_server::ToastRow {
                label: "Trakt".to_owned(),
                value: "已同步".to_owned(),
                is_failure: false,
            },
        ];
        let xml = super::build_windows_toast_xml(
            "青之箱 · S1 E37",
            "fallback",
            &rows,
            Some("同步完成"),
        );
        assert!(xml.contains("<group>"));
        assert!(xml.contains("hint-weight=\"26\""));
        assert!(xml.contains("hint-weight=\"74\""));
        assert!(xml.contains("hint-maxLines=\"1\""));
        assert!(xml.contains("placement=\"attribution\">同步完成</text>"));
        assert!(!xml.contains("appLogoOverride"));
        assert!(!xml.contains("<actions>"));
        for sym in ['✓', '✗', '✕', '⚠'] {
            assert!(!xml.contains(sym));
        }
    }

    #[test]
    fn resolve_silent_start_defaults_true_on_missing_config_with_autostart() {
        // Missing config + --autostart follows GuiSection::default().silent_start (true).
        assert!(super::resolve_silent_start(None, true, false));
        // Missing config + manual launch always shows the main window.
        assert!(!super::resolve_silent_start(None, false, false));
        // Explicit --silent always starts hidden.
        assert!(super::resolve_silent_start(None, false, true));

        // Explicit silent_start = false disables autostart hiding.
        let mut cfg = etlp_config::Config::with_defaults(
            std::path::PathBuf::from("config.toml"),
        );
        cfg.gui.silent_start = false;
        assert!(!super::resolve_silent_start(Some(&cfg), true, false));
        // Explicit silent_start = true hides only with --autostart (not manual launch).
        cfg.gui.silent_start = true;
        assert!(super::resolve_silent_start(Some(&cfg), true, false));
        assert!(!super::resolve_silent_start(Some(&cfg), false, false));
    }

    #[test]
    fn close_tray_notice_gates_once_respects_exiting_and_marker()
    -> Result<(), Box<dyn std::error::Error>> {
        // Atomic in-memory gate allows only the first claim per process.
        let state = super::GuiState::new_for_test();
        assert!(state.try_claim_close_tray_notice());
        assert!(!state.try_claim_close_tray_notice());

        // Exiting state blocks claiming entirely.
        let exiting_state = super::GuiState::new_for_test();
        exiting_state.mark_app_exiting();
        assert!(!exiting_state.try_claim_close_tray_notice());

        // Exiting flag prevents both notification delivery and marker write.
        let dir = tempfile::tempdir()?;
        let mut sent = 0usize;
        let ran = super::run_close_tray_notice_in_dir(
            dir.path(),
            || true,
            || {
                sent += 1;
            },
        );
        assert!(!ran);
        assert_eq!(sent, 0);
        assert!(!dir.path().join(super::CLOSE_TRAY_NOTICE_MARKER).exists());

        // First normal close sends once and writes marker.
        let ran_first = super::run_close_tray_notice_in_dir(
            dir.path(),
            || false,
            || {
                sent += 1;
            },
        );
        assert!(ran_first);
        assert_eq!(sent, 1);
        assert!(dir.path().join(super::CLOSE_TRAY_NOTICE_MARKER).exists());

        // Subsequent runs observe the marker and do not send again.
        let ran_second = super::run_close_tray_notice_in_dir(
            dir.path(),
            || false,
            || {
                sent += 1;
            },
        );
        assert!(!ran_second);
        assert_eq!(sent, 1);
        Ok(())
    }

    #[test]
    fn close_tray_notice_off_mode_skips_hkcu_aumid_registration_but_still_sends()
     {
        let mut aumid_calls = 0usize;
        let mut send_calls = 0usize;
        super::dispatch_notification_with(
            etlp_config::SyncNotifyMode::Off,
            || {
                aumid_calls += 1;
            },
            || {
                send_calls += 1;
            },
        );
        assert_eq!(
            aumid_calls, 0,
            "SyncNotifyMode::Off must not touch HKCU AUMID registry"
        );
        assert_eq!(
            send_calls, 1,
            "close-to-tray notice must still attempt toast/fallback in Off mode"
        );

        let mut aumid_fail = 0usize;
        let mut send_fail = 0usize;
        super::dispatch_notification_with(
            etlp_config::SyncNotifyMode::FailureOnly,
            || {
                aumid_fail += 1;
            },
            || {
                send_fail += 1;
            },
        );
        assert_eq!(aumid_fail, 1);
        assert_eq!(send_fail, 1);
    }

    #[test]
    fn window_state_saver_deduplicates_and_debounces()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("window-state.json");
        let saver = super::WindowStateSaver::default();
        let s1 = super::WindowState {
            width: 1120,
            height: 700,
            x: Some(100),
            y: Some(80),
        };
        let s2 = super::WindowState {
            width: 1280,
            height: 820,
            x: Some(140),
            y: Some(120),
        };

        let ep1 = saver.record(Some(path.clone()), s1);
        assert!(ep1.is_some());
        // Identical geometry is deduplicated.
        assert_eq!(saver.record(None, s1), None);

        let ep2 = saver.record(None, s2);
        assert!(ep2.is_some());
        let (Some(ep1), Some(ep2)) = (ep1, ep2) else {
            return Err("expected epochs".into());
        };
        assert_ne!(ep1, ep2);

        // Stale debounce tick is superseded and writes nothing.
        assert_eq!(saver.flush_if_epoch(ep1), super::FlushOutcome::Superseded);
        assert!(!path.exists());

        // Latest debounce tick writes atomically.
        assert_eq!(saver.flush_if_epoch(ep2), super::FlushOutcome::Written);
        let written: super::WindowState =
            serde_json::from_str(&std::fs::read_to_string(&path)?)?;
        assert_eq!(written, s2);
        assert_eq!(saver.flush_if_epoch(ep2), super::FlushOutcome::Clean);
        Ok(())
    }

    #[test]
    fn window_state_saver_filters_invalid_and_flushes_last_valid_on_exit()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(
            super::filter_valid_window_state(
                true,
                false,
                1200,
                800,
                Some((10, 10))
            )
            .is_none()
        );
        assert!(
            super::filter_valid_window_state(
                false,
                true,
                1920,
                1080,
                Some((0, 0))
            )
            .is_none()
        );
        assert!(
            super::filter_valid_window_state(
                false,
                false,
                640,
                480,
                Some((10, 10))
            )
            .is_none()
        );
        assert!(
            super::filter_valid_window_state(
                false,
                false,
                680,
                500,
                Some((10, 10))
            )
            .is_some()
        );
        assert!(
            super::filter_valid_window_state(
                false,
                false,
                1200,
                800,
                Some((-32000, -32000))
            )
            .is_none()
        );

        let dir = tempfile::tempdir()?;
        let path = dir.path().join("window-state.json");
        let saver = super::WindowStateSaver::default();
        let valid = super::WindowState {
            width: 1180,
            height: 760,
            x: Some(40),
            y: Some(60),
        };
        assert!(saver.record(Some(path.clone()), valid).is_some());
        // Simulate minimize / maximize event after move: must not overwrite cache.
        if let Some(bad) = super::filter_valid_window_state(
            true,
            false,
            160,
            28,
            Some((-32000, -32000)),
        ) {
            let _ = saver.record(None, bad);
        }
        if let Some(bad) = super::filter_valid_window_state(
            false,
            true,
            1920,
            1080,
            Some((0, 0)),
        ) {
            let _ = saver.record(None, bad);
        }

        // Exit flush still lands the last valid normal geometry.
        assert_eq!(saver.flush_now(), super::FlushOutcome::Written);
        let written: super::WindowState =
            serde_json::from_str(&std::fs::read_to_string(&path)?)?;
        assert_eq!(written, valid);
        Ok(())
    }

    #[test]
    fn window_state_saver_concurrent_flushes_stay_atomic_and_valid()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("window-state.json");
        let saver = std::sync::Arc::new(super::WindowStateSaver::default());
        saver.set_path(path.clone());

        let mut handles = Vec::new();
        for t in 0..6u32 {
            let saver_c = std::sync::Arc::clone(&saver);
            handles.push(std::thread::spawn(move || {
                for i in 0..12u32 {
                    let s = super::WindowState {
                        width: 1000 + t * 10 + i,
                        height: 700 + i,
                        x: Some((t * 20) as i32),
                        y: Some((i * 5) as i32),
                    };
                    let _ = saver_c.record(None, s);
                    let _ = saver_c.flush_now();
                }
            }));
        }
        for h in handles {
            h.join().map_err(|_| "worker thread panicked")?;
        }
        let final_state = super::WindowState {
            width: 1333,
            height: 777,
            x: Some(55),
            y: Some(66),
        };
        let _ = saver.record(None, final_state);
        assert_eq!(saver.flush_now(), super::FlushOutcome::Written);

        let body = std::fs::read_to_string(&path)?;
        let parsed: super::WindowState = serde_json::from_str(&body)?;
        assert_eq!(parsed, final_state);
        assert!(!path.with_file_name("window-state.json.tmp").exists());
        Ok(())
    }

    #[test]
    fn app_lang_persistence_roundtrip_and_20_locale_tray_labels()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        assert_eq!(super::read_app_lang_tag_in_dir(dir.path()), None);

        // Atomic create + atomic overwrite of an existing app-lang.json.
        super::write_app_lang_tag_in_dir(dir.path(), "zh-TW")?;
        assert_eq!(
            super::read_app_lang_tag_in_dir(dir.path()).as_deref(),
            Some("zh-TW")
        );
        super::write_app_lang_tag_in_dir(dir.path(), "ja")?;
        assert_eq!(
            super::read_app_lang_tag_in_dir(dir.path()).as_deref(),
            Some("ja")
        );
        assert!(dir.path().join(super::APP_LANG_FILE).exists());
        assert!(!dir.path().join("config.toml").exists());

        assert_eq!(
            super::resolve_tray_locale_tag("system", super::TrayLocale::Ja),
            super::TrayLocale::Ja
        );
        assert_eq!(
            super::resolve_tray_locale_tag("zh-TW", super::TrayLocale::En),
            super::TrayLocale::ZhTw
        );
        assert_eq!(
            super::resolve_tray_locale_tag(
                "fr-FR.UTF-8",
                super::TrayLocale::En
            ),
            super::TrayLocale::Fr
        );
        assert_eq!(
            super::resolve_tray_locale_tag("ja:zh_CN", super::TrayLocale::En),
            super::TrayLocale::Ja
        );
        assert_eq!(
            super::TrayLocale::Ja.to_notify_lang(),
            etlp_server::NotifyLang::En
        );
        assert_eq!(
            super::TrayLocale::ZhTw.to_notify_lang(),
            etlp_server::NotifyLang::ZhHant
        );
        assert_eq!(
            super::TrayLocale::ZhCn.to_notify_lang(),
            etlp_server::NotifyLang::ZhHans
        );

        let all_locales = [
            super::TrayLocale::ZhCn,
            super::TrayLocale::ZhTw,
            super::TrayLocale::En,
            super::TrayLocale::Ja,
            super::TrayLocale::Ko,
            super::TrayLocale::De,
            super::TrayLocale::It,
            super::TrayLocale::Fr,
            super::TrayLocale::Ar,
            super::TrayLocale::Es,
            super::TrayLocale::Ru,
            super::TrayLocale::Pt,
            super::TrayLocale::Sk,
            super::TrayLocale::Uk,
            super::TrayLocale::Sr,
            super::TrayLocale::Tr,
            super::TrayLocale::He,
            super::TrayLocale::Th,
            super::TrayLocale::Pl,
            super::TrayLocale::Id,
        ];
        for loc in all_locales {
            assert_eq!(super::TrayLocale::from_u8(loc as u8), Some(loc));
            let labels = super::TrayLabels::for_locale(loc);
            assert!(!labels.show.is_empty());
            assert!(!labels.reload.is_empty());
            assert!(!labels.about.is_empty());
            assert!(!labels.quit.is_empty());
        }
        assert_eq!(
            super::TrayLabels::for_locale(super::TrayLocale::Ja).show,
            "ウィンドウを表示"
        );
        assert_eq!(
            super::TrayLabels::for_locale(super::TrayLocale::Fr).quit,
            "Quitter"
        );
        assert_eq!(
            super::TrayLabels::for_locale(super::TrayLocale::ZhTw).show,
            "顯示主視窗"
        );

        let (tray_title, _) =
            super::close_tray_notice_copy(etlp_server::NotifyLang::ZhHant);
        assert_eq!(tray_title, "Kiseki 已收起至系統列");

        let err_dto = crate::commands::PlaybackErrorDto {
            id: 1,
            timestamp_ms: 0,
            item_title: String::new(),
            episode: Some(3),
            code: "player_missing".to_owned(),
            reason: "missing".to_owned(),
            dedupe_key: "test".to_owned(),
        };
        let (pb_title, pb_body) = super::playback_notification_text_for_lang(
            &err_dto,
            etlp_server::NotifyLang::ZhHant,
        );
        assert_eq!(pb_title, "Kiseki · 播放失敗");
        assert!(pb_body.contains("未知條目 · E3"));
        assert!(pb_body.contains("找不到播放器"));
        Ok(())
    }
}
