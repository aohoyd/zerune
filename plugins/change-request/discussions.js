const { target } = require("./post");
const { run } = require("./provider");

function githubPosition(note, request, file, threaded) {
    const original = threaded && note.original_commit_id && note.original_line &&
        (!note.line || note.original_commit_id !== note.commit_id);
    const head = original ? note.original_commit_id : note.commit_id;
    const line = original ? note.original_line : note.line;
    const start = original ? note.original_start_line : note.start_line;
    // GitHub reports the destination name. Only a matching patch establishes the source of a rename.
    const current = head && head === request.head && !original;
    return {
        head_sha: head, base_sha: current || !threaded ? request.base : null,
        old_path: current || !threaded ? file?.oldPath || note.path : note.path,
        new_path: note.path,
        old_line: note.side === "LEFT" ? line : null,
        new_line: note.side === "RIGHT" ? line : null,
        line_range: start ? { start: { [note.start_side === "LEFT" ? "old_line" : "new_line"]: start } } : null,
    };
}

function placement(position) {
    if (!position) return { kind: "general" };
    const paths = { oldPath: position.old_path, newPath: position.new_path };
    const range = position.line_range;
    const side = range?.end?.type === "old" || !(range?.end?.new_line || position.new_line) ? "old" : "new";
    const endLine = range?.end?.[side + "_line"] || position[side + "_line"];
    const startLine = range ? range.start?.[side + "_line"] : endLine;
    if (!endLine || !startLine || startLine > endLine) return { kind: "file", ...paths };
    return { kind: "inline", ...paths, side, startLine, endLine };
}

// Read only complete, single-side ranges from one hunk. Process each file once per side,
// even when many threads refer to the same patch.
function excerpts(request, records, files, gitlab) {
    if (!request.head || !request.base) return;
    const byPath = new Map();
    for (const { placement: p, snapshot } of records) {
        if (p.kind !== "inline" || snapshot.head !== request.head || snapshot.base !== request.base ||
            p.endLine - p.startLine >= 128 || !p.newPath || files.get(p.newPath)?.oldPath !== p.oldPath) continue;
        if (!byPath.has(p.newPath)) byPath.set(p.newPath, { old: [], new: [] });
        byPath.get(p.newPath)[p.side].push(p);
    }
    let remaining = 512 * 1024;
    for (const [path, groups] of byPath) {
        const lines = request.patches[path].split("\n");
        for (const side of ["old", "new"]) {
            const pending = groups[side].sort((a, b) => b.endLine - a.endLine);
            if (!pending.length) continue;
            const old = side === "old";
            let first, source = [];
            for (const line of lines) {
                const h = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
                if (h) {
                    first = Number(h[old ? 1 : 2]);
                    source = [];
                } else if (first != null && (line[0] === " " || line[0] === (old ? "-" : "+"))) {
                    source.push(line.slice(1).replace(/\r$/, ""));
                    const end = first + source.length - 1;
                    while (pending.length && pending[pending.length - 1].endLine <= end) {
                        const p = pending.pop();
                        if (p.startLine < first) continue;
                        const text = source.slice(p.startLine - first, p.endLine - first + 1).join("\n");
                        if (text.length > Math.min(16384, remaining)) continue;
                        remaining -= text.length;
                        p.excerpt = text;
                        // GitHub's baseRefOid is a target tip, not necessarily the diff's merge base.
                        if (old && gitlab) p.sourceVersion = "git:" + request.base;
                    }
                    if (!pending.length) break;
                }
            }
        }
    }
}

async function load(process, directory, request, snapshot, threaded = false) {
    const forge = target(request.url);
    const gitlab = forge.cli === "glab";
    const records = [];
    const files = new Map(snapshot.files.map((file) => [file.newPath, file]));
    const threads = new Map();
    function append(note, position, threadId, summary) {
        if (note.system || !note.body) return;
        const marker = /\n*<!-- rune-review-comment-([^\s]+) -->$/.exec(note.body);
        const kind = summary ? "review-" : position ? "line-" : "general-";
        const record = {
            id: "forge-" + kind + note.id,
            url: request.url + (gitlab ? "#note_" : summary ? "#pullrequestreview-" :
                position ? "#discussion_r" : "#issuecomment-") + note.id,
            localId: marker?.[1],
            body: marker ? note.body.slice(0, marker.index) : note.body,
            author: { kind: "forge", label: note.author?.username || note.user?.login || "Reviewer" },
            // The PR base is useful for snapshot matching, but only GitLab supplies the old file revision.
            snapshot: { head: position?.head_sha || note.commit_id, base: position?.base_sha,
                oldSource: gitlab ? position?.base_sha : null },
            placement: placement(position),
        };
        if (!threaded) {
            if (record.placement.kind === "file") record.placement = { kind: "general" };
            return records.push(record);
        }
        record.createdAt = note.created_at;
        record.noteId = note.id;
        if (!threadId) return records.push(record);
        record.threadId = String(threadId);
        if (!threads.has(threadId)) threads.set(threadId, []);
        threads.get(threadId).push(record);
    }
    const routes = gitlab ? [forge.inline] : [forge.general, forge.inline];
    if (threaded && !gitlab) routes.push(forge.inline.replace(/comments$/, "reviews"));
    for (const route of routes) {
        for (let page = 1; ; page++) {
            const data = await run(process, directory, forge.cli, ["api", "--hostname", forge.host,
                route + "?per_page=100&page=" + page]);
            const items = JSON.parse(data);
            for (const item of items) {
                if (gitlab) {
                    const position = (note) => (threaded && note.original_position) || note.position;
                    const parent = item.notes.find(position);
                    for (const note of item.notes)
                        append(note, position(note) || (parent && position(parent)), item.individual_note === false && item.id);
                } else if (route === forge.inline) {
                    append(item, githubPosition(item, request, files.get(item.path), threaded), item.in_reply_to_id || item.id);
                } else append(item, null, null, route !== forge.general);
            }
            if (items.length < 100) break;
        }
    }
    if (!threaded) return records;
    for (const [id, notes] of threads) {
        // Replies can precede their root on a different page. Keep orphaned conversations readable.
        notes.sort((a, b) => a.noteId - b.noteId);
        const index = gitlab ? 0 : notes.findIndex((note) => note.noteId === id);
        const [root] = notes.splice(Math.max(0, index), 1);
        if (index < 0) delete root.threadId;
        root.replies = notes;
        records.push(root);
    }
    excerpts(request, records, files, gitlab);
    return records;
}
module.exports = { load };
