const provider = require("./provider");
const forge = require("./post");
const { account } = require("./drafts");
const { single } = require("./branch_batch");

function samePlacement(a, b) {
    if (a.kind === "reply") return b.kind === "reply" && a.threadId === b.threadId;
    return a.kind === b.kind && (a.kind === "general" ||
        (a.oldPath === b.oldPath && a.newPath === b.newPath && a.side === b.side &&
            a.startLine === b.startLine && a.endLine === b.endLine));
}

function sameAccount(a, b) {
    return a?.host === b.host && a.id === b.id && a.login === b.login;
}

function stale(tr) {
    return Object.assign(new Error(tr("reselect")), {reselect: true});
}

function sameRevision(a, b) {
    return a.base === b.base && a.head === b.head && a.source === b.source &&
        (a.start ?? null) === (b.start ?? null) && (a.mergeRequestId ?? null) === (b.mergeRequestId ?? null);
}

async function verifyRevision(process, directory, request, expected, message) {
    const latest = await provider.revision(process, directory, request);
    if (expected) await provider.verify(process, directory, latest, expected);
    if (!sameRevision(latest, request)) throw new Error(message);
}

// Retain the immutable evidence, never the projected source window.
function original(comments, sid, id, tr, context = false) {
    const c = comments.ReviewLocalList(sid, id, context)[0];
    if (c?.resolution === "open")
        return {id, author: c.author, body: c.body, placement: c.placement, projected: c.projected};
    const draft = !c && comments.ReviewLocalDrafts(sid, id)[0];
    // Legacy selections lack a saved excerpt. Preserve their coordinates for
    // invalidation, but don't treat a line number alone as evidence.
    if (draft) return {id, author: {kind: "user"}, body: draft.comment,
        placement: {kind: "file", path: draft.file, side: draft.side,
            startLine: draft.startLine, endLine: draft.stopLine}};
    throw stale(tr);
}

function unchanged(comments, sid, local, tr) {
    const now = original(comments, sid, local.id, tr);
    return now.body === local.body && JSON.stringify(now.placement) === JSON.stringify(local.placement) &&
        JSON.stringify(now.author) === JSON.stringify(local.author);
}

async function source(comments, sid, id, active, tr) {
    if (id.startsWith("forge-new-")) return null;
    const c = original(comments, sid, id, tr, true), p = c.placement;
    if (p.kind !== "line" || !p.excerpt?.trim() || !p.sourceVersion) return c;
    // The saved version proves the local line number, but a second copy
    // in the working tree could be an unpushed insertion. Require a unique
    // excerpt on both sides before treating it as the published line.
    const input = {kind: "inline", path: p.path, side: p.side, startLine: p.startLine,
        endLine: p.endLine, excerpt: p.excerpt};
    for (let attempt = 0; attempt < 20 && active(); attempt++) {
        const row = comments.ReviewForgeProject(sid, [input], true)[0];
        if (row?.context?.status !== "loading") return {...c, projected: row?.projected};
        await task.wait(0.05);
    }
    return {...c, projected: null};
}

function pin(request) {
    const {url, base, head, start, mergeRequestId, source} = request;
    return {url, base, head, start, mergeRequestId, source};
}

// One verified request and account can serve all selected items in a review.
async function open(ctx, job, displayed) {
    const {directory, expected, active, tr} = job;
    if (!active()) throw new Error(tr("changed"));
    if (job.fixture) return job.fixture;
    const process = ctx.GetService("Process");
    const request = await provider.load(process, directory, expected.url, {optionalPatch: true});
    await provider.verify(process, directory, request, expected);
    if (!request.head || !request.base || !active()) throw new Error(tr("changed"));
    const owner = await account(process, directory, request);
    verifyDisplayed(job, displayed, request, owner);
    return {request, account: owner, snapshot: provider.snapshot(request)};
}

function verifyDisplayed(job, displayed, request, owner) {
    const before = displayed?.request;
    if (!job.active() || (displayed?.account && !sameAccount(displayed.account, owner)) ||
        (before?.head && (before.url !== request.url || before.head !== request.head || before.base !== request.base ||
            !provider.sameRepository(owner.host, request.source, before.source)))) throw stale(job.tr);
}

