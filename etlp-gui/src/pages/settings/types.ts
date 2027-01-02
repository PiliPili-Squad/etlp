import { invoke } from "@tauri-apps/api/core";
import type { useI18n } from "../../i18n";

export interface ConfigDto {
    listen_port: number;
    player: string;
    fullscreen: boolean;
    disable_audio: boolean;
    player_path: string;
    version_prefer: string[];
    subtitle_priority: string[];
    sub_extract_priority: string[];
    pretty_title: boolean;
    kill_process_at_start: boolean;
    version_prefer_for_playlist: boolean;
    proxy_http: string;
    proxy_https: string;

    proxy_enabled: boolean;
    redirect_check_host: string[];
    /** Token required by remote `/send_media_file` delivery; blank = unset. */
    http_server_token: string;
    /** Extra hostnames the local HTTP service accepts beyond loopback/LAN. */
    allowed_hosts: string[];
    skip_certificate_verify: boolean;
    log_level: string;
    log_max_size_mb: number;
    log_max_files: number;
    mix_log: boolean;
    item_limit: number;
    version_filter: string;
    playlist_version_selection: string;
    speed_limit_mb: number;
    download_dir: string;
    silent_start: boolean;
    check_update: boolean;
    update_channel: string;
    sync_notify_mode: string;
    disable_progress_report: boolean;
    completion_percent: number;
    resume_rewind_sec: number;
    chapters_priority: string;
    trakt_client_id: string;
    trakt_client_secret: string;
    trakt_user_name: string;
    /** Whether a stored Trakt token exists (no network call required). */
    trakt_token_present?: boolean;
    /** Locally-derived Trakt authorization state (see `TraktStatus`). */
    trakt_status?: TraktStatus;
    trakt_enabled: boolean;
    trakt_enable_host: string;
    trakt_allow_duplicate: boolean;
    trakt_duplicate_throttle_secs: number;
    bangumi_access_token: string;
    bangumi_enabled: boolean;
    bangumi_enable_host: string;
    bangumi_username: string;
    bangumi_private: boolean;
    bangumi_genres: string;
    bangumi_subject_map: string[];
    bangumi_mark_watching: boolean;
    bangumi_auto_mark_subject_watched: boolean;
    bangumi_history_follow_media_server: boolean;
    bangumi_allow_duplicate: boolean;
    bangumi_duplicate_throttle_secs: number;
    bangumi_date_preference: string;
    tmdb_api_key: string;
    config_path: string;
    // GuiSection additions (recent sync history + first-run onboarding).
    onboarding_completed: boolean;
    persist_recent_syncs: boolean;
    /** `0` means unlimited retention. */
    recent_sync_limit: number;
    timeline_node_action?: string;
    timeline_episode_target?: string;
}

/** Strict whitelist DTO returned by `query_timeline_session_availability`. */
export interface TimelineSessionAvailabilityDto {
    by_record_id: Record<string, boolean>;
    saved_session_count: number;
}

export type DirectReplayFallbackReason =
    | "no_session"
    | "auth_expired_401"
    | "forbidden_403";

export type DirectReplayErrorCode =
    | "player_missing"
    | "service_offline"
    | "not_found_404"
    | "no_media_sources"
    | "redirect_failed"
    | "rate_limited_429"
    | "server_error_5xx"
    | "timeout"
    | "network"
    | "cancelled"
    | "unsupported";

export type DirectReplayOutcome =
    | {
          status: "accepted";
          title: string;
          episode_index?: number | null;
          season_number?: number | null;
          is_movie: boolean;
      }
    | { status: "busy" }
    | {
          status: "fallback_open_web";
          reason: DirectReplayFallbackReason;
          web_url?: string | null;
          session_cleared: boolean;
      }
    | {
          status: "failed";
          code: DirectReplayErrorCode;
          message: string;
      };

/** Locally-derived Trakt authorization state; never requires a network call. */
export type TraktStatus =
    | "not_connected"
    | "connected"
    | "refresh_pending"
    | "reauth_required";

/** Session-scoped playback failure retained by the backend for Overview. */
export interface PlaybackErrorDto {
    id: number;
    item_title: string;
    episode: number | null;
    code: string;
    reason: string;
    timestamp_ms: number;
    dedupe_key: string;
}

// ── Delta patch ────────────────────────────────────────────────────────────────

export async function patch(section: string, key: string, value: unknown): Promise<void> {
    await invoke("update_config_field", { section, key, value });
}

export type UpdateFn = (section: string, key: string, value: unknown) => Promise<boolean>;

// ── Helpers ────────────────────────────────────────────────────────────────────

/**
 * Map a backend error to a localized message.
 *
 * Backend commands return English strings or sentinels; known sentinels are
 * translated, anything else falls back to the raw message (kept verbose for
 * diagnosing unexpected failures).
 */
export function mapBackendError(e: unknown, t: ReturnType<typeof useI18n>): string {
    const msg = String(e);
    if (msg.includes("NOT_CONFIGURED")) return t("sync_not_configured");
    if (msg.includes("SERVICE_NOT_RUNNING")) return t("sync_start_service_first");
    if (msg.includes("SERVICE_RUNNING")) return t("cache_stop_first");
    return msg;
}

/**
 * Normalize an allowed-host entry the same way the backend matches it:
 * drop the port and IPv6 brackets, lowercase, strip trailing dots.
 */
