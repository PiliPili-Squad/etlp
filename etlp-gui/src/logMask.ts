// Display-only anonymizer for the Logs view. Heuristically redacts values that
// could identify a user or private media server when sharing a screenshot.
// It never touches the on-disk log file — file redaction is governed by `mix_log`.

const PUBLIC_DOMAINS = [
    "github.com",
    "githubusercontent.com",
    "bgm.tv",
    "bangumi.tv",
    "chii.in",
    "trakt.tv",
    "themoviedb.org",
    "tmdb.org",
    "greasyfork.org",
];

const ALREADY_MASKED_MARKERS = [
    "_mix_host_",
    "_hide_api_key_",
    "_hide_user_",
    "_hide_id_",
    "_hide_ip_",
    "***",
];

const NON_SECRET_LITERALS = new Set([
    "",
    "true",
    "false",
    "null",
    "none",
    "some",
    "nil",
    "-",
    ".",
]);

export function isPublicOrLocalHost(host: string): boolean {
    const trimmed = host.trim().replace(/^\[/, "").replace(/\]$/, "").replace(/\.+$/, "");
    if (!trimmed) return true;
    const lower = trimmed.toLowerCase();
    if (
        lower === "localhost" ||
        lower === "127.0.0.1" ||
        lower === "::1" ||
        lower === "0.0.0.0"
    ) {
        return true;
    }
    return PUBLIC_DOMAINS.some(
        (domain) => lower === domain || lower.endsWith(`.${domain}`),
    );
}

function isAlreadyMasked(value: string): boolean {
    return ALREADY_MASKED_MARKERS.some((m) => value.includes(m));
}

function isValidIpv4(host: string): boolean {
    const parts = host.split(".");
    if (parts.length !== 4) return false;
    return parts.every((p) => {
        if (!/^\d{1,3}$/.test(p)) return false;
        const n = Number(p);
        return n >= 0 && n <= 255;
    });
}

function redactHostOnly(host: string): string {
    if (!host || isAlreadyMasked(host) || isPublicOrLocalHost(host)) {
        return host;
    }
    if (isValidIpv4(host)) {
        return "***.***.***.***";
    }
    const keep = host.slice(0, Math.floor(host.length / 2));
    return `${keep}***`;
}

function replaceKvIfSecret(line: string, re: RegExp, placeholder: string): string {
    return line.replace(re, (full, prefix: string, value: string) => {
        if (isAlreadyMasked(value) || NON_SECRET_LITERALS.has(value.toLowerCase())) {
            return full;
        }
        return `${prefix}${placeholder}`;
    });
}

const SECRET_KV_RE =
    /\b((?:api[_-]?key|access[_-]?token|refresh[_-]?token|auth[_-]?token|id[_-]?token|token|x-emby-token|x-mediabrowser-token|x-plex-token|client[_-]?id|client[_-]?secret|trakt-api-key|password|passwd|secret)["']?\s*[:=]\s*["']?)([^\s"'&,})<>]+)/gi;

const DEVICE_ID_KV_RE =
    /\b((?:device[_-]?id|x-emby-device-id|play[_-]?session[_-]?id)["']?\s*[:=]\s*["']?)([^\s"'&,})<>]+)/gi;

const USER_ID_KV_RE = /\b((?:user[_-]?id|userid)["']?\s*[:=]\s*["']?)([^\s"'&,})<>]+)/gi;

const USER_NAME_KV_RE =
    /\b((?:user[_-]?name|username|nickname|user)["']?\s*[:=]\s*["']?)([^\s"'&,})<>]+)/gi;

const HOST_KV_RE =
    /\b((?:netloc|server[_-]?host|host)["']?\s*[:=]\s*["']?)([^\s"'&,})<>]+)/gi;

export function maskUrlHost(line: string): string {
    // Redact embedded proxy/URL credentials first: http://user:pass@host
    const withoutCreds = line.replace(
        /\b((?:https?|socks5h?|wss?):\/\/)([^/\s:@"'<>]+):([^/\s@"'<>]*)@/gi,
        "$1***:***@",
    );
    return withoutCreds.replace(
        /\b((?:https?|socks5h?|wss?):\/\/(?:[^\s/@"'<>]+@)?)(\[[^\]]+\]|[^/\s:"'<>?&#]+)(:\d+)?/gi,
        (_m, prefix: string, host: string, port = "") =>
            `${prefix}${redactHostOnly(host)}${port}`,
    );
}

export function maskSensitive(line: string): string {
    let out = maskUrlHost(line);

    // Bare `netloc=` / `host=` / `server_host=` values without scheme.
    out = out.replace(HOST_KV_RE, (full, prefix: string, value: string) => {
        if (isAlreadyMasked(value) || NON_SECRET_LITERALS.has(value.toLowerCase())) {
            return full;
        }
        const colonIdx = value.lastIndexOf(":");
        let host = value;
        let port = "";
        if (colonIdx > 0 && /^\d+$/.test(value.slice(colonIdx + 1))) {
            host = value.slice(0, colonIdx);
            port = value.slice(colonIdx);
        }
        if (!host.includes(".") && !isValidIpv4(host)) {
            return full;
        }
        return `${prefix}${redactHostOnly(host)}${port}`;
    });

    out = replaceKvIfSecret(out, SECRET_KV_RE, "***");

    // Bearer / Basic tokens in Authorization headers.
    out = out.replace(
        /\b(Bearer|Basic)\s+([^\s"'&,})<>]+)/gi,
        (full, scheme: string, token: string) =>
            isAlreadyMasked(token) ? full : `${scheme} ***`,
    );

    out = replaceKvIfSecret(out, DEVICE_ID_KV_RE, "***");
    out = replaceKvIfSecret(out, USER_ID_KV_RE, "***");
    out = replaceKvIfSecret(out, USER_NAME_KV_RE, "***");

    // User slug embedded in a URL path, e.g. /Users/<id> or /users/alice
    // (preserving Bangumi's `/users/-/` placeholder).
    out = out.replace(
        /(\/users\/)([^/\s"'?&#]+)/gi,
        (full, prefix: string, slug: string) =>
            slug === "-" || isAlreadyMasked(slug) ? full : `${prefix}***`,
    );

    // OS home directory usernames (Windows / macOS / Linux).
    out = out.replace(
        /([A-Za-z]:\\Users\\)([^\\/\s"'<>]+)/gi,
        (full, prefix: string, name: string) => {
            const lower = name.toLowerCase();
            if (
                isAlreadyMasked(name) ||
                lower === "public" ||
                lower === "default" ||
                lower === "temp"
            ) {
                return full;
            }
            return `${prefix}***`;
        },
    );
    out = out.replace(
        /(\/(?:Users|home)\/)([^/\s"'<>]+)/g,
        (full, prefix: string, name: string) => {
            if (isAlreadyMasked(name) || name.toLowerCase() === "shared") {
                return full;
            }
            return `${prefix}***`;
        },
    );

    // Bare non-loopback IPv4 addresses anywhere in the remaining text.
    return out.replace(/\b(\d{1,3}(?:\.\d{1,3}){3})\b/g, (ip) => {
        if (!isValidIpv4(ip) || isPublicOrLocalHost(ip)) {
            return ip;
        }
        return "***.***.***.***";
    });
}
