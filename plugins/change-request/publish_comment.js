const forge = require("./post");
const provider = require("./provider");

// The board posts only to the exact location shown in its preview. Unlike
// a projected chat finding it has no working-copy or general fallback.
async function prepareDraft(entry, target, item, comments, tr) {
    const request = entry.state.request, p = item.placement;
    if (!item.body.trim() || !["reply", "general", "inline"].includes(p.kind)) throw new Error(tr("invalid"));
    if (target.cli === "glab" && /^\s*\/[a-z_]+\b/im.test(item.body)) throw new Error(tr("commands"));
    if (p.kind === "reply") {
        const github = target.cli === "gh";
        const parent = await forge.find(entry, target, target.inline, row => String(row.id) === p.threadId &&
            (github ? !row.in_reply_to_id : row.individual_note === false));
        if (!parent) throw new Error(tr("missing"));
    }
    if (p.kind !== "inline") return {item};
    const file = request.inventory.find(f => f.path === p.newPath);
    if (!file || file.reason || file.oldPath !== p.oldPath || item.snapshot.url !== request.url)
        throw new Error(tr("invalid"));
    const placement = {...p, excerpt: null};
    require("./discussions").excerpts(request, [{placement, snapshot: item.snapshot}],
        new Map([[p.newPath, file]]), target.cli === "glab");
    const at = await forge.anchor(entry.reader, entry.directory, target, item, request);
    if (!at || placement.excerpt == null || placement.excerpt !== p.excerpt) throw new Error(tr("invalid"));
    if (target.cli === "glab" && p.startLine !== p.endLine)
        item = {...item, pathHash: comments.ReviewPathHash(p.newPath)};
    return {item, at};
}

function confirmDraft(target, owner, item, response) {
    const p = item.placement;
    const note = target.cli === "glab" && p.kind === "inline" ? response.notes?.[0] : response;
    if (!note || !forge.matches(note, owner, item.body, item.id)) return null;
    if (p.kind === "inline") {
        if (target.cli === "gh") {
            if (note.path !== p.newPath || (note.original_commit_id || note.commit_id) !== item.snapshot.head ||
                note.side !== (p.side === "old" ? "LEFT" : "RIGHT") ||
                (note.original_line || note.line) !== p.endLine ||
                (note.original_start_line || note.start_line || p.endLine) !== p.startLine) return null;
        } else {
            const pos = note.original_position || note.position, side = p.side + "_line";
            if (pos?.head_sha !== item.snapshot.head || pos.base_sha !== item.snapshot.base ||
                pos.new_path !== p.newPath || pos.old_path !== p.oldPath ||
                pos[side] !== p.endLine || (pos.line_range?.start?.[side] || p.endLine) !== p.startLine) return null;
        }
    }
    return forge.receipt(target, p, response);
}

async function recoverDraft(entry, target, owner, item) {
    const p = item.placement, general = p.kind === "general";
    const found = await forge.find(entry, target, general ? target.general : target.inline, row => {
        if (general || target.cli === "gh")
            return (p.kind !== "reply" || String(row.in_reply_to_id) === p.threadId) &&
                forge.matches(row, owner, item.body, item.id);
        if (p.kind === "inline") return row.notes?.[0] && forge.matches(row.notes[0], owner, item.body, item.id);
        return row.id === p.threadId && row.notes.some(note => forge.matches(note, owner, item.body, item.id));
    });
    if (!found) return null;
    const result = target.cli === "glab" && p.kind === "reply" ?
        found.notes.find(note => forge.matches(note, owner, item.body, item.id)) : found;
    return confirmDraft(target, owner, item, result);
}

function samePlacement(a, b) {
    if (a.kind === "reply") return b.kind === "reply" && a.threadId === b.threadId;
    return a.kind === b.kind && (a.kind === "general" ||
        (a.oldPath === b.oldPath && a.newPath === b.newPath && a.side === b.side &&
            a.startLine === b.startLine && a.endLine === b.endLine));
}

