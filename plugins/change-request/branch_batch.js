// The session request owns one CAS row, separate from the request page's drafts.
// Each id is the stable publication marker. The hosted comment already owns the
// immutable text and placement, even after the local source has been removed.
function parse(raw) {
    if (!raw) return [];
    const data = JSON.parse(raw);
    if (data.version !== 1 || !Array.isArray(data.items) || data.items.length > 2048 ||
        data.items.some(row => !row.id || !row.sourceId || !row.accountId ||
            !["preparing", "submitting", "staged", "uncertain", "rejected", "posted"].includes(row.kind)) ||
        new Set(data.items.map(row => row.sourceId)).size !== data.items.length)
        throw new Error("Cannot verify saved review deliveries.");
    return data.items;
}

function source(record) { return record.sourceId || record.id; }

// Charge non-ASCII text at the maximum UTF-8 width. The longest provider
// fragments use positive safe integers, and "staged" can grow to "submitting".
function fits(items, text, url) {
    const bytes = json => json.replace(/[^\x00-\x7f]/g, "xxxx").length;
    const id = Number.MAX_SAFE_INTEGER;
    const extra = bytes(JSON.stringify({draftId: id, reviewUrl: url + "#pullrequestreview-" + id,
        url: url + "#issuecomment-" + id})) + 4;
    let remaining = 1024 * 1024 - bytes(text);
    for (const row of items) if (row.kind !== "posted") remaining -= extra;
    return remaining >= 0;
}

function step(state, event) {
    switch (event.kind) {
        case "prepare":
            if (!state) return {...event.intent, kind: "preparing"};
            break;
        case "begin":
            if (state?.kind === "preparing" || state?.kind === "staged")
                return {...state, kind: "submitting"};
            break;
        case "review":
            if (["submitting", "uncertain"].includes(state?.kind) &&
                (!state.reviewUrl || state.reviewUrl === event.url)) return {...state, reviewUrl: event.url};
            break;
        case "staged":
            if (["preparing", "submitting", "uncertain", "staged"].includes(state?.kind) &&
                Number.isSafeInteger(event.draftId) && event.draftId > 0 &&
                (!state.draftId || state.draftId === event.draftId))
                return {...state, kind: "staged", draftId: event.draftId};
            break;
        case "uncertain":
            if (["preparing", "submitting", "staged"].includes(state?.kind))
                return {...state, kind: "uncertain"};
            break;
        case "posted":
            if (state?.kind !== "posted") {
                // Compact completed operations immediately. Keep a receipt even
                // if the process exits before ReviewList adopts the projection.
                const {id, sourceId, accountId, reviewUrl} = state || event.intent;
                return {id, sourceId, accountId, kind: "posted", url: event.url, reviewUrl};
            }
            break;
        case "rejected":
            if (state?.kind === "submitting" && !state.reviewUrl)
                return state.draftId ? {...state, kind: "staged"} : null;
            break;
        case "reset":
            if (state?.kind === "submitting" && state.action === "single")
                return {...state, kind: "rejected"};
            break;
        case "cancel":
            if (state?.kind === "preparing" || state?.kind === "rejected") return null;
            break;
    }
    throw new Error("The review delivery changed.");
}

