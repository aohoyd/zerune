const ui = require("@opencode/ui");

function weekly(i18n, windows) {
    const week = windows.find((window) => window.label === "Week");
    if (!week) return { used: null, remaining: i18n.T("usage.unavailable") };
    const left = week.used > 99.5 && week.used < 100 ? "<1" : String(Math.round(100 - week.used));
    return { used: week.used, remaining: i18n.T("usage.remaining", { percent: left }) };
}

function header(i18n, windows) {
    const { used, remaining } = weekly(i18n, windows);
    const color = used >= 95 ? "status-danger" : used >= 80 ? "status-warning" : "accent";
    return {
        label: i18n.T("usage.week") + " " + remaining,
        circle: ui.progressCircle({
            appearance: "compact",
            size: 16,
            percentage: used ?? 0,
            ...(used == null ? { track: "accent-subtle" } : { progress: color }),
        }),
    };
}

module.exports = { weekly, header };