// Match the finding card. Severity belongs to the badge, not the outgoing body.
function displayedBody(local) {
    if (local.author.kind !== "agent") return local.body;
    const prefix = "[" + local.author.severity.toUpperCase() + "]";
    return local.body.startsWith(prefix) ? local.body.slice(prefix.length).trimStart() || local.body : local.body;
}

async function prepareItem(ctx, job, view, sourceId) {
    const {sid, active, directory, tr} = job;
    const comments = ctx.GetService("Comments");
    const local = await source(comments, sid, sourceId, active, tr);
    if (!active() || !["user", "agent"].includes(local?.author.kind) ||
        local.placement.kind === "reply" || !local.body.trim()) throw new Error(tr("changed"));
    const body = displayedBody(local);
    const target = forge.target(view.request.url);
    if (target.cli === "glab" && /^\s*\/[a-z_]+\b/im.test(body))
        throw new Error(ctx.GetService("I18n").T("submit.commands"));
    const process = job.fixture ? null : ctx.GetService("Process");
    const p = await forge.locate(process, directory, view.request, view.snapshot, local);
    if (!active() || !unchanged(comments, sid, local, tr)) throw new Error(tr("changed"));
    const placement = p || {kind: local.placement.kind === "general" ? "general" : "unplaced"};
    const input = p ? {kind: "inline", path: local.placement.path, side: p.side, startLine: p.startLine,
        endLine: p.endLine, otherPath: p.side === "old" ? p.newPath : p.oldPath} : placement;
    return {sourceId, local, body, placement, input};
}

function sameItem(a, b) {
    return a.sourceId === b.sourceId && a.body === b.body &&
        JSON.stringify(a.local) === JSON.stringify(b.local) &&
        (a.placement.kind === "unplaced" ? b.placement.kind === "unplaced" : samePlacement(a.placement, b.placement));
}

function sameCheckout(prior, job) {
    return prior.sid === job.sid && prior.directory === job.directory && prior.expected.url === job.expected.url &&
        prior.expected.source === job.expected.source && prior.expected.target === job.expected.target &&
        prior.expected.headBranch === job.expected.headBranch && prior.expected.baseBranch === job.expected.baseBranch &&
        prior.origin.reference === job.origin.reference &&
        prior.origin.revision === job.origin.revision && prior.origin.branchBase === job.origin.branchBase &&
        !!prior.fixture === !!job.fixture;
}

function sameSource(prior, job, sourceId) {
    return prior.origin.sourceId === sourceId && sameCheckout(prior, job);
}

const idle = {kind: "idle"};
function step(state, event) {
    switch (event.kind) {
        case "begin":
            if (state.kind !== "submitting") return [{kind: "preparing", job: event.job,
                displayed: event.displayed, prior: state.prepared || state.prior}, "prepare"];
            break;
        case "prepared":
            if (state.kind === "preparing" && event.job === state.job)
                return [{kind: "confirming", job: state.job, prepared: event.prepared}, "notify"];
            break;
        case "confirm":
            if (state.kind === "confirming" && event.ticket === state.job.ticket &&
                event.operation === state.prepared.operation)
                return [{kind: "submitting", job: state.job}, "submit"];
            break;
        case "finish":
            if (event.job === state.job) return [{kind: "complete", job: state.job, result: event.result}, "notify"];
            break;
        case "release":
            if (event.ticket === state.job?.ticket) return [idle];
            break;
    }
    return [state];
}

