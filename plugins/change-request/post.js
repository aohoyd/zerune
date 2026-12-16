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
async function published(process, cwd, request, p) {
    const t = target(request.url), old = p.side === "old";
    let ref = old ? request.base : request.head;
    const args = ["api", "--hostname", t.host];
    if (t.cli === "gh") {
        // PR diffs start at the merge base. The target tip may have advanced independently.
        if (old) ref = (await provider.run(process, cwd, "gh", [...args,
            t.root + "/compare/" + request.base + "..." + request.head + "?per_page=1",
            "--jq", ".merge_base_commit.sha"])).trim();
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
async function send(process, cwd, target, record, text, at) {
    const p = record.placement, reply = p.kind === "reply";
    let route = at ? target.inline : target.general;
    if (reply) {
        const github = target.cli === "gh";
        if (at || !(github ? /^[1-9]\d*$/.test(p.threadId) : /^[a-f\d]{1,128}$/i.test(p.threadId)))
            throw new Error("Invalid discussion target.");
        route = target.inline + "/" + p.threadId + (github ? "/replies" : "/notes");
    }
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
            route,
            "--input",
            "-",
            "-H",
            "Content-Type: application/json",
        ],
        stdin: JSON.stringify(payload(record, text, target, at)),
        env: { GH_PROMPT_DISABLED: "1", GIT_TERMINAL_PROMPT: "0", NO_COLOR: "1" },
    });
    if (!out.ok) throw new Error((out.error || out.stderr || "The provider did not confirm delivery.").slice(0, 1200));
    const r = JSON.parse(out.stdout);
    if (reply && target.cli === "gh" && String(r.in_reply_to_id) !== p.threadId)
        throw new Error("The provider did not confirm the reply target.");
    return link(target, target.cli === "glab" && at ? r.notes?.[0]?.id : r.id, !!at || reply);
}
async function reconcile(process, cwd, target, id, inline, threadId, expectedBody) {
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
                    if (expectedBody != null && note.body.trimEnd().replace(/\r\n/g, "\n") !==
                        expectedBody.replace(/\r\n/g, "\n") + "\n\n" + marker(id))
                        throw new Error("The published comment differs from this preview. Check the discussion before posting.");
                    return link(target, note.id, inline);
                }
            }
        }
        if (notes.length < 50) return found ? null : false;
    }
}
module.exports = { target, locate, anchor, send, reconcile };
