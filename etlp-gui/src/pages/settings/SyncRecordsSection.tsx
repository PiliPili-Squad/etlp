import { invoke } from "@tauri-apps/api/core";
import { useState, useEffect, useRef, useCallback } from "react";
import { useI18n } from "../../i18n";
import { ButtonRow, NumberRow, SegmentedRow, ToggleRow } from "./rows";
import type { ConfigDto, TimelineSessionAvailabilityDto } from "./types";

// ── Sync Records & Notifications ──────────────────────────────────────────────

function SyncRecordsSection({
    cfg,
    update,
    addToast,
    pendingSyncNotifyJump,
    onConsumeSyncNotifyJump,
    staticMotion,
}: {
    cfg: ConfigDto;
    update: (s: string, k: string, v: unknown) => void;
    addToast?: (msg: string, err?: boolean) => void;
    pendingSyncNotifyJump?: { seq: number } | null;
    onConsumeSyncNotifyJump?: (seq: number) => void;
    staticMotion: boolean;
}) {
    const t = useI18n();
    const notifyRowRef = useRef<HTMLDivElement>(null);
    const [highlightNotify, setHighlightNotify] = useState(false);
    const [savedSessionCount, setSavedSessionCount] = useState<number>(0);
    const [clearingSessions, setClearingSessions] = useState(false);
    const activateTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const highlightTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
    const handledSeqRef = useRef<number | null>(null);

    const refreshSavedSessionCount = useCallback(async () => {
        try {
            const dto = await invoke<TimelineSessionAvailabilityDto>(
                "query_timeline_session_availability",
                { recordIds: [] },
            );
            if (typeof dto?.saved_session_count === "number") {
                setSavedSessionCount(dto.saved_session_count);
            }
        } catch {
            /* older backend without the command */
        }
    }, []);

    useEffect(() => {
        let cancelled = false;
        const load = () => {
            invoke<TimelineSessionAvailabilityDto>(
                "query_timeline_session_availability",
                {
                    recordIds: [],
                },
            )
                .then((dto) => {
                    if (!cancelled && typeof dto?.saved_session_count === "number") {
                        setSavedSessionCount(dto.saved_session_count);
                    }
                })
                .catch(() => {
                    /* older backend without the command */
                });
        };
        load();
        const onFocus = () => {
            load();
        };
        const onVisibilityChange = () => {
            if (document.visibilityState === "visible") {
                load();
            }
        };
        window.addEventListener("focus", onFocus);
        document.addEventListener("visibilitychange", onVisibilityChange);
        return () => {
            cancelled = true;
            window.removeEventListener("focus", onFocus);
            document.removeEventListener("visibilitychange", onVisibilityChange);
        };
    }, [cfg.timeline_node_action]);

    const handleClearSessions = useCallback(async () => {
        if (clearingSessions || savedSessionCount === 0) return;
        setClearingSessions(true);
        try {
            const removed = await invoke<number>("clear_media_server_sessions");
            setSavedSessionCount(0);
            addToast?.(
                t("sys_clear_sessions_done", {
                    count: String(typeof removed === "number" ? removed : 0),
                }),
            );
        } catch {
            addToast?.(t("sys_clear_sessions_failed"), true);
            void refreshSavedSessionCount();
        } finally {
            setClearingSessions(false);
        }
    }, [addToast, clearingSessions, refreshSavedSessionCount, savedSessionCount, t]);

    useEffect(() => {
        return () => {
            if (activateTimerRef.current) {
                clearTimeout(activateTimerRef.current);
                activateTimerRef.current = null;
                // If unmounted before activation fired (e.g. React StrictMode
                // dev remount), allow the remount to handle the pending jump.
                handledSeqRef.current = null;
            }
            if (highlightTimerRef.current) {
                clearTimeout(highlightTimerRef.current);
                highlightTimerRef.current = null;
            }
        };
    }, []);

    useEffect(() => {
        if (!pendingSyncNotifyJump) return;
        const seq = pendingSyncNotifyJump.seq;
        if (handledSeqRef.current === seq) return;
        handledSeqRef.current = seq;

        const row = notifyRowRef.current;
        if (row && typeof row.scrollIntoView === "function") {
            row.scrollIntoView({
                behavior: staticMotion ? "auto" : "smooth",
                block: "center",
            });
        }
        if (activateTimerRef.current) {
            clearTimeout(activateTimerRef.current);
        }
        if (highlightTimerRef.current) {
            clearTimeout(highlightTimerRef.current);
        }
        activateTimerRef.current = setTimeout(() => {
            activateTimerRef.current = null;
            setHighlightNotify(true);
            onConsumeSyncNotifyJump?.(seq);
        }, 0);
        highlightTimerRef.current = setTimeout(() => {
            setHighlightNotify(false);
            highlightTimerRef.current = null;
        }, 1600);
    }, [pendingSyncNotifyJump, onConsumeSyncNotifyJump, staticMotion]);

    return (
        <>
            <div className="settings-group-title" style={{ marginTop: 0 }}>
                {t("sys_notifications")}
            </div>
            <div className="settings-group">
                <SegmentedRow
                    rowRef={notifyRowRef}
                    highlighted={highlightNotify}
                    label={t("sys_sync_notify_mode")}
                    desc={t("sys_sync_notify_mode_desc")}
                    value={cfg.sync_notify_mode || "failure_only"}
                    options={[
                        { value: "off", label: t("sys_sync_notify_off") },
                        {
                            value: "failure_only",
                            label: t("sys_sync_notify_failure_only"),
                        },
                        { value: "all", label: t("sys_sync_notify_all") },
                    ]}
                    onChange={(v) => void update("gui", "sync_notify_mode", v)}
                />
            </div>

            <div className="settings-group-title">{t("sys_recent_history")}</div>
            <div className="settings-group">
                <ToggleRow
                    label={t("sys_persist_recent_syncs")}
                    desc={t("sys_persist_recent_syncs_desc")}
                    checked={cfg.persist_recent_syncs ?? true}
                    onChange={(v) => update("gui", "persist_recent_syncs", v)}
                />
                {(cfg.persist_recent_syncs ?? true) && (
                    <NumberRow
                        label={t("sys_recent_sync_limit")}
                        desc={t("sys_recent_sync_limit_desc")}
                        value={cfg.recent_sync_limit ?? 100}
                        min={0}
                        unit={(count) => t("unit_items", { count })}
                        onCommit={(v) => update("gui", "recent_sync_limit", v)}
                    />
                )}
            </div>

            <div className="settings-group-title">{t("sys_timeline_interaction")}</div>
            <div className="settings-group">
                <SegmentedRow
                    label={t("sys_timeline_node_action")}
                    desc={t("sys_timeline_node_action_desc")}
                    value={cfg.timeline_node_action || "open_web"}
                    options={[
                        {
                            value: "open_web",
                            label: t("sys_timeline_action_open_web"),
                        },
                        {
                            value: "direct_play",
                            label: t("sys_timeline_action_direct_play"),
                        },
                    ]}
                    onChange={(v) => void update("gui", "timeline_node_action", v)}
                />
                {(cfg.timeline_node_action || "open_web") === "direct_play" && (
                    <SegmentedRow
                        label={t("sys_timeline_episode_target")}
                        desc={t("sys_timeline_episode_target_desc")}
                        value={cfg.timeline_episode_target || "exact_recorded"}
                        options={[
                            {
                                value: "exact_recorded",
                                label: t("sys_timeline_target_exact"),
                            },
                            {
                                value: "next_unwatched",
                                label: t("sys_timeline_target_next_unwatched"),
                            },
                        ]}
                        onChange={(v) => void update("gui", "timeline_episode_target", v)}
                    />
                )}
                <ButtonRow
                    label={t("sys_clear_sessions")}
                    desc={
                        savedSessionCount > 0
                            ? t("sys_clear_sessions_desc", {
                                  count: String(savedSessionCount),
                              })
                            : t("sys_clear_sessions_empty")
                    }
                    button={t("sys_clear_sessions_btn")}
                    danger
                    disabled={savedSessionCount === 0 || clearingSessions}
                    onClick={() => void handleClearSessions()}
                />
            </div>
        </>
    );
}

export default SyncRecordsSection;
