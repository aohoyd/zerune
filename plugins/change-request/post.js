const provider = require("./provider");
function target(url) {
    const [repo, id] = provider.address(url);
    const gh = repo.host === "github.com";
    const root = gh ? "repos/" + repo.path : "projects/" + repo.path.replace(/\//g, "%2F") + "/merge_requests/" + id;
    return {
        cli: gh ? "gh" : "glab",
        host: repo.host,
        root,
        url,
        general: root + (gh ? "/issues/" + id + "/comments" : "/notes"),
        inline: root + (gh ? "/pulls/" + id + "/comments" : "/discussions"),
    };
}
function endpoints(patch, placement) {
    let old, next, first;
    for (const line of patch.split("\n")) {
        const h = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
        if (h) {
            old = Number(h[1]);
            next = Number(h[2]);
            first = null;
            continue;
        }
        if (old == null || !/^[ +-]/.test(line)) continue;
        const point = { oldPos: old, newPos: next };
        if (line[0] !== "+") point.old = old++;
        if (line[0] !== "-") point.new = next++;
        if (point[placement.side] === placement.startLine) first = point;
        if (first && point[placement.side] === placement.endLine) return { first, last: point };
    }
    return null;
}
async function oldSource(process, cwd, request) {
    const t = target(request.url);
    if (t.cli !== "gh") return request.base;
    // PR diffs start at the merge base. The target tip may have advanced independently.
    return (await provider.run(process, cwd, "gh", ["api", "--hostname", t.host,
        t.root + "/compare/" + request.base + "..." + request.head + "?per_page=1",
        "--jq", ".merge_base_commit.sha"])).trim();
}
async function published(process, cwd, request, p, mergeBase) {
    const t = target(request.url), old = p.side === "old";
    const ref = old ? mergeBase || await oldSource(process, cwd, request) : request.head;
    const args = ["api", "--hostname", t.host];
    if (t.cli === "gh") {
        if (!/^[a-f\d]{40}$/i.test(ref)) return null;
        const path = p.path.split("/").map(encodeURIComponent).join("/");
        args.push(t.root + "/contents/" + path + "?ref=" + ref, "-H", "Accept: application/vnd.github.raw+json");
    } else {
        const project = old ? encodeURIComponent(request.target) : request.source;
        args.push("projects/" + project + "/repository/files/" + encodeURIComponent(p.path) + "/raw?ref=" + ref);
    }
    // Stay below Process.RunAsync's shared 16 MiB stdout/stderr truncation threshold.
    return provider.run(process, cwd, t.cli, args, false, 1024 * 1024);
}
async function locate(process, cwd, request, snapshot, source) {
    const p = source?.placement;
    if (p?.kind !== "line" || !p.excerpt?.trim() || !source.projected) return null;
    const files = (snapshot.files || []).filter(f => (p.side === "old" ? f.oldPath : f.newPath) === p.path);
    if (files.length !== 1) return null;
    const { oldPath, newPath, fullText } = files[0];
    if (!request.patches?.[newPath]) return null;
    let file;
    try {
        file = process ? await published(process, cwd, request, p) : fullText?.[p.side];
    } catch (_) {
        return null;
    }
    return matchRange(request, {oldPath, newPath}, file, p);
}
function matchRange(request, {oldPath, newPath}, file, p) {
    // Count matches in the complete file, including unchanged lines outside the diff.
    if (!file || /[\0\ufffd]/.test(file)) return null;
    if (p.excerpt.split("\n").length !== p.endLine - p.startLine + 1) return null;
    const needle = "\n" + p.excerpt + "\n";
    const text = "\n" + file.replace(/\r\n/g, "\n") + "\n";
    const offset = text.indexOf(needle);
    if (offset < 0 || text.indexOf(needle, offset + 1) !== -1) return null;
    const startLine = text.slice(0, offset).replace(/[^\n]+/g, "").length + 1;
    const endLine = startLine + p.endLine - p.startLine;
    const old = p.side === "old";
    for (const hunk of request.patches[newPath].split(/^@@ /m).slice(1)) {
        const lines = hunk.split("\n");
        const h = /^-(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(lines.shift());
        if (!h) return null;
        const first = Number(h[old ? 1 : 2]);
        if (first > startLine) break;
        const side = lines.filter(line => line[0] === " " || line[0] === (old ? "-" : "+"));
        if (endLine >= first + side.length) continue;
        const excerpt = side.slice(startLine - first, endLine - first + 1)
            .map(line => line.slice(1).replace(/\r$/, "")).join("\n");
        if (excerpt === p.excerpt) return { kind: "inline", oldPath, newPath, side: p.side, startLine, endLine };
        return null;
    }
    return null;
}
// Fetch each pinned side once and discard its text before reading the next.
// A moved line is usable only if the complete published file has one exact
// match and the new patch independently confirms the range on that side.
async function reanchor(process, cwd, request, placements) {
    const groups = new Map(), result = new Map();
    for (const p of placements) {
        if (!p.excerpt?.trim()) continue;
        const path = p.side === "old" ? p.oldPath : p.newPath;
        const key = p.side + ":" + path;
        if (!groups.has(key)) groups.set(key, {path, side: p.side, ranges: []});
        groups.get(key).ranges.push(p);
    }
    let base;
    for (const {path, side, ranges} of groups.values()) {
        const files = request.inventory.filter(f => (side === "old" ? f.oldPath : f.newPath) === path);
        if (files.length !== 1 || files[0].reason) continue;
        let text;
        try {
            if (side === "old" && !base) base = await oldSource(process, cwd, request);
            text = await published(process, cwd, request, {path, side}, base);
        } catch (_) {
            continue;
        }
        for (const p of ranges) {
            const at = matchRange(request, files[0], text, p);
            if (at) result.set(p, {...at, excerpt: p.excerpt,
                sourceVersion: "git:" + (side === "old" ? base : request.head)});
        }
    }
    return result;
}
async function anchor(process, cwd, target, record, loaded) {
    const r = loaded || await provider.load(process, cwd, target.url);
    const s = record.snapshot,
        p = record.placement;
    if (r.url !== target.url || r.base !== s.base || r.head !== s.head || !r.patches[p.newPath]) return null;
    const at = endpoints(r.patches[p.newPath], p);
    if (at && target.cli === "glab") {
        const latest = JSON.parse(
            await provider.run(process, cwd, "glab", [
                "api",
                "--hostname",
                target.host,
                target.root + "/versions?per_page=1",
            ]),
        )[0];
        if (!latest?.start_commit_sha) throw new Error("Could not read the GitLab diff version.");
        if (latest.head_commit_sha !== s.head || latest.base_commit_sha !== s.base) return null;
        at.startSha = latest.start_commit_sha;
    }
    return at;
}
function marker(id) {
    return "<!-- rune-review-comment-" + id + " -->";
}
function glLine(point, hash) {
    return {
        line_code: [hash, point.oldPos, point.newPos].join("_"),
        old_line: point.old,
        new_line: point.new,
        type: point.old == null ? "new" : point.new == null ? "old" : undefined,
    };
}
function payload(record, text, target, at) {
    const body = { body: text + "\n\n" + marker(record.id) };
    if (!at) return body;
    const p = record.placement,
        s = record.snapshot,
        { first, last } = at;
    if (target.cli === "gh") {
        Object.assign(body, {
            commit_id: s.head,
            path: p.newPath,
            line: last[p.side],
            side: p.side === "old" ? "LEFT" : "RIGHT",
        });
        if (p.startLine !== p.endLine)
            Object.assign(body, {
                start_line: first[p.side],
                start_side: p.side === "old" ? "LEFT" : "RIGHT",
            });
    } else {
        const position = {
            position_type: "text",
            base_sha: s.base,
            start_sha: at.startSha,
            head_sha: s.head,
            old_path: p.oldPath,
            new_path: p.newPath,
            old_line: last.old,
            new_line: last.new,
        };
        if (p.startLine !== p.endLine)
            position.line_range = { start: glLine(first, record.pathHash), end: glLine(last, record.pathHash) };
        body.position = position;
    }
    return body;
}
function link(target, id, inline) {
    if (!Number.isSafeInteger(id) || id < 1) throw new Error("The provider returned no comment ID.");
    return target.url + (target.cli === "glab" ? "#note_" : inline ? "#discussion_r" : "#issuecomment-") + id;
}
function comment(target, record, text, at) {
    const p = record.placement, reply = p.kind === "reply";
    let route = at ? target.inline : target.general;
    if (reply) {
        const github = target.cli === "gh";
        if (at || !(github ? /^[1-9]\d*$/.test(p.threadId) : /^[a-f\d]{1,128}$/i.test(p.threadId)))
            throw new Error("Invalid discussion target.");
        route = target.inline + "/" + p.threadId + (github ? "/replies" : "/notes");
    }
    return {route, data: payload(record, text, target, at)};
}
async function write(process, cwd, target, {route, data, rejected, empty}) {
    const out = await process.RunAsync({
        program: target.cli,
        cwd,
        timeout: 45,
        args: [
            "api",
            "--hostname",
            target.host,
            "--method",
            "POST",
            "--include",
            route,
            "--input",
            "-",
            "-H",
            "Content-Type: application/json",
        ],
        stdin: JSON.stringify(data),
        env: { GH_PROMPT_DISABLED: "1", GIT_TERMINAL_PROMPT: "0", NO_COLOR: "1" },
    });
    // Transport failures and unreadable responses are ambiguous. Only an
    // explicit rejection from the API can safely release a durable intent.
    const status = /^HTTP\/[\d.]+ (\d{3})\b/.exec(out.stdout || "");
    const body = status ? out.stdout.replace(/^[\s\S]*?\r?\n\r?\n/, "") : out.stdout;
    // glab may exit nonzero for a GraphQL error returned with HTTP 200.
    if (rejected && !out.timedOut && (status ? status[1] === "200" : out.ok)) {
        const response = JSON.parse(body);
        if (rejected(response)) {
            const error = new Error("GraphQL mutation rejected");
            error.rejected = "GraphQL";
            throw error;
        }
        if (out.ok) return response;
    }
    if (!out.ok || status && Number(status[1]) >= 300) {
        const error = new Error((out.error || out.stderr || "The provider did not confirm delivery.").slice(0, 1200));
        if (!out.timedOut && status && [400, 401, 403, 404, 405, 409, 413, 422, 429].includes(Number(status[1])))
            error.rejected = "HTTP " + status[1];
        throw error;
    }
    return empty && !body.trim() ? null : JSON.parse(body);
}
function receipt(target, p, r) {
    const reply = p.kind === "reply", at = p.kind === "inline";
    if (reply && target.cli === "gh" && String(r.in_reply_to_id) !== p.threadId)
        throw new Error("The provider did not confirm the reply target.");
    return link(target, target.cli === "glab" && at ? r.notes?.[0]?.id : r.id, !!at || reply);
}
function confirmDraft(target, owner, item, response, discussionRoot = false) {
    const p = item.placement;
    const note = target.cli === "glab" && p.kind === "inline" ? response.notes?.[0] : response;
    if (!note || owner.host !== target.host || !matches(note, owner, item.body, item.id)) return null;
    if (p.kind === "general" && (note.position || note.original_position || !discussionRoot && note.type === "DiscussionNote" ||
        note.type === "DiffNote" || note.in_reply_to_id || note.pull_request_review_id)) return null;
    if (p.kind === "inline") {
        if (target.cli === "gh") {
            const side = p.side === "old" ? "LEFT" : "RIGHT";
            if (note.in_reply_to_id || note.path !== p.newPath ||
                (note.original_commit_id || note.commit_id) !== item.snapshot.head ||
                note.side !== side || (note.start_side && note.start_side !== side) ||
                (note.original_line || note.line) !== p.endLine ||
                (note.original_start_line || note.start_line || p.endLine) !== p.startLine) return null;
        } else {
            const pos = note.original_position || note.position, side = p.side + "_line";
            if (pos?.head_sha !== item.snapshot.head || pos.base_sha !== item.snapshot.base ||
                pos.new_path !== p.newPath || pos.old_path !== p.oldPath ||
                pos[side] !== p.endLine || (pos.line_range?.start?.[side] || p.endLine) !== p.startLine ||
                (pos.line_range && pos.line_range.end?.[side] !== p.endLine)) return null;
        }
    }
    return receipt(target, p, response);
}
async function send(process, cwd, target, record, text, at, owner) {
    const r = await write(process, cwd, target, comment(target, record, text, at));
    const placement = record.placement.kind === "inline" && !at ? {kind: "general"} : record.placement;
    const url = confirmDraft(target, owner, {...record, placement, body: text}, r);
    if (!url) throw new Error("The provider did not confirm the author, text and destination of this post.");
    return url;
}
async function read(entry, target, route, fields) {
    const args = ["api", "--hostname", target.host, route];
    if (fields) args.push(...fields);
    return JSON.parse(await provider.run(entry.reader, entry.directory, target.cli, args));
}
async function find(entry, target, route, match) {
    for (let page = 1; ; page++) {
        const rows = await read(entry, target, route + "?per_page=100&page=" + page);
        if (!Array.isArray(rows)) throw new Error("Missing provider records");
        const row = rows.find(match);
        if (row || rows.length < 100) return row;
    }
}
// One paginated pass per endpoint. Keep only the selected markers and
// distinguish an ambiguous match from absence, even across page boundaries.
async function marked(entry, target, route, ids, draftIds) {
    const found = new Map(), discussions = target.cli === "glab" && route === target.inline;
    const seen = new Set();
    const field = route.endsWith("/draft_notes") ? "note" : "body";
    let remaining = 8 * 1024 * 1024;
    for (let page = 1; ; page++) {
        const rows = await read(entry, target, route + "?per_page=50&page=" + page);
        if (!Array.isArray(rows)) throw new Error("Missing provider records");
        for (const row of rows) {
            if (draftIds?.has(row.id)) {
                if (seen.has(row.id)) throw new Error("Duplicate draft note ID.");
                seen.add(row.id);
            }
            const notes = discussions ? row.notes : [row];
            for (const note of notes) {
                const text = note[field];
                if (typeof text !== "string") throw new Error("Missing provider comment");
                const pattern = /<!-- rune-review-comment-([^\s]+) -->/g;
                let match;
                while ((match = pattern.exec(text))) {
                    const id = match[1];
                    if (!ids.has(id)) continue;
                    remaining -= text.length;
                    if (remaining < 0) throw new Error("Request data exceeds the review limit.");
                    found.set(id, found.has(id) || note !== notes[0] ? null : note);
                }
            }
        }
        if (rows.length < 50) return found;
    }
}
function matches(note, owner, body, id) {
    const expected = (body ? body.replace(/\r\n/g, "\n") + "\n\n" : "") + marker(id);
    return String((note.user || note.author)?.id) === owner.id &&
        note.body?.trimEnd().replace(/\r\n/g, "\n") === expected;
}
async function reconcile(process, cwd, target, record, owner) {
    const {id, placement} = record, {threadId} = placement;
    const inline = placement.kind !== "general";
    // Scan the request's own discussions. A GitHub root can appear on a
    // different page from its replies, and a copied marker outside it is unrelated.
    let found = !threadId;
    for (let page = 1; ; page++) {
        const route = (inline ? target.inline : target.general) + "?per_page=50&page=" + page;
        const notes = JSON.parse(
            await provider.run(process, cwd, target.cli, ["api", "--hostname", target.host, route]),
        );
        if (!Array.isArray(notes)) throw new Error("Could not check the published comments.");
        for (const item of notes) {
            if (threadId) {
                if (target.cli === "glab") {
                    if (item.id !== threadId || item.individual_note !== false) continue;
                    found = true;
                } else {
                    if (!item.in_reply_to_id && String(item.id) === threadId) found = true;
                    if (String(item.in_reply_to_id) !== threadId) continue;
                }
            }
            for (const note of target.cli === "glab" && inline ? item.notes : [item]) {
                if (typeof note.body === "string" && note.body.includes(marker(id))) {
                    // A marker in a reply cannot prove delivery of the thread root.
                    const root = target.cli === "glab" && placement.kind === "inline";
                    const url = (!root || item.notes[0] === note) &&
                        confirmDraft(target, owner, record, root ? item : note);
                    if (url) return url;
                    throw new Error("The published comment differs from this preview. Check the discussion before posting.");
                }
            }
        }
        if (notes.length < 50) return found ? null : false;
    }
}
module.exports = { target, oldSource, published, locate, reanchor, endpoints, anchor, send, reconcile, confirmDraft,
    comment, payload, receipt, read, write, find, marker, marked, matches };
