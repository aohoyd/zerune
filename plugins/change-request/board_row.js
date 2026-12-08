const ui = require("@opencode/ui");
const colors = ["avatar-orange", "avatar-pink", "avatar-blue", "avatar-purple", "avatar-green", "avatar-cyan"];
function avatar(name) {
    let hash = 0;
    for (const token of encodeURIComponent(name).match(/%[0-9A-F]{2}|./g) || []) {
        const byte = token.startsWith("%") ? parseInt(token.slice(1), 16) : token.charCodeAt(0);
        hash = (hash * 31 + byte) % 997;
    }
    const initial = (Array.from(name)[0] || "?").toUpperCase();
    return ui.box({ w: 17, h: 17, radius: 9, center: true, fill: colors[hash % colors.length] }, [
        ui.text(initial, { size: 10, weight: "medium", color: "avatar-text" }),
    ]);
}
function compact(n) {
    return n < 1000 ? String(n) : (n / 1000).toFixed(1).replace(/\.0$/, "") + "k";
}
module.exports = (item, selected, press) => {
    const draft = item.status.includes("Draft"),
        right = [];
    if (item.additions != null && item.deletions != null)
        right.push(
            ui.row({ gap: 6 }, [
                ui.text("+" + compact(item.additions), { size: 12, mono: true, color: "status-success" }),
                ui.text("−" + compact(item.deletions), { size: 12, mono: true, color: "status-danger" }),
            ]),
        );
    const ink = draft ? "text-muted" : "status-success";
    right.push(
        ui.row({ gap: 3, align: "center", radius: 4, px: 5, py: 2, fill: draft ? "badge-muted-bg" : "badge-success-bg" }, [
            ui.icon(draft ? "project-pull-request-draft" : "project-pull-request", { size: 12, color: ink }),
            ui.text(item.number, { size: 11, color: ink }),
        ]),
    );
    const author = item.author || "Unknown author",
        byline = author + (item.status ? " · " + item.status : "");
    return ui.row(
        {
            key: item.url,
            w: "full",
            minH: 64,
            px: 16,
            py: 10,
            gap: 12,
            align: "center",
            role: "button",
            focusable: true,
            label: item.number + " " + item.title + ", " + byline,
            selected,
            hover: "surface-hover",
            press: "surface-press",
            onPress: press,
        },
        [
            ui.col({ grow: 1, minW: 0, gap: 5 }, [
                ui.text(item.title, {
                    size: 14,
                    weight: "medium",
                    color: "text-strong",
                    truncate: true,
                    help: item.title,
                }),
                ui.row({ align: "center", gap: 6 }, [
                    avatar(author),
                    ui.text(byline, { size: 12, color: "text-weak", truncate: true, minW: 0, shrink: true }),
                ]),
            ]),
            ui.col({ align: "end", gap: 5 }, right),
        ],
    );
};
