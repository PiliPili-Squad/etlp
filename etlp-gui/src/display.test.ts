import { beforeEach, describe, expect, it, vi } from "vitest";
import { applyDisplay, defaultDisplay, loadDisplay } from "./display";

const FORCED_RESET_KEY = "kiseki-ui-style-forced-reset-v7";
const THEME_DARK_DEFAULT_KEY = "kiseki-theme-dark-default-v1";

describe("display preferences", () => {
    beforeEach(() => {
        localStorage.clear();
        const root = document.documentElement;
        root.removeAttribute("style");
        for (const attr of Array.from(root.attributes)) {
            if (attr.name.startsWith("data-")) root.removeAttribute(attr.name);
        }
    });

    it("defaults new shell and timeline preferences", () => {
        const d = defaultDisplay();
        expect(d.theme).toBe("dark");
        expect(d.navLayout).toBe("topbar");
        expect(d.sidebarCollapsed).toBe(false);
        expect(d.airDepth).toBe(true);
        expect(d.platformColumns).toBe("compact");
        expect(d.navStyle).toBe("boxed");
        expect(d.bgAtmos).toBe("none");
        expect(d.motionLevel).toBe("flow10");
        expect(d.pauseDialOnBlur).toBe(true);
    });

    it("starts fresh installs on dark and keeps subsequent theme choices", () => {
        const first = loadDisplay();
        expect(first.theme).toBe("dark");
        expect(localStorage.getItem(FORCED_RESET_KEY)).toBe("1");
        expect(localStorage.getItem(THEME_DARK_DEFAULT_KEY)).toBe("1");

        localStorage.setItem("etlp-display", JSON.stringify({ theme: "light" }));
        expect(loadDisplay().theme).toBe("light");

        localStorage.setItem("etlp-display", JSON.stringify({ theme: "system" }));
        expect(loadDisplay().theme).toBe("system");
    });

    it("migrates upgraded records to dark once without clearing other prefs", () => {
        localStorage.setItem(FORCED_RESET_KEY, "1");
        localStorage.setItem(
            "etlp-display",
            JSON.stringify({
                theme: "system",
                uiStyle: "nord",
                fontSize: 15,
            }),
        );
        const migrated = loadDisplay();
        expect(migrated.theme).toBe("dark");
        expect(migrated.uiStyle).toBe("nord");
        expect(migrated.fontSize).toBe(15);
        expect(localStorage.getItem(THEME_DARK_DEFAULT_KEY)).toBe("1");

        const persisted = JSON.parse(localStorage.getItem("etlp-display") ?? "{}");
        expect(persisted.theme).toBe("dark");

        // Subsequent manual switch to light is preserved.
        localStorage.setItem(
            "etlp-display",
            JSON.stringify({ ...persisted, theme: "light" }),
        );
        expect(loadDisplay().theme).toBe("light");
    });

    it("does not mark migrations done when persisting etlp-display fails", () => {
        localStorage.setItem(FORCED_RESET_KEY, "1");
        localStorage.setItem(
            "etlp-display",
            JSON.stringify({ theme: "light", uiStyle: "nord" }),
        );
        const origSetItem = Storage.prototype.setItem;
        const spy = vi.spyOn(Storage.prototype, "setItem").mockImplementation(function (
            this: Storage,
            key: string,
            value: string,
        ) {
            if (key === "etlp-display") {
                throw new Error("QuotaExceededError");
            }
            return origSetItem.call(this, key, value);
        });
        try {
            const loaded = loadDisplay();
            expect(loaded.theme).toBe("dark");
            expect(localStorage.getItem(THEME_DARK_DEFAULT_KEY)).toBeNull();
        } finally {
            spy.mockRestore();
        }
    });

    it("normalizes invalid saved theme values to dark", () => {
        localStorage.setItem(FORCED_RESET_KEY, "1");
        localStorage.setItem(THEME_DARK_DEFAULT_KEY, "1");
        localStorage.setItem("etlp-display", JSON.stringify({ theme: "sepia" }));
        expect(loadDisplay().theme).toBe("dark");
    });

    it("loads legacy saved display and maps instant motion to standard", () => {
        localStorage.setItem(FORCED_RESET_KEY, "1");
        localStorage.setItem(THEME_DARK_DEFAULT_KEY, "1");
        localStorage.setItem(
            "etlp-display",
            JSON.stringify({
                theme: "dark",
                uiStyle: "kiseki",
                navStyle: "flat",
                bgAtmos: "mist",
                motionLevel: "instant",
                showTopbarStatus: true,
                fontSize: 14,
            }),
        );
        const d = loadDisplay();
        expect(d.theme).toBe("dark");
        expect(d.navStyle).toBe("flat");
        expect(d.bgAtmos).toBe("mist");
        expect(d.motionLevel).toBe("flow10");
        expect(d.showTopbarStatus).toBe(true);
        expect(d.fontSize).toBe(14);
        // New fields fall back to their backward-compatible defaults.
        expect(d.navLayout).toBe("topbar");
        expect(d.sidebarCollapsed).toBe(false);
        expect(d.airDepth).toBe(true);
        expect(d.platformColumns).toBe("compact");
        expect(d.pauseDialOnBlur).toBe(true);
    });

    it("preserves static motion and explicit pauseDialOnBlur=false", () => {
        localStorage.setItem(FORCED_RESET_KEY, "1");
        localStorage.setItem(THEME_DARK_DEFAULT_KEY, "1");
        localStorage.setItem(
            "etlp-display",
            JSON.stringify({
                motionLevel: "static",
                pauseDialOnBlur: false,
            }),
        );
        const d = loadDisplay();
        expect(d.motionLevel).toBe("static");
        expect(d.pauseDialOnBlur).toBe(false);
    });

    it("keeps explicit new values and normalizes invalid ones", () => {
        localStorage.setItem(FORCED_RESET_KEY, "1");
        localStorage.setItem(THEME_DARK_DEFAULT_KEY, "1");
        localStorage.setItem(
            "etlp-display",
            JSON.stringify({
                navLayout: "console",
                sidebarCollapsed: true,
                airDepth: false,
                platformColumns: "equal",
            }),
        );
        let d = loadDisplay();
        expect(d.navLayout).toBe("console");
        expect(d.sidebarCollapsed).toBe(true);
        expect(d.airDepth).toBe(false);
        expect(d.platformColumns).toBe("equal");

        localStorage.setItem(
            "etlp-display",
            JSON.stringify({
                navLayout: "bogus",
                sidebarCollapsed: "yes",
                airDepth: "nope",
                platformColumns: "wide",
                motionLevel: "bogus",
                pauseDialOnBlur: "yes",
            }),
        );
        d = loadDisplay();
        expect(d.navLayout).toBe("topbar");
        expect(d.sidebarCollapsed).toBe(false);
        expect(d.airDepth).toBe(true);
        expect(d.platformColumns).toBe("compact");
        expect(d.motionLevel).toBe("flow10");
        expect(d.pauseDialOnBlur).toBe(true);
    });

    it("exposes root data attributes for shell and appearance options", () => {
        applyDisplay({
            ...defaultDisplay(),
            navLayout: "console",
            airDepth: false,
            platformColumns: "equal",
        });
        const root = document.documentElement;
        expect(root.getAttribute("data-nav-layout")).toBe("console");
        expect(root.getAttribute("data-readability")).toBeNull();
        expect(root.getAttribute("data-air-depth")).toBe("off");
        expect(root.getAttribute("data-platform-columns")).toBe("equal");
    });
});
