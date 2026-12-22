const forge = require("./post");
const provider = require("./provider");
const { source, samePlacement, sameAccount, verifyRevision } = require("./branch_publication");
const { account } = require("./drafts");
const { single } = require("./branch_batch");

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
    return forge.confirmDraft(target, owner, item, result);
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

    function confirm(url, job) {
        toast.Success(tr("published"), url);
        if (job) task.defer(job.posted);
    }

    async function reconcile(record, cwd, job, owner, saved) {
        const target = forge.target(record.snapshot.review.url), p = record.placement;
        if (job) {
            if (record.sourceId !== job.origin.sourceId || target.url !== job.request.url ||
                p.threadId !== job.origin.threadId) throw new Error(tr("changed"));
            return forge.reconcile(process, cwd, target, record, owner);
        }
        if (record.sourceId || p.kind === "reply") throw new Error(tr("changed"));
        // Hosted snapshot comments can also have been sent as general discussion.
        const body = saved?.body || record.publication.body || record.body;
        if (saved || ["submitting", "uncertain"].includes(record.publication.kind)) {
            const placement = (saved || record.publication).inline ? p : {kind: "general"};
            return forge.reconcile(process, cwd, target, {...record, body, placement}, owner);
        }
        const url = await forge.reconcile(process, cwd, target, {...record, body, placement: {kind: "general"}}, owner);
        return url || (p.kind === "inline" ? forge.reconcile(process, cwd, target, {...record, body}, owner) : null);
    }

    async function resume(saved, cwd, job) {
        const record = comments.ReviewPublication(saved.id, "claim");
        if (!record) throw new Error(tr("busy"));
        try {
            if (record.publication.kind === "posted") {
                system.OpenExternal(record.publication.url);
                return;
            }
            const owner = await account(process, cwd, job.request);
            const url = await single(ctx, record, owner, job, tr).prior(saved => reconcile(record, cwd, job, owner, saved));
            if (url) return confirm(url, job);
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

    async function prepare(sid, cwd, job, initial) {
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
        const loaded = job.fixture ? request : initial || await load(cwd, job);
        const snapshot = job.fixture || provider.snapshot(loaded);
        const local = await source(comments, sid, job.origin.sourceId, job.active, tr);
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
        const target = forge.target(record.snapshot.review.url), p = record.placement;
        // Only the exact preview confirmed by this window may be submitted.
        if (job && (!job.active() || record.sourceId !== job.origin.sourceId ||
            record.body !== prepared.body || !samePlacement(p, prepared.placement) ||
            target.url !== job.request.url || record.snapshot.head !== job.request.head ||
            record.snapshot.base !== job.request.base)) throw new Error(tr("changed"));
        const reply = p.kind === "reply";
        const owner = await account(process, cwd, target);
        const publication = single(ctx, record, owner, job, tr);
        let url = await publication.prior(saved => reconcile(record, cwd, job, owner, saved));
        if (url === false) throw new Error(tr("missing"));
        if (!url) {
            const pinned = !job && await provider.revision(process, cwd, target);
            const body = job ? prepared.body : await preview(target.url, p, state.body || record.body);
            if (!body?.trim()) return;
            const loaded = job && await load(cwd, job);
            if (job && p.kind === "inline") {
                const local = await source(comments, sid, job.origin.sourceId, job.active, tr);
                const at = await forge.locate(process, cwd, loaded, provider.snapshot(loaded), local);
                if (!at || !samePlacement(at, p)) throw new Error(tr("changed"));
            }
            const at = p.kind === "inline" ? await forge.anchor(process, cwd, target, record, loaded) : null;
            if (p.kind === "inline" && !at) {
                if (job) throw new Error(tr("changed"));
                if (!await dialog.ConfirmAsync({
                    title: tr("stale"), body: target.url + "\n" + tr("staleBody"), confirmLabel: tr("asGeneral"),
                })) return;
            }
            const authorize = async () => {
                await verifyRevision(process, cwd, loaded || pinned, job?.expected, tr("changed"));
                if (!sameAccount(owner, await account(process, cwd, target)) || (job && !job.active()))
                    throw new Error(tr("changed"));
            };
            url = await publication.send(body, !!at || reply, authorize, () =>
                forge.send(process, cwd, target, record, body, at, owner));
        }
        confirm(url, job);
    }

    return (sid, input) => {
        const session = sessions.Routed();
        if ((!input.fixture && !server.IsLocal()) || session?.id !== sid) return;
        task.spawn(async () => {
            try {
                let job = input.origin ? input : null;
                let initial;
                // Hidden or unavailable discussions have no pinned overlay. Resolve
                // the checkout's request before preview, then recheck it at submit.
                if (job?.kind === "local") {
                    if (!job.active()) return;
                    initial = await provider.load(process, session.directory, job.expected.url, { optionalPatch: true });
                    await provider.verify(process, session.directory, initial, job.expected);
                    if (!initial.head || !initial.base || !job.active()) throw new Error(tr("changed"));
                    job = { ...job, kind: "pinned", request: initial };
                }
                const prepared = job ? await prepare(sid, session.directory, job, initial) : input;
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
module.exports = { attach, prepareDraft, confirmDraft: forge.confirmDraft, recoverDraft };