function transaction(ctx, job, view, rows, action) {
    const comments = ctx.GetService("Comments"), {url} = view.request;
    const batchId = ctx.GetService("System").RandomId();
    const accountId = view.account.id;
    function intent(record) {
        const {id, snapshot} = record;
        return {id, sourceId: source(record), accountId, batchId, action,
            base: snapshot.base, head: snapshot.head};
    }
    const read = () => comments.ReviewBatchAsync(job.sid, url, rows[0].id);
    function owned(items, record) {
        const saved = items.find(row => row.sourceId === source(record));
        if (saved && (saved.id !== record.id || saved.accountId !== accountId ||
            (saved.kind !== "posted" && (saved.base !== record.snapshot.base ||
                saved.head !== record.snapshot.head)))) throw new Error(job.tr("busy"));
        return saved;
    }
    async function lookup(record) {
        return owned(parse(await read()), record);
    }
    async function change(selected, event) {
        if (!selected.length || selected.some(r => !rows.includes(r)) ||
            new Set(selected).size !== selected.length ||
            (event.url && !event.url.startsWith(url + "#"))) throw new Error(job.tr("changed"));
        // Unrelated claims can complete between read and commit. Retry only
        // this local merge. A failed commit never causes another provider call.
        let raw = await read();
        for (let attempt = 0; attempt < 8; attempt++) {
            const items = parse(raw);
            for (const record of selected) {
                const prev = owned(items, record);
                const next = step(prev, {...event, intent: {...intent(record), ...event.extra}});
                if (!next) items.splice(items.indexOf(prev), 1);
                else if (prev) items[items.indexOf(prev)] = next;
                else items.push(next);
            }
            if (items.length > 2048) throw new Error("Too many review submissions for this request.");
            const text = JSON.stringify({version: 1, items});
            // Recompute on every admission CAS, leaving recovery of older rows available.
            if (event.kind === "prepare" && !fits(items, text, url))
                throw new Error("Check pending deliveries or select fewer comments before submitting.");
            raw = await comments.ReviewBatchAsync(job.sid, url, rows[0].id, raw, text);
            if (raw === "saved") return;
        }
        throw new Error(job.tr("busy"));
    }
    function validate(selected) {
        if (!job.active() || selected.some(r => !comments.ReviewPublication(r.id, "validate",
            r.body, r.placement.kind !== "general", {...job.origin, sourceId: r.sourceId})))
            throw new Error(job.tr("changed"));
    }
    return {
        rows, lookup, batchId,
        async prepare(extra) {
            // A sibling may have retired the journal receipt before this
            // window adopted it. Recheck each source under its current claim.
            for (const record of rows) {
                if (!job.active() || !await comments.ReviewPublicationSavedAsync(record.id))
                    throw new Error(job.tr("changed"));
            }
            await change(rows, {kind: "prepare", extra});
        },
        validate,
        async begin(selected, remaining = selected) {
            validate(remaining);
            await change(selected, {kind: "begin"});
            try {
                validate(remaining);
            } catch (error) {
                await change(selected, {kind: "rejected"});
                throw error;
            }
        },
        staged: (record, draftId) => change([record], {kind: "staged", draftId}),
        review: (selected, url) => change(selected, {kind: "review", url}),
        rejected: selected => change(selected, {kind: "rejected"}),
        async reset(record, kind) {
            // Save the rejection before queuing the native transition. A crash
            // on either side of the flush can then resume this reset locally.
            if (kind === "submitting") {
                if (!comments.ReviewPublication(record.id, "rejected")) return false;
                // Yield to the host's FIFO before checking its saved projection.
                await read();
            } else if (kind !== "local" && kind !== "preview") return false;
            if (!await comments.ReviewPublicationSavedAsync(record.id)) return false;
            await change([record], {kind: "cancel"});
            return true;
        },
        rejectSingle: record => change([record], {kind: "reset"}),
        uncertain: selected => change(selected, {kind: "uncertain"}),
        cancel: selected => change(selected, {kind: "cancel"}),
        async posted(record, receipt) {
            if (!receipt?.startsWith(url + "#")) throw new Error(job.tr("changed"));
            await change([record], {kind: "posted", url: receipt});
            comments.ReviewPublication(record.id, "posted", receipt);
        },
    };
}

async function claimed(comments, ids, job, run) {
    const locked = new Map();
    try {
        for (const id of ids.slice().sort()) {
            const row = comments.ReviewPublication(id, "claim");
            if (!row) throw new Error(job.tr("busy"));
            locked.set(id, row);
        }
        return await run(ids.map(id => locked.get(id)));
    } finally {
        for (const id of locked.keys()) comments.ReviewPublication(id, "release");
    }
}

function summary(item, account) {
    const {id, sourceId, draftId, url, reviewUrl} = item;
    if (item.accountId !== account.id) return {id, sourceId, kind: "busy"};
    const kind = ["preparing", "submitting", "rejected"].includes(item.kind) ? "uncertain" : item.kind;
    return {id, sourceId, kind, draftId, url, reviewUrl};
}

// A confirmed native receipt outlives the bounded journal. Never remove the
// only copy, including when a crash interrupted the native projection.
async function settle(comments, job, view, raw) {
    const {url} = view.request;
    const items = parse(raw), retired = new Set(), restored = new Set(), locked = [];
    try {
        for (const item of items) {
            if (item.kind !== "posted") continue;
            if (!job.active() || locked.length >= 100) break;
            const record = comments.ReviewPublication(item.id, "claim");
            if (!record) continue;
            locked.push(item.id);
            if (source(record) !== item.sourceId || record.snapshot.review.url !== url ||
                record.snapshot.review.session !== job.sid) continue;
            if (record.publication.kind !== "posted") {
                if (item.accountId === view.account.id && comments.ReviewPublication(item.id, "posted", item.url))
                    restored.add(item.id);
            } else if (record.publication.url === item.url && await comments.ReviewPublicationSavedAsync(item.id)) {
                retired.add(item.id);
            }
        }
        if (retired.size) {
            const remaining = items.filter(item => !retired.has(item.id));
            await comments.ReviewBatchAsync(job.sid, url, locked[0], raw, JSON.stringify({version: 1, items: remaining}));
        }
        return items.map(row => ({...summary(row, view.account), restored: restored.has(row.id)}));
    } finally {
        for (const id of locked) comments.ReviewPublication(id, "release");
    }
}