function attach(ctx, publish, reviewingGit) {
    const comments = ctx.GetService("Comments"), sessions = ctx.GetService("Sessions");
    const process = ctx.GetService("Process"), server = ctx.GetService("Server");
    const i18n = ctx.GetService("I18n"), tr = key => i18n.T("publish." + key);
    const uncertain = () => ({kind: "uncertain", message: i18n.T("submit.unconfirmed")});
    // A prepared ticket owns just its pinned evidence, never the loaded patch.
    const posts = new Map();
    let worker = idle;

    // Keep the patch on this task's stack only while draining queued cards.
    // Fallback dialogs run in order even if a pending card is edited or removed.
    async function drain() {
        let first, view;
        try {
            for (;;) {
                const next = [...posts.values()].find(row => row.kind === "preparing");
                if (!next) return;
                const {job, displayed, prior} = next;
                let result;
                try {
                    if (!view || job.fixture || !first.active() || !sameCheckout(first, job)) {
                        view = await open(ctx, job, prior || displayed);
                        first = job;
                    } else verifyDisplayed(job, prior || displayed, view.request, view.account);
                    result = await prepare(job, view, prior);
                } catch (error) {
                    result = {kind: "failed", message: String(error.message || error).slice(0, 1200)};
                }
                if (result) dispatch({kind: "finish", job, result});
            }
        } finally {
            worker = idle;
        }
    }

    function dispatch(event) {
        const ticket = event.job?.ticket || event.ticket;
        const old = posts.get(ticket) || idle;
        const [next, effect] = step(old, event);
        if (next === idle) posts.delete(ticket);
        else posts.set(ticket, next);
        if (effect === "notify") publish();
        if (effect === "prepare" && worker === idle) {
            worker = {kind: "draining"};
            task.spawn(drain);
        }
        if (effect === "submit") task.spawn(async () => {
            const job = next.job;
            let result;
            try {
                if (!job.active()) throw new Error(tr("changed"));
                result = await submit(job, old.prepared);
            } catch (error) {
                result = {kind: "failed", message: String(error.message || error).slice(0, 1200)};
            }
            if (result) dispatch({kind: "finish", job, result});
        });
        return !!effect;
    }

    async function recover(job, owner, record) {
        if (record.sourceId !== job.origin.sourceId || record.snapshot.review.url !== job.expected.url ||
            record.placement.kind === "reply") throw new Error(tr("changed"));
        if (record.publication.kind === "posted") return {kind: "posted", url: record.publication.url};
        const target = forge.target(job.expected.url);
        try {
            const url = await single(ctx, record, owner, job, tr).prior(() =>
                forge.reconcile(process, job.directory, target, record, owner));
            if (url) return {kind: "posted", url};
        } catch (error) {
            if (error.uncertain) return uncertain();
            throw error;
        }
    }

    async function prepare(job, view, priorPreparation) {
        const {sid, origin, active} = job;
        const initial = original(comments, sid, origin.sourceId, tr);
        const request = pin(view.request);
        const prior = !job.fixture && comments.ReviewList(sid, request.url).find(c => c.sourceId === origin.sourceId);
        if (prior) {
            const record = comments.ReviewPublication(prior.id, "claim");
            if (!record) throw new Error(tr("busy"));
            try {
                const result = await recover(job, view.account, record);
                if (result) return result;
            } finally {
                comments.ReviewPublication(prior.id, "release");
            }
        }
        if (!active() || !unchanged(comments, sid, initial, tr)) throw new Error(tr("changed"));
        const item = await prepareItem(ctx, job, view, origin.sourceId);
        // Editing text preserves explicit general consent only at the same
        // source location, account and pinned request revision.
        const approved = priorPreparation?.item.placement.kind === "unplaced" &&
            JSON.stringify(priorPreparation.item.local.placement) === JSON.stringify(item.local.placement) &&
            JSON.stringify(priorPreparation.request) === JSON.stringify(request) &&
            (job.fixture || sameAccount(priorPreparation.account, view.account));
        if (item.placement.kind === "unplaced" && !approved && !await ctx.GetService("Dialog").ConfirmAsync({
            title: tr("stale"), body: request.url + "\n" + tr("fallback"), confirmLabel: tr("previewGeneral"),
        })) return {kind: "cancelled"};
        if (!active() || !unchanged(comments, sid, initial, tr)) throw new Error(tr("changed"));
        const operation = ctx.GetService("System").RandomId();
        dispatch({kind: "prepared", job, prepared: {operation, request, account: view.account, item}});
    }

    async function submit(job, prepared) {
        if (job.fixture) return {kind: "failed", message: tr("offline")};
        const {sid, origin, active, directory} = job;
        const view = await open(ctx, job, prepared);
        const item = await prepareItem(ctx, job, view, origin.sourceId);
        if (!sameItem(prepared.item, item)) throw new Error(tr("changed"));
        const fallback = item.placement.kind === "unplaced";
        const placement = fallback ? {kind: "general"} : item.placement;
        const id = await comments.ReviewForgePrepareAsync(sid, origin, view.snapshot,
            fallback ? placement : item.input, item.body);
        if (!active()) throw new Error(tr("changed"));
        const record = comments.ReviewPublication(id, "claim");
        if (!record) throw new Error(tr("busy"));
        try {
            if (record.body !== item.body || record.author.kind !== item.local.author.kind ||
                record.snapshot.base !== prepared.request.base || record.snapshot.head !== prepared.request.head ||
                !samePlacement(record.placement, placement)) throw new Error(tr("changed"));
            const result = await recover(job, view.account, record);
            if (result) return result;
            const target = forge.target(view.request.url);
            const at = placement.kind === "inline" ? await forge.anchor(process, directory, target, record, view.request) : null;
            if (placement.kind === "inline" && !at) throw new Error(tr("changed"));
            const authorize = async () => {
                await verifyRevision(process, directory, view.request, job.expected, tr("changed"));
                if (!sameAccount(prepared.account, await account(process, directory, view.request)) ||
                    !active() || !unchanged(comments, sid, item.local, tr)) throw new Error(tr("changed"));
            };
            try {
                const url = await single(ctx, record, view.account, job, tr).send(item.body, !!at, authorize, () =>
                    forge.send(process, directory, target, record, item.body, at, prepared.account));
                return {kind: "posted", url};
            } catch (error) {
                if (!error.uncertain) throw error;
                return uncertain();
            }
        } finally {
            comments.ReviewPublication(id, "release");
        }
    }

    const cancelPost = ticket => dispatch({kind: "release", ticket});
    const reset = () => posts.clear();
    sessions.RoutedChanged.Connect(reset);
    ctx.Disposing.Connect(reset);
    return {
        dropPost(sid) {
            for (const [ticket, state] of posts) if (state.job.sid === sid) cancelPost(ticket);
        },
        preparedPost(job, ref) {
            const state = posts.get(ref.ticket);
            if (state?.kind !== "confirming" || state.prepared.operation !== ref.operation ||
                !sameSource(state.job, job, ref.sourceId) || !state.job.active()) throw stale(tr);
            return state.prepared;
        },
        preparePost(sid, ticket, origin, expected, displayed) {
            const session = sessions.Routed();
            if (!ticket || !origin?.sourceId || origin.threadId || !expected?.url?.startsWith("https://") ||
                session?.id !== sid || !reviewingGit(sid)) return false;
            const fixture = displayed?.fixture ? {request: displayed.request || expected,
                account: displayed.account, snapshot: displayed.snapshot || {files: []}} : null;
            const job = {sid, ticket, origin, expected, directory: session.directory, tr, fixture,
                active() {
                    const now = sessions.Routed();
                    return posts.get(ticket)?.job === job && (fixture || server.IsLocal()) && now?.id === sid &&
                        now.serverId === session.serverId && now.directory === session.directory && reviewingGit(sid) &&
                        comments.ReviewLocalContext(sid)?.reference === origin.reference;
                },
            };
            const prior = posts.get(ticket)?.job;
            if (prior ? !sameSource(prior, job, origin.sourceId) : posts.size >= 100) return false;
            return dispatch({kind: "begin", job, displayed});
        },
        postResult(ticket) {
            const state = posts.get(ticket);
            if (!state) return null;
            if (state.kind === "complete") return state.result;
            if (state.kind !== "confirming") return {kind: state.kind};
            const {operation, request, account, item} = state.prepared;
            const placement = item.placement.kind === "unplaced" ? {kind: "general"} : item.placement;
            return {kind: "confirming", operation, ...request, account, sourceId: item.sourceId,
                placement, body: item.local.body, fixture: !!state.job.fixture};
        },
        confirmPost(ticket, operation) { return dispatch({kind: "confirm", ticket, operation}); },
        cancelPost,
    };
}
module.exports = {attach, open, pin, prepareItem, sameItem, unchanged, sameAccount, samePlacement, source, sameRevision, verifyRevision, stale};
