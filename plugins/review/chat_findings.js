// packages/app/src/session/composer/timeline-actions.ts binds actions to their originating timeline.
// The session.message menu supplies the message and text. Offsets distinguish repeated bullets.
function findings(text) {
    const rows = [];
    let start = -1, end = 0, offset = 0, fence = "", separated = false;
    function finish() {
        if (start >= 0) rows.push({ start, body: text.slice(start, end).trimEnd() });
        start = -1;
    }
    for (const raw of text.split("\n")) {
        const line = raw.trimEnd();
        const marker = /^\s*(`{3,}|~{3,})/.exec(line)?.[1];
        if (!fence && !line.trim()) separated = true;
        else {
            const indent = line.search(/\S/);
            if (!fence && (start < 0 || (indent === 0 && (separated || /^(?:[-*+]\s|\d+[.)]\s|#{1,6}\s)/.test(line))))) {
                finish();
                start = offset + Math.max(0, indent);
            }
            if (start < 0) start = offset;
            end = offset + line.length;
            separated = false;
            if (marker && !fence) fence = marker;
            else if (marker && marker[0] === fence[0] && marker.length >= fence.length) fence = "";
        }
        offset += raw.length + 1;
    }
    finish();
    return rows;
}

// Prefer Markdown links and quoted source references. If the finding has no recognizable file,
// retain it as a general comment. A second span in the same message is a separate finding.
function target(body) {
    const links = /(?:https?|ssh):\/\/[^\s]+|\[[^\]\n]+\]\((?:<([^>\n]+)>|([^()\s]+))\)|`([^`\n]+)`|((?:\.?\/?[\w@.-]+\/)*[\w@.-]+\.[a-zA-Z0-9]+(?::\d+(?:-\d+)?|#L\d+(?:-L?\d+)?)?)/g;
    for (const match of body.matchAll(links)) {
        if (!match[1] && !match[2] && !match[3] && !match[4]) continue;
        const value = match[1] || match[2] || match[3] || match[4];
        if (/^[a-z][a-z\d+.-]*:\/\//i.test(value) || value.includes("\0")) continue;
        const span = /(?::|#L)(\d+)(?:-L?(\d+))?$/.exec(value);
        const path = span ? value.slice(0, span.index) : value;
        if (path.includes("://") || path.split(/[\\/]/).includes("..")) continue;
        if (!(match[1] || match[2] || span) && !/^[\w@./ -]+\.[\w-]+$/.test(path)) continue;
        if (!path || (!span && match[4] && !path.includes("/"))) continue;
        return { path, start:span ? Number(span[1]) : 0, end:span ? Number(span[2] || span[1]) : 0 };
    }
    return null;
}

function attach(ctx, env, panel) {
    const comments = ctx.GetService("Comments");
    const dialog = ctx.GetService("Dialog"), workspace = ctx.GetService("Workspace");
    const toast = ctx.GetService("Toast");
    const tr = (key) => env.I18n.T("finding." + key);
    const review = ctx.GetService("Contracts").Use("review.changes");

    async function placement(sid, reference, body) {
        const found = target(body);
        if (!found) return {kind:"general"};
        const session = env.Sessions.Routed();
        if (session?.id !== sid) return {kind:"general"};
        const doc = panel.doc(env, sid);
        let root = session.directory;
        if (doc.HasBranchBases()) {
            const checkout = await doc.CheckoutAsync().catch(() => null);
            if (comments.ReviewLocalContext(sid)?.reference !== reference) return {kind:"general"};
            if (checkout) root = checkout.root;
        }
        const raw = found.path.replace(/\\/g, "/");
        const absolute = raw.startsWith("/") || /^[A-Za-z]:\//.test(raw);
        const path = absolute ? workspace.Relative(raw, root) : raw.replace(/^\.\//,"");
        if (!path || path.split("/").some((v) => !v || v === "." || v === "..") || path.includes(":")) return {kind:"general"};
        if (!(found.start > 0 && found.end >= found.start && found.end - found.start < 128 && found.end <= 0xffffffff)) return {kind:"file",path};
        const line = {kind:"inline",path,side:"new",startLine:found.start,endLine:found.end};
        if (comments.ReviewLocalContext(sid)?.reference !== reference) return line;
        const relative = workspace.Relative(root.replace(/[\\/]$/,"") + "/" + path, session.directory);
        if (relative && !relative.split("/").includes("..")) {
            try {
                const file = await workspace.ReadFileAsync(relative);
                if (typeof file.text === "string") {
                    const rows = file.text.split(/\r?\n/);
                    if (found.end <= rows.length) {
                        const excerpt = rows.slice(found.start-1, found.end).join("\n");
                        if (excerpt.length <= 4096) line.excerpt = excerpt;
                    }
                }
            } catch (_) { /* A deleted file still has a useful original location. */ }
        }
        return line;
    }

    function options(context, open) {
        if (context?.role !== "assistant" || !context.text || env.Sessions.Routed()?.id !== context.sessionId) return [];
        const promoted = comments.ReviewPromotions(context.sessionId,context.messageId);
        return findings(context.text).map((row) => ({
            ...row, id:promoted[row.start],
        })).filter((row) => !!row.id === open);
    }
    for (const open of [false,true]) {
        const title = tr(open ? "open" : "add");
        ctx.AddMenuItem({menu:"session.message",id:open ? "open-finding" : "add-finding",title,
            when:(_, context) => options(context,open).length > 0,
            run:async (_, context) => {
                try {
                    const sid = context.sessionId, owner = comments.ReviewLocalContext(sid);
                    if (!owner) return;
                    const rows = options(context,open);
                    let row = rows[0];
                    if (rows.length > 1) {
                        const key = await dialog.SelectAsync({title, placeholder:tr("choose"), options:rows.map((r) => ({
                            value:String(r.start),label:r.body.replace(/\s+/g," ").slice(0,200),
                        }))});
                        row = rows.find((r) => String(r.start) === key);
                    }
                    if (!row || comments.ReviewLocalContext(sid)?.reference !== owner.reference) return;
                    let id = row.id;
                    if (!id) {
                        const anchor = await placement(sid,owner.reference,row.body);
                        if (comments.ReviewLocalContext(sid)?.reference !== owner.reference) return;
                        id = await comments.ReviewPromoteAsync(sid,owner.reference,context.messageId,row.start,row.body,anchor);
                    }
                    if (comments.ReviewLocalContext(sid)?.reference === owner.reference) review.Get()?.focusComment(sid,id);
                } catch (e) { toast.Error(title, String(e.message || e)); }
            },
        });
    }
}
module.exports = { attach };