async function status(ctx, job, view) {
    if (job.fixture) return [];
    const comments = ctx.GetService("Comments");
    const raw = await comments.ReviewBatchAsync(job.sid, view.request.url);
    const rows = await settle(comments, job, view, raw);
    if (!job.active()) return rows;
    // Older single posts have only the native claim and publication state.
    const known = new Set(rows.map(row => row.sourceId));
    for (const {id, sourceId, publication} of comments.ReviewList(job.sid, view.request.url)) {
        if (sourceId && !known.has(sourceId) && ["submitting", "uncertain"].includes(publication.kind))
            rows.push({id, sourceId, kind: "uncertain"});
    }
    return rows;
}

async function submit(ctx, job, view, items, action, send) {
    if (job.fixture || !job.active() || !items.length || items.length > 100 ||
        new Set(items.map(item => item.sourceId)).size !== items.length ||
        items.some(item => !["user", "agent"].includes(item.local.author.kind) ||
            !["inline", "general"].includes(item.placement.kind) ||
            /^forge-(new|reply)-/.test(item.sourceId))) throw new Error(job.tr("changed"));
    const comments = ctx.GetService("Comments");
    const {samePlacement, unchanged} = require("./branch_publication");
    const ids = [];
    for (const item of items) {
        if (!job.active()) throw new Error(job.tr("changed"));
        const origin = {...job.origin, sourceId: item.sourceId};
        ids.push(await comments.ReviewForgePrepareAsync(job.sid, origin, view.snapshot, item.input, item.body));
    }
    return claimed(comments, ids, job, async rows => {
        const tx = transaction(ctx, job, view, rows, action);
        tx.validate(rows);
        for (let i = 0; i < rows.length; i++) {
            const record = rows[i], item = items[i], snapshot = record.snapshot;
            if (record.sourceId !== item.sourceId || record.body !== item.body ||
                record.author.kind !== item.local.author.kind ||
                snapshot.review.url !== view.request.url || snapshot.head !== view.request.head ||
                snapshot.base !== view.request.base || !samePlacement(record.placement, item.placement) ||
                !unchanged(comments, job.sid, item.local, job.tr)) throw new Error(job.tr("changed"));
        }
        const {start, mergeRequestId} = view.request;
        await tx.prepare({start, mergeRequestId});
        let message;
        try {
            await send(tx);
        } catch (error) {
            message = String(error.message || error).slice(0, 1200);
        } finally {
            // Only untouched sources are proven unsent. Interrupted writes
            // remain locked until a read verifies their actual outcome.
            const saved = parse(await comments.ReviewBatchAsync(job.sid, view.request.url, rows[0].id));
            const untouched = rows.filter(r => saved.some(s => s.id === r.id && s.kind === "preparing"));
            if (untouched.length) await tx.cancel(untouched);
        }
        const outcomes = parse(await comments.ReviewBatchAsync(job.sid, view.request.url, rows[0].id));
        return rows.map(record => {
            const saved = outcomes.find(s => s.id === record.id);
            const result = saved ? summary(saved, view.account) : {sourceId: record.sourceId, kind: "failed"};
            if (message && result.kind !== "posted") result.message = message;
            return result;
        });
    });
}

async function check(tx, record, delivery, reconcile) {
    if (delivery?.kind === "posted") return delivery.url;
    if (delivery?.kind === "preparing") {
        // We hold the source lock, so the former claimant exited before begin.
        await tx.cancel([record]);
        return null;
    }
    const result = await reconcile(record, delivery);
    if (result?.reviewUrl && !delivery.reviewUrl) await tx.review([record], result.reviewUrl);
    if (result?.kind === "posted") {
        await tx.posted(record, result.url);
        return result.url;
    }
    if (result?.kind === "staged") await tx.staged(record, result.draftId);
    if (result?.kind === "uncertain" && delivery.kind !== "uncertain") await tx.uncertain([record]);
    return result === false ? false : null;
}

