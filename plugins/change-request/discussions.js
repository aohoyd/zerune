const { target } = require("./post");
const { run } = require("./provider");

async function load(process, directory, request, snapshot) {
    const forge = target(request.url);
    const gitlab = forge.cli === "glab";
    const records = [];
    const files = new Map(snapshot.files.map((file) => [file.newPath, file]));
    function append(note, position) {
        if (note.system || !note.body) return;
        const line = position?.new_line || position?.old_line;
        const side = position?.new_line ? "new" : "old";
        const range = position?.line_range;
        const start = range?.start?.[side + "_line"];
        const end = range?.end?.[side + "_line"] || line;
        const marker = /\n*<!-- rune-review-comment-([^\s]+) -->$/.exec(note.body);
        records.push({
            id: "forge-" + (position ? "line-" : "general-") + note.id,
            localId: marker?.[1],
            body: marker ? note.body.slice(0, marker.index) : note.body,
            author: { kind: "forge", label: note.author?.username || note.user?.login || "Reviewer" },
            snapshot: { head: position?.head_sha, base: position?.base_sha },
            placement: line ? { kind: "inline", oldPath: position.old_path, newPath: position.new_path,
                side, startLine: start && start <= end ? start : end, endLine: end } : { kind: "general" },
        });
    }
    for (const route of gitlab ? [forge.inline] : [forge.general, forge.inline]) {
        for (let page = 1; ; page++) {
            const data = await run(process, directory, forge.cli, ["api", "--hostname", forge.host,
                route + "?per_page=100&page=" + page]);
            const items = JSON.parse(data);
            for (const item of items) {
                if (gitlab) {
                    const parent = item.notes.find((note) => note.position)?.position;
                    for (const note of item.notes) append(note, note.position || parent);
                } else {
                    const file = files.get(item.path);
                    append(item, route === forge.inline ? { head_sha: item.commit_id, base_sha: request.base,
                        old_path: file?.oldPath || item.path, new_path: file?.newPath || item.path,
                        line_range: { start: {
                            old_line: item.start_side === "LEFT" ? item.start_line : null,
                            new_line: item.start_side === "RIGHT" ? item.start_line : null,
                        } },
                        old_line: item.side === "LEFT" ? item.line : null,
                        new_line: item.side === "RIGHT" ? item.line : null } : null);
                }
            }
            if (items.length < 100) break;
        }
    }
    return records;
}
module.exports = { load };
