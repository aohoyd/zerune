// The contract exposes display rows and one short-lived confirmation token.
// Only this VM retains the exact inputs used to prepare a publication.
const publication = require("./branch_publication");
const delivery = require("./branch_delivery");
const batch = require("./branch_batch");

function sameDestination(preview, view) {
    return publication.sameAccount(preview.account, view.account) &&
        preview.request.url === view.request.url && publication.sameRevision(preview.request, view.request);
}

function sessionSource(id) {
    return id && !/^forge-(new|reply)-/.test(id);
}

function display(sourceId, kind, body, p, message) {
    const path = p.path || (p.side === "old" ? p.oldPath : p.newPath);
    return {sourceId, kind, body, path, side: p.side, first: p.startLine, last: p.endLine, message};
}

// An unplaced item can only reach confirming after explicit general consent.
// Re-check the original placement before converting it for delivery.
function outgoing(item) {
    if (item.placement.kind !== "unplaced") return item;
    const placement = {kind: "general"};
    return {...item, placement, input: placement};
}

async function prepare(ctx, job, displayed, check, selection, preparedPost) {
    const {sid, active, fixture} = job;
    const comments = ctx.GetService("Comments");
    const view = await publication.open(ctx, job, displayed);
    const action = fixture ? fixture.action : await delivery.action(ctx, job, view);
    const saved = check ? await delivery.recover(ctx, job, view) : await batch.status(ctx, job, view);
    if (!active()) throw new Error(job.tr("changed"));
    const pending = new Map(saved.map(row => [row.sourceId, row.kind]));
    const items = [], rows = [];
    const wanted = new Set(check || selection.map(ref => ref.sourceId));
    for (const record of comments.ReviewList(sid, view.request.url)) {
        const {sourceId, placement, body} = record;
        if (!wanted.delete(sourceId)) continue;
        const prior = record.publication.kind;
        const kind = prior === "posted" ? prior : pending.get(sourceId) ||
            (["uncertain", "submitting"].includes(prior) ? "uncertain" : check && "failed");
        if (!kind) continue;
        pending.set(sourceId, kind);
        const row = display(sourceId, kind, body, placement);
        if (kind === "failed" && sourceId.startsWith("forge-new-") && placement.kind === "general")
            row.retryDraft = true;
        rows.push(row);
    }
    // Submission can stop before creating a hosted record. A journal entry
    // still takes precedence if the native projection hasn't caught up.
    if (check) for (const sourceId of wanted) {
        const local = comments.ReviewLocalList(sid, sourceId)[0];
        const draft = !local && comments.ReviewLocalDrafts(sid, sourceId)[0];
        rows.push(display(sourceId, pending.get(sourceId) || "failed", local?.body || draft?.comment || sourceId,
            local?.placement || {path: draft?.file, side: draft?.side, startLine: draft?.startLine, endLine: draft?.stopLine}));
    }
    for (const ref of selection || []) {
        const {sourceId} = ref;
        const prepared = preparedPost(job, ref);
        const {item} = prepared;
        if (pending.has(sourceId)) {
            if (!rows.some(row => row.sourceId === sourceId))
                rows.push(display(sourceId, pending.get(sourceId), item.body, outgoing(item).placement));
            continue;
        }
        if (prepared.request.url !== view.request.url || (!fixture && !sameDestination(prepared, view)) ||
            !publication.unchanged(comments, sid, item.local, job.tr)) throw publication.stale(job.tr);
        items.push(item);
        rows.push(display(sourceId, "eligible", item.body, outgoing(item).placement));
    }
    const preview = {action, request: publication.pin(view.request), account: view.account, rows, fixture: !!fixture,
        operation: ctx.GetService("System").RandomId()};
    return {preview, items};
}

async function validate(ctx, job, prepared, ids) {
    const {preview, items} = prepared;
    const view = await publication.open(ctx, job, preview);
    if (!sameDestination(preview, view) || preview.action !== await delivery.action(ctx, job, view))
        throw new Error(job.tr("reselect"));
    const selected = items.filter(item => ids.includes(item.sourceId));
    if (selected.length !== ids.length) throw new Error(job.tr("reselect"));
    for (const item of selected) {
        const fresh = await publication.prepareItem(ctx, job, view, item.sourceId);
        if (!publication.sameItem(item, fresh)) throw new Error(job.tr("reselect"));
    }
    return {view, selected: selected.map(outgoing)};
}

