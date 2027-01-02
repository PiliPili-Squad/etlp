// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../../i18n/provider";
import SyncRecordsSection from "./SyncRecordsSection";
import type { ConfigDto } from "./types";

const invokeMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
    invoke: (...args: unknown[]) => invokeMock(...args),
}));

function makeCfg(overrides: Partial<ConfigDto> = {}): ConfigDto {
    return {
        sync_notify_mode: "failure_only",
        persist_recent_syncs: true,
        recent_sync_limit: 100,
        timeline_node_action: "open_web",
        timeline_episode_target: "exact_recorded",
        ...overrides,
    } as ConfigDto;
}

describe("SyncRecordsSection timeline direct replay controls", () => {
    let container: HTMLDivElement;
    let root: Root;

    beforeEach(() => {
        Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
        invokeMock.mockReset();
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

    it("hides episode target in open_web mode, disables clear button at 0 sessions, refreshes on focus, and reveals target in direct_play mode", async () => {
        let sessionCount = 0;
        invokeMock.mockImplementation(async (cmd: string) => {
            if (cmd === "query_timeline_session_availability") {
                return { by_record_id: {}, saved_session_count: sessionCount };
            }
            return undefined;
        });

        const update = vi.fn();
        await act(async () => {
            root.render(
                <I18nProvider lang="zh-CN">
                    <SyncRecordsSection
                        cfg={makeCfg({ timeline_node_action: "open_web" })}
                        update={update}
                        staticMotion={false}
                    />
                </I18nProvider>,
            );
        });

        // Episode target segmented control is hidden in default open_web mode.
        expect(container.textContent).not.toContain("剧集播放目标");
        const clearBtn = Array.from(
            container.querySelectorAll<HTMLButtonElement>("button"),
        ).find((b) => b.textContent?.trim() === "清除");
        expect(clearBtn).toBeDefined();
        expect(clearBtn?.disabled).toBe(true);
        expect(container.textContent).toContain("0 条");

        // Returning focus after a browser play captures a session refreshes count.
        sessionCount = 1;
        await act(async () => {
            window.dispatchEvent(new Event("focus"));
            await Promise.resolve();
        });
        expect(clearBtn?.disabled).toBe(false);
        expect(container.textContent).toContain("1 条");

        // Switch to direct_play -> episode target row appears.
        await act(async () => {
            root.render(
                <I18nProvider lang="zh-CN">
                    <SyncRecordsSection
                        cfg={makeCfg({ timeline_node_action: "direct_play" })}
                        update={update}
                        staticMotion={false}
                    />
                </I18nProvider>,
            );
        });
        expect(container.textContent).toContain("剧集播放目标");

        const nextBtn = Array.from(
            container.querySelectorAll<HTMLButtonElement>('[role="radio"]'),
        ).find((b) => b.textContent?.includes("同季续播下一未看集"));
        expect(nextBtn).toBeDefined();
        await act(async () => {
            nextBtn?.click();
        });
        expect(update).toHaveBeenCalledWith(
            "gui",
            "timeline_episode_target",
            "next_unwatched",
        );
    });

    it("keeps clear sessions button enabled in open_web mode when leftover sessions exist and clears them", async () => {
        invokeMock.mockImplementation(async (cmd: string) => {
            if (cmd === "query_timeline_session_availability") {
                return { by_record_id: {}, saved_session_count: 2 };
            }
            if (cmd === "clear_media_server_sessions") {
                return 2;
            }
            return undefined;
        });

        const addToast = vi.fn();
        await act(async () => {
            root.render(
                <I18nProvider lang="zh-CN">
                    <SyncRecordsSection
                        cfg={makeCfg({ timeline_node_action: "open_web" })}
                        update={vi.fn()}
                        addToast={addToast}
                        staticMotion={false}
                    />
                </I18nProvider>,
            );
        });

        const clearBtn = Array.from(
            container.querySelectorAll<HTMLButtonElement>("button"),
        ).find((b) => b.textContent?.trim() === "清除");
        expect(clearBtn).toBeDefined();
        expect(clearBtn?.disabled).toBe(false);
        expect(container.textContent).toContain("2 条");

        await act(async () => {
            clearBtn?.click();
        });
        expect(invokeMock).toHaveBeenCalledWith("clear_media_server_sessions");
        expect(addToast).toHaveBeenCalledWith(expect.stringContaining("2"));
        expect(clearBtn?.disabled).toBe(true);
    });
});