function attach(ctx) {
    const comments = ctx.GetService("Comments"),
        sessions = ctx.GetService("Sessions"),
        server = ctx.GetService("Server");
    const process = ctx.GetService("Process"),
        dialog = ctx.GetService("Dialog"),
        toast = ctx.GetService("Toast");
    const system = ctx.GetService("System"),
        i18n = ctx.GetService("I18n");
    const tr = (key) => i18n.T("publish." + key);

    function preview(url, placement, initial, offline, parent) {
        if (placement.kind === "reply") {
            return dialog.PromptAsync({
                multiline: true, title: tr(offline ? "offline" : "reply"),
                body: url + "\n" + tr("reply") + " · " + placement.threadId + "\n" + parent,
                initial, confirmLabel: tr(offline ? "close" : "sendReply"),
            });
        }
        let place = tr("general");
        if (placement.kind === "inline") {
            const p = placement;
            const lines = p.startLine === p.endLine ? p.startLine : p.startLine + "–" + p.endLine;
            place = (p.side === "old" ? p.oldPath : p.newPath) + ":" + lines + " · " + tr(p.side);
        }
        return dialog.PromptAsync({
            multiline: true, title: tr(offline ? "offline" : "preview"), body: url + "\n" + place,
            initial, confirmLabel: tr(offline ? "close" : "post"),
        });
    }

    async function load(cwd, job) {
        if (!job.active()) throw new Error(tr("changed"));
        const r = await provider.load(process, cwd, job.request.url, { optionalPatch: true });
        await provider.verify(process, cwd, r, job.expected);
        if (!job.active() || !r.head || !r.base || r.head !== job.request.head ||
            r.base !== job.request.base || !provider.sameRepository(provider.address(r.url)[0].host, r.source, job.request.source))
            throw new Error(tr("changed"));
        return r;
    }

    async function source(sid, job) {
        const id = job.origin.sourceId;
        if (id.startsWith("forge-new-")) return null;
        const c = comments.ReviewLocalList(sid, id, true)[0];
        if (c?.resolution === "open") {
            const p = c.placement;
            if (p.kind !== "line" || !p.excerpt?.trim() || !p.sourceVersion) return c;
            // The saved version proves the local line number, but a second copy
            // in the working tree could be an unpushed insertion. Require a unique
            // excerpt on both sides before treating it as the published line.
            const input = { kind: "inline", path: p.path, side: p.side, startLine: p.startLine,
                endLine: p.endLine, excerpt: p.excerpt };
            for (let attempt = 0; attempt < 20 && job.active(); attempt++) {
                const row = comments.ReviewForgeProject(sid, [input], true)[0];
                if (row?.context?.status !== "loading") return { ...c, projected: row?.projected };
                await task.wait(0.05);
            }
            return { ...c, projected: null };
        }
        const draft = !c && comments.ReviewLocalDrafts(sid, id)[0];
        if (draft) return { body: draft.comment, placement: { kind: "file", path: draft.file } };
        throw new Error(tr("changed"));
    }

    function confirm(record, url, job) {
        if (!comments.ReviewPublication(record.id, "posted", url)) throw new Error(tr("failed"));
        toast.Success(tr("published"), url);
        if (job) task.defer(job.posted);
    }

    async function reconcile(record, cwd, job) {
        const target = forge.target(record.snapshot.review.url), p = record.placement;
        if (job) {
            if (record.sourceId !== job.origin.sourceId || target.url !== job.request.url ||
                p.threadId !== job.origin.threadId) throw new Error(tr("changed"));
            return forge.reconcile(process, cwd, target, record.id, p.kind !== "general", p.threadId, record.body);
        }
        if (record.sourceId || p.kind === "reply") throw new Error(tr("changed"));
        // Hosted snapshot comments can also have been sent as general discussion.
        const url = await forge.reconcile(process, cwd, target, record.id, false);
        return url || (p.kind === "inline" ? forge.reconcile(process, cwd, target, record.id, true) : null);
    }

    async function resume(saved, cwd, job) {
        const record = comments.ReviewPublication(saved.id, "claim");
        if (!record) throw new Error(tr("busy"));
        try {
            if (record.publication.kind === "posted") {
                system.OpenExternal(record.publication.url);
                return;
            }
            const url = await reconcile(record, cwd, job);
            if (url) return confirm(record, url, job);
            if (url === false) job.parent = null;
            return record;
        } finally {
            comments.ReviewPublication(saved.id, "release");
        }
    }

    async function persist(sid, job, saved, snapshot, input, placement, body) {
        if (saved && (saved.body !== body || !samePlacement(saved.placement, placement) ||
            saved.snapshot.base !== snapshot.base || saved.snapshot.head !== snapshot.head)) {
            const reply = placement.kind === "reply";
            if (!await dialog.ConfirmAsync({
                title: tr("separate"), body: snapshot.url + "\n" + tr(reply ? "separateReply" : "separateGeneral"),
                confirmLabel: tr(reply ? "sendReply" : "asGeneral"),
            }) || !job.active()) return;
            job.origin = { ...job.origin, sourceId: (reply ? "forge-reply-" : "forge-new-") + system.RandomId() };
            input = { kind: "general" };
            if (!reply) placement = input;
        }
        const id = await comments.ReviewForgePrepareAsync(sid, job.origin, snapshot, input, body);
        return { id, placement, body };
    }

    async function prepare(sid, cwd, job) {
        const { origin, request } = job;
        if (!job.active()) return;
        const prior = job.fixture ? null : comments.ReviewList(sid, request.url).find(c => c.sourceId === origin.sourceId);
        // A crash can leave even a Local record with a delivered marker. Check the
        // original destination under its claim before offering an editable retry.
        const saved = prior && await resume(prior, cwd, job);
        if ((prior && !saved) || !job.active()) return;
        if (origin.sourceId.startsWith("forge-reply-")) {
            const placement = { kind: "reply", threadId: origin.threadId };
            if (!placement.threadId || (saved && !samePlacement(placement, saved.placement)))
                throw new Error(tr("changed"));
            if (!job.parent) {
                if (!saved) throw new Error(tr("missing"));
                await dialog.PromptAsync({
                    multiline: true, title: tr("reply"), body: tr("missing"),
                    initial: saved.body, confirmLabel: tr("close"),
                });
                return;
            }
            const body = await preview(request.url, placement, saved?.body || "", job.fixture, job.parent);
            if (job.fixture || !body?.trim()) return;
            // Persist the reply before any remote lookup. A failed lookup must leave it available for retry.
            const snapshot = { url: request.url, head: request.head, base: request.base, files: [] };
            try {
                if (!job.active()) throw new Error(tr("changed"));
                const prepared = await persist(sid, job, saved, snapshot, { kind: "general" }, placement, body);
                if (!prepared && !job.active()) throw new Error(tr("changed"));
                return prepared;
            } catch (error) {
                await dialog.PromptAsync({
                    multiline: true, title: tr("failed"), body: request.url + "\n" + tr("copyReply"),
                    initial: body, confirmLabel: tr("close"),
                });
                throw error;
            }
        }
        if (origin.threadId || saved?.placement.kind === "reply") throw new Error(tr("changed"));
        const loaded = job.fixture ? request : await load(cwd, job);
        const snapshot = job.fixture || provider.snapshot(loaded);
        const local = await source(sid, job);
        if (!job.active()) return;
        const at = await forge.locate(job.fixture ? null : process, cwd, loaded, snapshot, local);
        if (!job.active()) return;
        if (local && local.placement.kind !== "general" && !at && !await dialog.ConfirmAsync({
            title: tr("stale"), body: request.url + "\n" + tr("fallback"), confirmLabel: tr("previewGeneral"),
        })) return;
        if (!job.active()) return;
        const placement = at || { kind: "general" };
        const body = await preview(request.url, placement, saved?.body || local?.body || "", job.fixture);
        if (job.fixture || !body?.trim() || !job.active()) return;
        const input = at ? {
            kind: "inline", path: local.placement.path, side: at.side, startLine: at.startLine,
            endLine: at.endLine, otherPath: at.side === "old" ? at.newPath : at.oldPath,
        } : placement;
        return persist(sid, job, saved, snapshot, input, placement, body);
    }

    async function post(sid, record, cwd, job, prepared) {
        const state = record.publication;
        if (state.kind === "posted") {
            system.OpenExternal(state.url);
            return;
        }
        const id = record.id, target = forge.target(record.snapshot.review.url), p = record.placement;
        // Only the exact preview confirmed by this window may be submitted.
        if (job && (!job.active() || record.sourceId !== job.origin.sourceId ||
            record.body !== prepared.body || !samePlacement(p, prepared.placement) ||
            target.url !== job.request.url || record.snapshot.head !== job.request.head ||
            record.snapshot.base !== job.request.base)) throw new Error(tr("changed"));
        const reply = p.kind === "reply";
        let url = await reconcile(record, cwd, job);
        if (url === false) throw new Error(tr("missing"));
        if (!url) {
            const body = job ? prepared.body : await preview(target.url, p, state.body || record.body);
            if (!body?.trim()) return;
            const loaded = job && await load(cwd, job);
            if (job && p.kind === "inline") {
                const at = await forge.locate(process, cwd, loaded, provider.snapshot(loaded), await source(sid, job));
                if (!at || !samePlacement(at, p)) throw new Error(tr("changed"));
            }
            const at = p.kind === "inline" ? await forge.anchor(process, cwd, target, record, loaded) : null;
            if (p.kind === "inline" && !at) {
                if (job) throw new Error(tr("changed"));
                if (!await dialog.ConfirmAsync({
                    title: tr("stale"), body: target.url + "\n" + tr("staleBody"), confirmLabel: tr("asGeneral"),
                })) return;
            }
            if ((job && !job.active()) || !comments.ReviewPublication(id, "preview", body) ||
                !comments.ReviewPublication(id, "submit", body, !!at || reply, job?.origin)) throw new Error(tr("changed"));
            try {
                url = await forge.send(process, cwd, target, record, body, at);
            } catch (err) {
                comments.ReviewPublication(id, "uncertain");
                throw err;
            }
        }
        confirm(record, url, job);
    }

    return (sid, input) => {
        const session = sessions.Routed();
        if ((!input.fixture && !server.IsLocal()) || session?.id !== sid) return;
        const job = input.origin ? input : null;
        task.spawn(async () => {
            try {
                const prepared = job ? await prepare(sid, session.directory, job) : input;
                if (!prepared || (job && !job.active())) return;
                const record = comments.ReviewPublication(prepared.id, "claim");
                if (!record) throw new Error(tr("busy"));
                try {
                    if (!!record.sourceId !== !!job) throw new Error(tr("changed"));
                    await post(sid, record, session.directory, job, prepared);
                } finally {
                    comments.ReviewPublication(prepared.id, "release");
                }
            } catch (err) {
                toast.Error(tr("failed"), String(err));
            }
        });
    };
}
module.exports = { attach, prepareDraft, confirmDraft, recoverDraft };