const idle = {kind: "idle"};
function step(state, event) {
    if (event.job && event.kind !== "begin" && event.job !== state.job) return [state];
    if (event.kind !== "begin" && event.ticket !== state.job?.ticket) return [state];
    switch (event.kind) {
        case "begin":
            if (state.kind !== "publishing") return [{kind: "preparing", job: event.job}, "prepare"];
            break;
        case "ready":
            if (state.kind === "preparing")
                return [{kind: "selecting", job: state.job, prepared: event.prepared}, "notify"];
            break;
        case "submit":
            if (state.kind === "selecting" && !state.job.fixture && state.prepared.preview.operation === event.operation &&
                Array.isArray(event.ids) && event.ids.length && event.ids.length <= 100 &&
                new Set(event.ids).size === event.ids.length)
                return [{kind: "validating", job: state.job}, "validate"];
            break;
        case "validated":
            if (state.kind === "validating") return [{kind: "publishing", job: state.job}, "send"];
            break;
        case "result": return [{kind: "complete", job: state.job, result: event.result}, "notify"];
        case "release": return [idle];
    }
    return [state];
}

function attach(ctx, publish, reviewingGit, preparedPost) {
    const sessions = ctx.GetService("Sessions"), server = ctx.GetService("Server");
    const comments = ctx.GetService("Comments"), system = ctx.GetService("System");
    const tr = key => ctx.GetService("I18n").T("publish." + key);
    let state = idle;
    function dispatch(event) {
        const old = state, [next, effect] = step(old, event);
        state = next;
        if (effect === "notify") publish();
        if (effect === "prepare" || effect === "validate" || effect === "send") task.spawn(async () => {
            const {job} = next, {ticket} = job;
            try {
                if (!job.active()) throw new Error(tr("changed"));
                if (effect === "prepare") {
                    const prepared = await prepare(ctx, job, event.displayed, event.check, event.selection, preparedPost);
                    return dispatch({kind: "ready", job, ticket, prepared});
                }
                if (effect === "validate") {
                    const {view, selected} = await validate(ctx, job, old.prepared, event.ids);
                    return dispatch({kind: "validated", job, ticket, view, selected, action: old.prepared.preview.action});
                }
                const outcomes = await delivery.submit(ctx, job, event.view, event.selected, event.action);
                if (job.active() && event.action === "stage" && outcomes.some(row => row.kind === "staged"))
                    system.OpenExternal(event.view.request.url);
                dispatch({kind: "result", job, ticket, result: {kind: "outcomes", outcomes}});
            } catch (error) {
                const kind = effect === "send" ? "interrupted" :
                    effect === "validate" || (event.selection && error.reselect) ? "reselect" : "failed";
                dispatch({kind: "result", job, ticket, result: {kind, message: String(error.message || error).slice(0, 1200)}});
            }
        });
        return !!effect;
    }
    const reset = () => dispatch({kind: "release", ticket: state.job?.ticket});
    sessions.RoutedChanged.Connect(reset);
    ctx.Disposing.Connect(reset);
    return {
        dropChecklist(sid) { if (state.job?.sid === sid) reset(); },
        prepareReview(sid, ticket, origin, expected, displayed, check, selection) {
            if (check) {
                if (!Array.isArray(check) || selection) return false;
            } else if (!Array.isArray(selection) || !selection.length || selection.length > 100 ||
                selection.some(ref => !sessionSource(ref?.sourceId)) ||
                new Set(selection.map(ref => ref.sourceId)).size !== selection.length) return false;
            const session = sessions.Routed();
            if (!ticket || origin?.sourceId || origin?.threadId || !expected?.url?.startsWith("https://") ||
                session?.id !== sid || !reviewingGit(sid)) return false;
            const fixture = displayed?.fixture ? {request: displayed.request || expected, account: displayed.account,
                snapshot: displayed.snapshot || {files: []}, action: expected.forge === "github" ? "github" :
                    displayed.action === "stage" ? "stage" : "gitlab"} : null;
            const job = {sid, ticket, origin, expected, directory: session.directory, tr, fixture,
                active() {
                    const now = sessions.Routed();
                    return state.job === job && (fixture || server.IsLocal()) && now?.id === sid &&
                        now.serverId === session.serverId && now.directory === session.directory && reviewingGit(sid) &&
                        comments.ReviewLocalContext(sid)?.reference === origin.reference;
                },
            };
            return dispatch({kind: "begin", job, displayed, check, selection});
        },
        reviewResult(ticket) {
            if (!ticket || state.job?.ticket !== ticket) return null;
            if (state.kind === "complete") return state.result;
            if (state.kind === "selecting") return {kind: "selecting", ...state.prepared.preview};
            return {kind: state.kind};
        },
        submitReview(ticket, operation, ids) { return dispatch({kind: "submit", ticket, operation, ids}); },
        releaseReview(ticket) { dispatch({kind: "release", ticket}); },
    };
}

module.exports = {attach};
