import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { DisplaySettings } from "../display";
import { useI18n } from "../i18n";
import type { MappingJumpIntent, UpdateInstallState } from "../App";
import { mapBackendError, patch, type ConfigDto } from "./settings/types";
import { useWindowActivity } from "../hooks/useWindowActivity";
import AppearanceSection from "./settings/AppearanceSection";
import ConfigSection from "./settings/ConfigSection";
import PlayerSection from "./settings/PlayerSection";
import VersionPreferSection from "./settings/VersionPreferSection";
import NetworkSection from "./settings/NetworkSection";
import BangumiSection from "./settings/BangumiSection";
import TraktSection from "./settings/TraktSection";
import SyncRecordsSection from "./settings/SyncRecordsSection";
import LogSettingsSection from "./settings/LogSettingsSection";
import SystemSection from "./settings/SystemSection";

// ── Types ──────────────────────────────────────────────────────────────────────

export type SectionTab =
    | "player"
    | "version-prefer"
    | "bangumi"
    | "trakt"
    | "sync-records"
    | "log-settings"
    | "appearance"
    | "system"
    | "network"
    | "config";

interface Props {
    section: SectionTab;
    addToast: (msg: string, err?: boolean) => void;
    display: DisplaySettings;
    onDisplayChange: (patch: Partial<DisplaySettings>) => void;
    onAbout: () => void;
    /** Re-opens the 3-step first-run onboarding overlay. */
    onOpenOnboarding: () => void;
    updateInstall: UpdateInstallState;
    pendingMappingJump?: MappingJumpIntent | null;
    onConsumeMappingJump?: (seq: number) => void;
    pendingSyncNotifyJump?: { seq: number } | null;
    onConsumeSyncNotifyJump?: (seq: number) => void;
    staticMotion?: boolean;
    /**
     * Bumped by `App` whenever something outside Settings (e.g. onboarding)
     * wrote config through IPC, so the cached `get_config()` is reloaded.
     */
    configRev?: number;
}

