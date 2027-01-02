import { invoke } from "@tauri-apps/api/core";
import { useI18n } from "../../i18n";
import { SegmentedRow, TagListRow, TextareaRow } from "./rows";
import { reorder, type ConfigDto } from "./types";

// ── Version prefer ─────────────────────────────────────────────────────────────

function VersionPreferSection({
    cfg,
    update,
}: {
    cfg: ConfigDto;
    update: (s: string, k: string, v: unknown) => void;
}) {
    const t = useI18n();
    const hasEffectivePrefer = cfg.version_prefer.some(
        (keyword) => keyword.trim().length > 0,
    );
    const showPreferEmptyHint =
        cfg.playlist_version_selection === "prefer_only" && !hasEffectivePrefer;

    return (
        <>
            <div className="settings-group-title" style={{ marginTop: 0 }}>
                {t("vp_priority")}
            </div>
            <div className="settings-group">
                <TagListRow
                    label={t("vp_keywords")}
                    desc={t("vp_keywords_desc")}
                    tags={cfg.version_prefer}
                    placeholder={t("vp_keywords_placeholder")}
                    onAdd={(tag) =>
                        update("dev", "version_prefer", [...cfg.version_prefer, tag])
                    }
                    onRemove={(i) =>
                        update(
                            "dev",
                            "version_prefer",
                            cfg.version_prefer.filter((_, j) => j !== i),
                        )
                    }
                    onReorder={(from, to) =>
                        update(
                            "dev",
                            "version_prefer",
                            reorder(cfg.version_prefer, from, to),
                        )
                    }
                />
                <SegmentedRow
                    label={t("vp_playlist")}
                    desc={t("vp_playlist_desc")}
                    value={cfg.playlist_version_selection}
                    options={[
                        {
                            value: "follow_only",
                            label: t("vp_playlist_follow_only"),
                        },
                        {
                            value: "follow_with_prefer",
                            label: t("vp_playlist_follow_with_prefer"),
                        },
                        {
                            value: "prefer_only",
                            label: t("vp_playlist_prefer_only"),
                        },
                    ]}
                    onChange={(v) => update("playlist", "version_selection", v)}
                />
                {showPreferEmptyHint && (
                    <div className="settings-note" role="status">
                        {t("vp_playlist_prefer_only_empty_hint")}
                    </div>
                )}
                <TextareaRow
                    label={t("vp_filter")}
                    desc={t("vp_filter_desc")}
                    value={cfg.version_filter}
                    placeholder={t("vp_filter_placeholder")}
                    collapsible
                    onCommit={(v) => update("playlist", "version_filter", v)}
                    validate={async (v) => {
                        if (!v.trim()) return null;
                        try {
                            await invoke("validate_regex", { pattern: v });
                            return { ok: true, text: t("vp_filter_valid") };
                        } catch (e) {
                            const detail = typeof e === "string" ? e : "";
                            return {
                                ok: false,
                                text: detail
                                    ? `${t("vp_filter_invalid")}: ${detail}`
                                    : t("vp_filter_invalid"),
                            };
                        }
                    }}
                />
            </div>
            <div className="settings-group-title">{t("vp_subtitle")}</div>
            <div className="settings-group">
                <TagListRow
                    label={t("vp_sub_priority")}
                    desc={t("vp_sub_priority_desc")}
                    tags={cfg.subtitle_priority}
                    placeholder={t("vp_sub_priority_placeholder")}
                    onAdd={(tag) =>
                        update("dev", "subtitle_priority", [
                            ...cfg.subtitle_priority,
                            tag,
                        ])
                    }
                    onRemove={(i) =>
                        update(
                            "dev",
                            "subtitle_priority",
                            cfg.subtitle_priority.filter((_, j) => j !== i),
                        )
                    }
                    onReorder={(from, to) =>
                        update(
                            "dev",
                            "subtitle_priority",
                            reorder(cfg.subtitle_priority, from, to),
                        )
                    }
                />
                <TagListRow
                    label={t("vp_sub_extract")}
                    desc={t("vp_sub_extract_desc")}
                    tags={cfg.sub_extract_priority}
                    placeholder={t("vp_sub_extract_placeholder")}
                    onAdd={(tag) =>
                        update("dev", "sub_extract_priority", [
                            ...cfg.sub_extract_priority,
                            tag,
                        ])
                    }
                    onRemove={(i) =>
                        update(
                            "dev",
                            "sub_extract_priority",
                            cfg.sub_extract_priority.filter((_, j) => j !== i),
                        )
                    }
                    onReorder={(from, to) =>
                        update(
                            "dev",
                            "sub_extract_priority",
                            reorder(cfg.sub_extract_priority, from, to),
                        )
                    }
                />
            </div>
        </>
    );
}

export default VersionPreferSection;
