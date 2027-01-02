// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../i18n/provider";
import Overview from "./Overview";

const invokeMock = vi.fn();
const openUrlMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
    invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("@tauri-apps/api/event", () => ({
    listen: vi.fn().mockResolvedValue(() => {}),
}));

vi.mock("@tauri-apps/plugin-opener", () => ({
    openUrl: (...args: unknown[]) => openUrlMock(...args),
}));

vi.mock("../hooks/useWindowActivity", () => ({
    useWindowActivity: () => ({
        focused: true,
        minimized: false,
        documentVisible: true,
    }),
}));

const NOW = Date.now();

const EMBY_REC = {
    id: 101,
    timestamp_ms: NOW - 1000,
    title: "葬送的芙莉莲 S1",
    series_title: "葬送的芙莉莲",
    season_label: "S1",
    watched_summary: "E05",
    backfill_count: 0,
    is_movie: false,
    results: [],
    playback: {
        server: "emby",
        item_id: "emby-ep-5",
        series_id: "series-1",
        season_number: 1,
        index: 5,
        item_type: "Episode",
        web_url: "https://emby.example/web/index.html#!/item?id=emby-ep-5",
    },
};

const PLEX_REC = {
    id: 102,
    timestamp_ms: NOW - 2000,
    title: "Plex Show",
    series_title: "Plex Show",
    season_label: "S1",
    watched_summary: "E01",
    backfill_count: 0,
    is_movie: false,
    results: [],
    playback: {
        server: "plex",
        item_id: "plex-1",
        series_id: null,
        season_number: 1,
        index: 1,
        item_type: "Episode",
        web_url: "https://app.plex.tv/desktop#!/item/1",
    },
};

const NO_WEB_REC = {
    id: 103,
    timestamp_ms: NOW - 3000,
    title: "No Web Url Movie",
    series_title: "No Web Url Movie",
    season_label: null,
    watched_summary: "",
    backfill_count: 0,
    is_movie: true,
    results: [],
    playback: {
        server: "jellyfin",
        item_id: "jf-mov-1",
        series_id: null,
        season_number: null,
        index: null,
        item_type: "Movie",
        web_url: null,
    },
};

