// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { I18nProvider } from "../../i18n/provider";
import VersionPreferSection from "./VersionPreferSection";
import type { ConfigDto } from "./types";

vi.mock("@tauri-apps/api/core", () => ({
    invoke: vi.fn(),
}));

function makeCfg(overrides: Partial<ConfigDto> = {}): ConfigDto {
    return {
        version_prefer: [],
        version_prefer_for_playlist: true,
        playlist_version_selection: "follow_with_prefer",
        version_filter: "",
        subtitle_priority: [],
        sub_extract_priority: [],
        ...overrides,
    } as ConfigDto;
}

describe("VersionPreferSection playlist version selection", () => {
    let container: HTMLDivElement;
    let root: Root;

    beforeEach(() => {
        Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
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

    it("renders a single 3-way segmented control and dispatches playlist.version_selection updates", async () => {
        const update = vi.fn();
        await act(async () => {
            root.render(
                <I18nProvider lang="zh-CN">
                    <VersionPreferSection
                        cfg={makeCfg({
                            version_prefer: ["[LoliHouse]"],
                            playlist_version_selection: "follow_with_prefer",
                        })}
                        update={update}
                    />
                </I18nProvider>,
            );
        });

        const radios = Array.from(
            container.querySelectorAll<HTMLButtonElement>('[role="radio"]'),
        );
        expect(radios).toHaveLength(3);
        expect(radios[1]?.getAttribute("aria-checked")).toBe("true");
        expect(container.querySelector('[role="status"]')).toBeNull();

        await act(async () => {
            radios[2]?.click();
        });
        expect(update).toHaveBeenCalledWith(
            "playlist",
            "version_selection",
            "prefer_only",
        );

        await act(async () => {
            radios[0]?.click();
        });
        expect(update).toHaveBeenCalledWith(
            "playlist",
            "version_selection",
            "follow_only",
        );
    });

    it("shows restrained inline hint only in prefer_only mode without effective keywords", async () => {
        const update = vi.fn();
        const renderWith = async (cfg: ConfigDto) => {
            await act(async () => {
                root.render(
                    <I18nProvider lang="zh-CN">
                        <VersionPreferSection cfg={cfg} update={update} />
                    </I18nProvider>,
                );
            });
        };

        // Empty keywords + prefer_only -> hint visible.
        await renderWith(
            makeCfg({
                version_prefer: [],
                playlist_version_selection: "prefer_only",
            }),
        );
        expect(container.querySelector('[role="status"]')).not.toBeNull();

        // Whitespace-only keywords + prefer_only -> hint still visible.
        await renderWith(
            makeCfg({
                version_prefer: ["", "   "],
                playlist_version_selection: "prefer_only",
            }),
        );
        expect(container.querySelector('[role="status"]')).not.toBeNull();

        // Adding a non-blank keyword hides the hint immediately.
        await renderWith(
            makeCfg({
                version_prefer: ["   ", "[LoliHouse]"],
                playlist_version_selection: "prefer_only",
            }),
        );
        expect(container.querySelector('[role="status"]')).toBeNull();

        // Switching away from prefer_only hides the hint even when keywords are empty.
        await renderWith(
            makeCfg({
                version_prefer: [],
                playlist_version_selection: "follow_with_prefer",
            }),
        );
        expect(container.querySelector('[role="status"]')).toBeNull();
    });
});