export function normalizeAllowedHost(raw: string): string {
    let host = raw.trim().toLowerCase();
    if (!host) return "";
    if (host.includes("://")) {
        try {
            host = new URL(host).hostname.toLowerCase();
        } catch {
            return "";
        }
    }
    if (host.startsWith("[")) {
        const end = host.indexOf("]");
        host = end > 0 ? host.slice(1, end) : host.replace(/[[\]]/g, "");
    } else {
        const first = host.indexOf(":");
        if (first > 0 && first === host.lastIndexOf(":")) {
            host = host.slice(0, first);
        }
    }
    // A path/query is never a host; reject instead of storing a value that
    // can never match the Host header.
    if (/[/\\?#]/.test(host)) return "";
    return host.replace(/\.+$/, "");
}

/** Split a comma-separated host keyword string into trimmed, non-empty tags. */
export function parseHostList(raw: string): string[] {
    return raw
        .split(",")
        .map((s) => s.trim())
        .filter((s) => s.length > 0);
}

/** Format a byte count as a human-readable string (B / KB / MB / GB). */
export function formatBytes(bytes: number): string {
    if (bytes < 1024) return `${bytes} B`;
    const units = ["KB", "MB", "GB", "TB"];
    let value = bytes / 1024;
    let i = 0;
    while (value >= 1024 && i < units.length - 1) {
        value /= 1024;
        i += 1;
    }
    return `${value.toFixed(value < 10 ? 2 : 1)} ${units[i]}`;
}

export function mapRestoreError(e: unknown, t: ReturnType<typeof useI18n>): string {
    const msg = String(e);
    if (msg.includes("open zip")) return t("cfg_restore_error_read");
    if (msg.includes("read zip")) return t("cfg_restore_error_zip");
    if (msg.includes("backup is missing")) return t("cfg_restore_error_missing_config");
    if (msg.includes("not valid TOML")) return t("cfg_restore_error_invalid_config");
    if (msg.includes("write config")) return t("cfg_restore_error_write");
    if (msg.includes("apply restored config")) return t("cfg_restore_error_apply");
    if (msg.includes("restore task panicked")) return t("cfg_restore_error_internal");
    return t("cfg_restore_error_generic");
}

export type RestoreProgressState =
    | { status: "waiting" }
    | { status: "failed"; error: string };

// Log-rotation bounds, mirroring etlp_logging::rotate (the backend clamps to
// the same range as a defensive backstop for a hand-edited config).
export const DUP_THROTTLE_MIN = 0;
export const DUP_THROTTLE_MAX = 2_592_000;
export const LISTEN_PORT_MIN = 1;
export const LISTEN_PORT_MAX = 65535;
export const LOG_MAX_SIZE_MIN = 20;
export const LOG_MAX_SIZE_MAX = 200;
export const LOG_MAX_FILES_MAX = 14;

/** Normalize a player config string to the canonical settings option value. */
export function normalizePlayerId(raw: string | null | undefined): string {
    const low = (raw ?? "").trim().toLowerCase();
    if (!low) return "";
    return detectPlayerFromPath(low) ?? low;
}

const PLAYER_PATH_CANDIDATES: readonly [string, string][] = [
    ["dandanplay", "dandanplay"],
    ["ddplay", "dandanplay"],
    ["potplayer", "potplayer"],
    ["iina", "iina"],
    ["mpv", "mpv"],
    ["vlc", "vlc"],
    ["mpc", "mpc-hc"],
];

/**
 * Mirror `etlp_core::player::PlayerKind::detect_from_path`: inspect only the
 * executable file name (ignoring parent directories) using the same priority
 * order and aliases. Returns `null` when unrecognized (e.g. a renamed binary).
 */
export function detectPlayerFromPath(rawPath: string): string | null {
    const trimmed = rawPath.trim().replace(/[/\\]+$/, "");
    if (!trimmed) return null;
    const fileName = (trimmed.split(/[/\\]/).pop() ?? trimmed).toLowerCase();
    for (const [needle, kind] of PLAYER_PATH_CANDIDATES) {
        if (fileName.includes(needle)) return kind;
    }
    return null;
}

/** Return a copy of `list` with the item at `from` moved to index `to`. */
export function reorder<T>(list: T[], from: number, to: number): T[] {
    const next = [...list];
    const [moved] = next.splice(from, 1);
    next.splice(to, 0, moved);
    return next;
}

/** Index of the tag under a screen point, or null. The dragged tag carries
 *  `pointer-events: none`, so this hit-tests through to the tag beneath it. */
export function tagIndexAtPoint(x: number, y: number): number | null {
    const el = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-tag-index]");
    const idx = el ? Number(el.dataset.tagIndex) : NaN;
    return Number.isInteger(idx) ? idx : null;
}

/** Chips rendered inline on the row before a long list collapses to a drawer. */
export const TAG_ROW_PREVIEW = 4;

export interface FieldStatus {
    ok: boolean;
    text: string;
}

export interface BackupEntry {
    name: string;
    path: string;
    size: number;
    created_ms: number;
}

export interface UpdateInfo {
    current: string;
    latest: string;
    has_update: boolean;
    url: string;
    channel?: "stable" | "nightly";
}

/** Live progress frame emitted by the backend on the `update-progress` event. */
export interface UpdateProgressEvent {
    phase: "download" | "extract" | "install";
    received: number;
    total: number;
}

/** Whole-number percent for a progress frame, or null when indeterminate. */
export function progressPercent(p: UpdateProgressEvent | null): number | null {
    if (!p || p.total <= 0) return null;
    return Math.min(100, Math.round((p.received / p.total) * 100));
}