describe("Overview timeline direct replay interactions", () => {
    let container: HTMLDivElement;
    let root: Root;

    beforeEach(() => {
        Object.assign(globalThis, {
            IS_REACT_ACT_ENVIRONMENT: true,
            ResizeObserver: class {
                observe() {}
                unobserve() {}
                disconnect() {}
            },
        });
        localStorage.clear();
        localStorage.setItem("kiseki-home-curtain", "open");
        invokeMock.mockReset();
        openUrlMock.mockReset();
        openUrlMock.mockResolvedValue(undefined);
        container = document.createElement("div");
        document.body.appendChild(container);
        root = createRoot(container);
    });

    afterEach(async () => {
        await act(async () => {
            root.unmount();
        });
        container.remove();
    });

    async function flush() {
        await act(async () => {
            await Promise.resolve();
            await new Promise((r) => setTimeout(r, 20));
        });
    }

    it("launches direct replay on left-click, opens web on Ctrl+click/middle-click/secondary button (not right-click/Shift/Alt), ignores Plex, and refreshes on focus & 401", async () => {
        let availabilityCount = 0;
        const hasSession101 = true;
        const addToast = vi.fn();

        invokeMock.mockImplementation(
            async (cmd: string, args?: Record<string, unknown>) => {
                if (cmd === "get_config") {
                    return {
                        timeline_node_action: "direct_play",
                        timeline_episode_target: "exact_recorded",
                        bangumi_enabled: false,
                        trakt_enabled: false,
                    };
                }
                if (cmd === "get_recent_syncs_page") {
                    return {
                        records: [EMBY_REC, PLEX_REC, NO_WEB_REC],
                        total: 3,
                        today_total: 3,
                    };
                }
                if (cmd === "get_recent_playback_errors") {
                    return [];
                }
                if (cmd === "query_timeline_session_availability") {
                    availabilityCount += 1;
                    return {
                        by_record_id: {
                            "101": hasSession101,
                            "103": true,
                        },
                        saved_session_count: hasSession101 ? 2 : 1,
                    };
                }
                if (cmd === "trigger_timeline_direct_replay") {
                    const recordId = args?.recordId;
                    if (recordId === 101 && hasSession101) {
                        return {
                            status: "accepted",
                            title: "葬送的芙莉莲",
                            season_number: 1,
                            episode_index: 5,
                            is_movie: false,
                        };
                    }
                    if (recordId === 103) {
                        return {
                            status: "fallback_open_web",
                            reason: "auth_expired_401",
                            web_url: null,
                            session_cleared: true,
                        };
                    }
                }
                return undefined;
            },
        );

        await act(async () => {
            root.render(
                <I18nProvider lang="zh-CN">
                    <Overview
                        addToast={addToast}
                        status={{ running: true, port: 58000, uptime_secs: 12 }}
                        staticMotion
                        onOpenBangumiMapping={vi.fn()}
                        onOpenSync={vi.fn()}
                        onToggleService={vi.fn()}
                        serviceBusy={false}
                        configRev={1}
                    />
                </I18nProvider>,
            );
        });
        await flush();

        const embyRow = container.querySelector<HTMLElement>('[data-record-id="101"]');
        const plexRow = container.querySelector<HTMLElement>('[data-record-id="102"]');
        const noWebRow = container.querySelector<HTMLElement>('[data-record-id="103"]');
        expect(embyRow).not.toBeNull();
        expect(plexRow).not.toBeNull();
        expect(noWebRow).not.toBeNull();

        // Emby with unique session + web_url renders stealth secondary open-web button.
        const secBtn = embyRow?.querySelector<HTMLButtonElement>(".tl-open-web-btn");
        expect(secBtn).not.toBeNull();
        // Plex and no-web-url records must NOT render secondary open-web button.
        expect(plexRow?.querySelector(".tl-open-web-btn")).toBeNull();
        expect(noWebRow?.querySelector(".tl-open-web-btn")).toBeNull();

        // Left-click Emby node -> direct replay accepted toast with title + S1E5.
        const embyNode = embyRow?.querySelector<HTMLButtonElement>(".tl-node-btn");
        await act(async () => {
            embyNode?.click();
        });
        await flush();
        expect(invokeMock).toHaveBeenCalledWith("trigger_timeline_direct_replay", {
            recordId: 101,
        });
        expect(addToast).toHaveBeenCalledWith(
            expect.stringContaining("葬送的芙莉莲 S1E5"),
        );
        expect(openUrlMock).not.toHaveBeenCalled();

        // Ctrl+left-click and middle-click Emby node -> open web_url directly.
        await act(async () => {
            embyNode?.dispatchEvent(
                new MouseEvent("click", {
                    bubbles: true,
                    cancelable: true,
                    ctrlKey: true,
                }),
            );
        });
        expect(openUrlMock).toHaveBeenCalledWith(EMBY_REC.playback.web_url);

        openUrlMock.mockClear();
        await act(async () => {
            embyNode?.dispatchEvent(
                new MouseEvent("auxclick", {
                    bubbles: true,
                    cancelable: true,
                    button: 1,
                }),
            );
        });
        expect(openUrlMock).toHaveBeenCalledWith(EMBY_REC.playback.web_url);

        // Right-click / Shift+click / Alt+click must NOT open web_url.
        openUrlMock.mockClear();
        await act(async () => {
            embyNode?.dispatchEvent(
                new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
            );
        });
        expect(openUrlMock).not.toHaveBeenCalled();

        // Window focus refreshes session availability immediately.
        const beforeFocusAvail = availabilityCount;
        await act(async () => {
            window.dispatchEvent(new Event("focus"));
        });
        await flush();
        expect(availabilityCount).toBeGreaterThan(beforeFocusAvail);

        // Secondary stealth button -> opens web_url directly.
        openUrlMock.mockClear();
        await act(async () => {
            secBtn?.click();
        });
        expect(openUrlMock).toHaveBeenCalledWith(EMBY_REC.playback.web_url);

        // Plex node click -> opens web_url directly, NEVER calls direct replay.
        openUrlMock.mockClear();
        const plexNode = plexRow?.querySelector<HTMLButtonElement>(".tl-node-btn");
        await act(async () => {
            plexNode?.click();
        });
        expect(openUrlMock).toHaveBeenCalledWith(PLEX_REC.playback.web_url);

        // No-web-url Jellyfin node on 401 -> refreshes availability, toasts error, does NOT call openUrl.
        openUrlMock.mockClear();
        const beforeAvail = availabilityCount;
        const noWebNode = noWebRow?.querySelector<HTMLButtonElement>(".tl-node-btn");
        await act(async () => {
            noWebNode?.click();
        });
        await flush();
        expect(openUrlMock).not.toHaveBeenCalled();
        expect(availabilityCount).toBeGreaterThan(beforeAvail);
        expect(addToast).toHaveBeenCalledWith(
            expect.stringContaining("登录状态已失效"),
            true,
        );
    });
});