async function recover(ctx, job, view, reconcile) {
    const comments = ctx.GetService("Comments");
    const pending = await status(ctx, job, view);
    if (!job.active()) throw new Error(job.tr("changed"));
    const confirmed = new Set(comments.ReviewList(job.sid, view.request.url)
        .filter(row => row.publication.kind === "posted").map(row => row.id));
    for (const item of pending) {
        if (!job.active()) break;
        if (item.kind === "busy" || item.restored || confirmed.has(item.id)) continue;
        const record = comments.ReviewPublication(item.id, "claim");
        if (!record) continue;
        try {
            const tx = transaction(ctx, job, view, [record], "check");
            const saved = await tx.lookup(record);
            if (!saved) {
                const {kind, body, inline} = record.publication;
                if (!record.sourceId || record.sourceId !== item.sourceId || !["submitting", "uncertain"].includes(kind) ||
                    !await comments.ReviewPublicationSavedAsync(record.id)) continue;
                const original = {...record, body, placement: inline ? record.placement : {kind: "general"}};
                const found = await reconcile(original, {action: "single"}, pending);
                if (found.kind === "posted") await tx.posted(record, found.url);
                continue;
            }
            if (saved.kind === "rejected") {
                await tx.reset(record, record.publication.kind);
                continue;
            }
            const url = await check(tx, record, saved, (row, delivery) => {
                if (!row.sourceId && delivery.action === "single") row = {...row, body: delivery.body,
                    placement: delivery.inline ? row.placement : {kind: "general"}};
                return reconcile(row, delivery, pending);
            });
            if (url && saved.kind === "posted" && record.publication.kind !== "posted")
                comments.ReviewPublication(item.id, "posted", url);
        } finally {
            comments.ReviewPublication(item.id, "release");
        }
    }
    if (!job.active()) throw new Error(job.tr("changed"));
    return status(ctx, job, view);
}

// Single sends arrive with their claim already held. A batch that staged this
// marker must still block them, even if ReviewList hasn't seen an update yet.
function single(ctx, record, account, job, tr) {
    const comments = ctx.GetService("Comments"), {session, url} = record.snapshot.review;
    const owner = {sid: session, tr, origin: job?.origin, active: () => !job || job.active()};
    const tx = transaction(ctx, owner, {request: {url}, account}, [record], "single");
    return {
        async prior(reconcile) {
            const saved = await tx.lookup(record);
            if (saved?.kind === "rejected") {
                if (!await tx.reset(record, record.publication.kind)) throw new Error(tr("busy"));
                return null;
            }
            const receipt = await check(tx, record, saved, async () => {
                const found = await reconcile(saved);
                return found ? {kind: "posted", url: found} : found;
            });
            if (receipt) {
                if (saved?.kind === "posted" && record.publication.kind !== "posted")
                    comments.ReviewPublication(record.id, "posted", receipt);
                return receipt;
            }
            if ((saved && saved.kind !== "preparing") ||
                ["uncertain", "submitting"].includes(record.publication.kind)) {
                const error = new Error(tr("busy"));
                error.uncertain = true;
                throw error;
            }
            return receipt;
        },
        async send(body, inline, authorize, send) {
            tx.validate([record]);
            // Individual posts can run with the discussion overlay hidden.
            await status(ctx, owner, {request: {url}, account});
            await tx.prepare(record.sourceId ? {} : {body, inline});
            await tx.begin([record]);
            try {
                await authorize();
                tx.validate([record]);
            } catch (error) {
                await tx.rejected([record]);
                throw error;
            }
            if (!comments.ReviewPublication(record.id, "preview", body) ||
                !comments.ReviewPublication(record.id, "submit", body, inline, job?.origin)) {
                await tx.rejected([record]);
                throw new Error(tr("changed"));
            }
            let receipt;
            try {
                receipt = await send();
                await tx.posted(record, receipt);
            } catch (error) {
                if (error.rejected) {
                    await tx.rejectSingle(record);
                    await tx.reset(record, "submitting");
                } else {
                    error.uncertain = true;
                    comments.ReviewPublication(record.id, "uncertain");
                    // A storage error can leave the durable state submitting.
                    // Both states require read-only recovery before another write.
                    try { await tx.uncertain([record]); } catch (_) {}
                }
                throw error;
            }
            return receipt;
        },
    };
}

module.exports = {submit, status, recover, single};