export default function Settings({
    section,
    addToast,
    display,
    onDisplayChange,
    onAbout,
    onOpenOnboarding,
    updateInstall,
    pendingMappingJump,
    onConsumeMappingJump,
    pendingSyncNotifyJump,
    onConsumeSyncNotifyJump,
    staticMotion = false,
    configRev = 0,
}: Props) {
    const t = useI18n();
    const [cfg, setCfg] = useState<ConfigDto | null>(null);
    const [loadError, setLoadError] = useState<string | null>(null);
    const [autostart, setAutostart] = useState(false);
    const loaded = useRef(false);
    const loadedRevRef = useRef<number | null>(null);
    const lastLoadErrorToastRef = useRef<{ rev: number; message: string } | null>(null);

    const loadConfig = useCallback(
        async (forceToast = false) => {
            try {
                const [c, a] = await Promise.all([
                    invoke<ConfigDto>("get_config"),
                    invoke<boolean>("get_autostart"),
                ]);
                setCfg(c);
                setLoadError(null);
                setAutostart(a);
                loaded.current = true;
                loadedRevRef.current = configRev;
                lastLoadErrorToastRef.current = null;
            } catch (e) {
                const message = mapBackendError(e, t);
                setCfg(null);
                loaded.current = false;
                setLoadError(message);
                const prev = lastLoadErrorToastRef.current;
                if (
                    forceToast ||
                    !prev ||
                    prev.rev !== configRev ||
                    prev.message !== message
                ) {
                    lastLoadErrorToastRef.current = { rev: configRev, message };
                    addToast(message, true);
                }
            }
        },
        [addToast, configRev, t],
    );

    // Re-read only the persisted config after a partially-applied save (e.g.
    // Trakt token cleanup failed after the field was already written).
    const refreshConfig = useCallback(async () => {
        try {
            const c = await invoke<ConfigDto>("get_config");
            setCfg(c);
            setLoadError(null);
            loaded.current = true;
            loadedRevRef.current = configRev;
            lastLoadErrorToastRef.current = null;
        } catch {
            /* keep the existing view when the reread itself fails */
        }
    }, [configRev]);

    useEffect(() => {
        // Appearance only reads local display preferences and Config is the
        // recovery path for broken configs; skip config loading while on
        // Appearance so a broken config never blocks or toasts on Appearance.
        if (section === "appearance") return;
        // Load once when first entering a config-backed section; Switching
        // between those sections reuses the cached copy. Reload only when
        // `configRev` bumps (external config writes) or a load failed.
        if (loaded.current && loadedRevRef.current === configRev) return;
        const init = setTimeout(() => void loadConfig(false), 0);
        return () => clearTimeout(init);
    }, [loadConfig, section, configRev]);

    // The cached cfg is reused across section switches; when the window
    // regains focus (e.g. returning from "edit config" in an external editor)
    // re-read once so hand edits to config.toml show up without leaving
    // Settings.
    const { focused } = useWindowActivity();
    const prevFocusedRef = useRef(focused);
    useEffect(() => {
        const wasFocused = prevFocusedRef.current;
        prevFocusedRef.current = focused;
        if (focused && !wasFocused && loaded.current && section !== "appearance") {
            void refreshConfig();
        }
    }, [focused, refreshConfig, section]);

    const update = useCallback(
        async (sec: string, key: string, value: unknown): Promise<boolean> => {
            try {
                await patch(sec, key, value);
                // The ConfigDto flattens some sections with a `${section}_`
                // prefix (trakt_, bangumi_, gui_) and others without one. Set
                // both shapes so optimistic UI (e.g. toggles bound directly to
                // cfg) reflects immediately regardless of the field's naming.
                const flat = key.replace(/\./g, "_");
                const direct =
                    sec === "server" && flat === "listen_port"
                        ? { listen_port: value }
                        : {};
                setCfg((prev) =>
                    prev
                        ? ({
                              ...prev,
                              ...direct,
                              [flat]: value,
                              [`${sec}_${flat}`]: value,
                          } as ConfigDto)
                        : prev,
                );
                return true;
            } catch (e) {
                addToast(mapBackendError(e, t), true);
                // A save can fail after the backend already persisted the
                // field (e.g. Trakt token cleanup failed). Reload the
                // authoritative config so the UI never keeps stale state.
                void refreshConfig();
                return false;
            }
        },
        [addToast, t, refreshConfig],
    );

    const commitUnifiedProxy = useCallback(
        async (proxyUrl: string | null): Promise<boolean> => {
            try {
                await invoke("update_proxy_url", { proxyUrl });
                const next = proxyUrl ?? "";
                setCfg((prev) =>
                    prev ? { ...prev, proxy_http: next, proxy_https: next } : prev,
                );
                return true;
            } catch (e) {
                addToast(mapBackendError(e, t), true);
                void refreshConfig();
                return false;
            }
        },
        [addToast, t, refreshConfig],
    );

    const handleAutostart = useCallback(
        async (enabled: boolean) => {
            try {
                await invoke("set_autostart", { enabled });
                setAutostart(enabled);
                addToast(enabled ? t("autostart_on") : t("autostart_off"));
            } catch (e) {
                addToast(mapBackendError(e, t), true);
            }
        },
        [addToast, t],
    );

    // Appearance depends solely on local display preferences, so render it
    // before the config loading/error gate (never flashes loading or blocks).
    if (section === "appearance") {
        return (
            <AppearanceSection
                display={display}
                onDisplayChange={onDisplayChange}
                staticMotion={staticMotion}
            />
        );
    }

    // Keep the Config tab reachable even when the config file failed to parse:
    // open/edit/reset/restore are the recovery paths for a broken config.
    if (section === "config")
        return (
            <ConfigSection
                addToast={addToast}
                onConfigRestored={() => loadConfig(true)}
            />
        );

    if (!cfg) {
        return (
            <div
                style={{
                    color: loadError ? "var(--error)" : "var(--text-3)",
                    padding: 40,
                    textAlign: "center",
                }}
            >
                {loadError ?? t("loading")}
            </div>
        );
    }

    return (
        <>
            {section === "player" && (
                <PlayerSection cfg={cfg} update={update} addToast={addToast} />
            )}
            {section === "version-prefer" && (
                <VersionPreferSection cfg={cfg} update={update} />
            )}
            {section === "network" && (
                <NetworkSection
                    cfg={cfg}
                    update={update}
                    onCommitUnifiedProxy={commitUnifiedProxy}
                />
            )}
            {section === "bangumi" && (
                <BangumiSection
                    cfg={cfg}
                    update={update}
                    addToast={addToast}
                    pendingMappingJump={pendingMappingJump}
                    onConsumeMappingJump={onConsumeMappingJump}
                />
            )}
            {section === "trakt" && (
                <TraktSection
                    cfg={cfg}
                    update={update}
                    refreshConfig={refreshConfig}
                    addToast={addToast}
                />
            )}
            {section === "sync-records" && (
                <SyncRecordsSection
                    cfg={cfg}
                    update={update}
                    addToast={addToast}
                    pendingSyncNotifyJump={pendingSyncNotifyJump}
                    onConsumeSyncNotifyJump={onConsumeSyncNotifyJump}
                    staticMotion={staticMotion}
                />
            )}
            {section === "log-settings" && (
                <LogSettingsSection cfg={cfg} update={update} addToast={addToast} />
            )}
            {section === "system" && (
                <SystemSection
                    cfg={cfg}
                    update={update}
                    autostart={autostart}
                    onAutostart={handleAutostart}
                    addToast={addToast}
                    onAbout={onAbout}
                    onOpenOnboarding={onOpenOnboarding}
                    updateInstall={updateInstall}
                />
            )}
        </>
    );
}
