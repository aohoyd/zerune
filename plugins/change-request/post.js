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
async function anchor(process, cwd, target, record) {
    const r = await provider.load(process, cwd, target.url);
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
            line: last.new ?? last.old,
            side: last.new == null ? "LEFT" : "RIGHT",
        });
        if (p.startLine !== p.endLine)
            Object.assign(body, {
                start_line: first.new ?? first.old,
                start_side: first.new == null ? "LEFT" : "RIGHT",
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
            at ? target.inline : target.general,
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
    return link(target, target.cli === "glab" && at ? r.notes?.[0]?.id : r.id, !!at);
}
async function reconcile(process, cwd, target, id, inline) {
    for (let page = 1; ; page++) {
        const route = (inline ? target.inline : target.general) + "?per_page=50&page=" + page;
        const notes = JSON.parse(
            await provider.run(process, cwd, target.cli, ["api", "--hostname", target.host, route]),
        );
        if (!Array.isArray(notes)) throw new Error("Could not check the published comments.");
        for (const item of notes) {
            for (const note of target.cli === "glab" && inline ? item.notes : [item]) {
                if (typeof note.body === "string" && note.body.includes(marker(id)))
                    return link(target, note.id, inline);
            }
        }
        if (notes.length < 50) return null;
    }
}
module.exports = { target, anchor, send, reconcile };
