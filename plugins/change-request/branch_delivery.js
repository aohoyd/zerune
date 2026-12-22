const post = require("./post");
const github = require("./github_review");
const gitlab = require("./gitlab_review");
const drafts = require("./gitlab_drafts");
const batch = require("./branch_batch");
const {sameAccount, verifyRevision} = require("./branch_publication");
const {account} = require("./drafts");

function entryFor(ctx, job, view) {
    const process = ctx.GetService("Process"), i18n = ctx.GetService("I18n");
    const target = post.target(view.request.url);
    const ensure = () => {
        if (!job.active() || target.host !== view.account.host) throw new Error(job.tr("changed"));
    };
    // Cancel further reads on navigation. A dispatched write still belongs
    // to the original claim and must be recorded even after navigation.
    const reader = {async RunAsync(spec) {
        ensure();
        const out = await process.RunAsync(spec);
        ensure();
        return out;
    }};
    ensure();
    return {reader, process, ensure, target, directory: job.directory, request: view.request, owner: view.account,
        tr: (key, vars) => i18n.T("submit." + key, vars)};
}

async function action(ctx, job, view) {
    const entry = entryFor(ctx, job, view);
    if (entry.target.cli === "gh") return "github";
    if (job.fixture) return "stage";
    const choice = await drafts.action(entry, entry.target);
    entry.ensure();
    return choice;
}

async function verifyOwner(entry) {
    const current = await account(entry.reader, entry.directory, entry.request);
    if (!sameAccount(current, entry.owner)) throw new Error(entry.tr("stale"));
}

async function permissions(entry, choice, inline) {
    const {target, owner, tr} = entry;
    if (target.cli === "gh") {
        if (choice !== "github") throw new Error(tr("stale"));
        await github.permissions(entry, target, owner, tr, inline);
    } else {
        await gitlab.canComment(entry, target, owner, tr);
        if (choice !== await drafts.action(entry, target)) throw new Error(tr("stale"));
    }
}

function prepare(entry, item) {
    const {request, target, tr} = entry, p = item.placement;
    if (target.cli === "glab") {
        if (/^\s*\/[a-z_]+\b/im.test(item.body)) throw new Error(tr("commands"));
        if (!Number.isSafeInteger(request.mergeRequestId) || request.mergeRequestId < 1)
            throw new Error(tr("invalid"));
    }
    let at;
    if (p.kind === "inline") {
        const patch = request.patches[p.newPath];
        at = patch && post.endpoints(patch, p);
        if (!at) throw new Error(tr("invalid"));
        if (target.cli === "glab") {
            if (!/^[a-f\d]{40,64}$/i.test(request.start)) throw new Error(tr("invalid"));
            at.startSha = request.start;
        }
    }
    return {item, at};
}

// Keep the marker index local to one read pass. A preflight index cannot
// establish delivery of a later write, even on an unchanged revision.
function lookup(entry, ids) {
    const {target, owner} = entry, gitlab = target.cli === "glab";
    const pages = new Map(), reviews = new Map();
    async function read(route) {
        if (!pages.has(route)) pages.set(route, await post.marked(entry, target, route, ids));
        return pages.get(route);
    }
    return async (record, saved) => {
        const inline = record.placement.kind === "inline";
        const notes = await read(gitlab || inline ? target.inline : target.general);
        const note = notes.get(record.id);
        let reviewUrl = saved.reviewUrl;
        if (saved.action === "github" && inline && !reviewUrl) {
            if (!reviews.has(saved.batchId)) {
                const op = {id: saved.batchId, decision: "comment", head: saved.head};
                reviews.set(saved.batchId, await github.recover(entry, target, owner, op, ""));
            }
            reviewUrl = reviews.get(saved.batchId);
        }
        if (notes.has(record.id)) {
            if (!note || saved.action === "github" && inline &&
                (!reviewUrl || target.url + "#pullrequestreview-" + note.pull_request_review_id !== reviewUrl))
                return {kind: "uncertain", reviewUrl};
            const response = gitlab && inline ? {notes: [note]} : note;
            const url = post.confirmDraft(target, owner, record, response, gitlab && saved.action !== "single");
            return url ? {kind: "posted", url, reviewUrl} : {kind: "uncertain", reviewUrl};
        }
        if (gitlab && saved.action !== "single") {
            const pending = await read(drafts.route(target));
            const draft = pending.get(record.id);
            if (draft && (!saved.draftId || draft.id === saved.draftId) &&
                drafts.matches(draft, owner, record, saved, saved.position)) return {kind: "staged", draftId: draft.id};
            if (pending.has(record.id)) return {kind: "uncertain"};
        }
        return {kind: "absent", reviewUrl};
    };
}

async function recover(ctx, job, view) {
    if (job.fixture) return [];
    const entry = entryFor(ctx, job, view);
    let find;
    const results = await batch.recover(ctx, job, view, async (record, saved, pending) => {
        if (!find) {
            await verifyOwner(entry);
            find = lookup(entry, new Set(pending.filter(row => row.kind !== "posted" && row.kind !== "busy")
                .map(row => row.id)));
        }
        if (record.placement.kind === "reply") {
            const url = await post.reconcile(entry.reader, entry.directory, entry.target, record, entry.owner);
            return url ? {kind: "posted", url} : {kind: "uncertain"};
        }
        const result = await find(record, saved);
        return result.kind === "absent" ? {...result, kind: "uncertain"} : result;
    });
    if (find) await verifyOwner(entry);
    return results;
}

async function reconcile(entry, tx, rows, action, reviewUrl) {
    const find = lookup(entry, new Set(rows.map(r => r.id)));
    const {head, start, mergeRequestId} = entry.request;
    const saved = {action, reviewUrl, batchId: tx.batchId, head, start, mergeRequestId};
    for (const row of rows) {
        const result = await find(row, {...saved, draftId: (await tx.lookup(row)).draftId});
        if (result.reviewUrl && !reviewUrl) await tx.review([row], result.reviewUrl);
        if (result.kind === "posted") await tx.posted(row, result.url);
        else if (result.kind === "staged") await tx.staged(row, result.draftId);
        else await tx.uncertain([row]);
    }
}

async function dispatch(entry, job, tx, choice, rows, spec, remaining = rows) {
    const inline = rows.some(row => row.placement.kind === "inline");
    const staged = spec.staged;
    await permissions(entry, choice, inline);
    if (staged) {
        await verifyOwner(entry);
        try {
            spec = await drafts.bulk(entry, entry.target, entry.owner, entry.request, staged);
        } catch (error) {
            await tx.uncertain(rows);
            throw error;
        }
    }
    await tx.begin(rows, remaining);
    try {
        const revision = () => verifyRevision(entry.reader, entry.directory, entry.request, job.expected, entry.tr("stale"));
        if (staged) await drafts.verifySelected(entry, staged, revision);
        else await revision();
        await verifyOwner(entry);
        tx.validate(remaining);
    } catch (error) {
        await tx.rejected(rows);
        throw error;
    }
    try {
        return await post.write(entry.process, entry.directory, entry.target, spec);
    } catch (error) {
        if (error.rejected) {
            await tx.rejected(rows);
            throw new Error(entry.tr("rejected", {status: error.rejected}));
        }
        // A timeout may have happened after the server committed. Attempt
        // reads only and leave any unmatched markers locked.
        await reconcile(entry, tx, rows, choice);
        throw new Error(entry.tr("unconfirmed"));
    }
}

async function sendGithub(entry, job, tx, records) {
    const {target, owner, request} = entry;
    const inline = records.filter(r => r.at);
    if (inline.length) {
        const op = {id: tx.batchId, head: request.head, decision: "comment"};
        const rows = inline.map(r => r.item);
        const response = await dispatch(entry, job, tx, "github", rows, github.review(target, op, "", inline), tx.rows);
        const url = github.receipt(target, owner, op, "", response);
        if (url) await tx.review(rows, url);
        await reconcile(entry, tx, rows, "github", url);
        if (!url) throw new Error(entry.tr("unconfirmed"));
    }
    for (const {item, at} of records) {
        if (at) continue;
        const spec = post.comment(target, item, item.body);
        const response = await dispatch(entry, job, tx, "github", [item], spec);
        const url = post.confirmDraft(target, owner, item, response);
        if (!url) {
            await tx.uncertain([item]);
            throw new Error(entry.tr("unconfirmed"));
        }
        await tx.posted(item, url);
    }
}

async function sendGitlab(entry, job, tx, records, choice) {
    const {target, owner, request} = entry;
    const staged = [];
    for (const {item, spec} of records) {
        const draft = await dispatch(entry, job, tx, choice, [item], spec, tx.rows);
        if (!drafts.matches(draft, owner, item, request, spec.data.position)) {
            await tx.uncertain([item]);
            throw new Error(entry.tr("unconfirmed"));
        }
        await tx.staged(item, draft.id);
        staged.push({item, spec, draftId: draft.id});
    }
    if (choice === "stage") return;
    await dispatch(entry, job, tx, choice, tx.rows, {staged});
    await reconcile(entry, tx, tx.rows, choice);
}

async function submit(ctx, job, view, items, choice) {
    if (job.fixture) throw new Error(job.tr("offline"));
    const entry = entryFor(ctx, job, view);
    if (choice !== await action(ctx, job, view)) throw new Error(job.tr("changed"));
    return batch.submit(ctx, job, view, items, choice, async tx => {
        const records = tx.rows.map(row => prepare(entry, row));
        const find = lookup(entry, new Set(tx.rows.map(r => r.id)));
        await verifyOwner(entry);
        for (const record of records) {
            const {item, at} = record;
            if (choice !== "github") record.spec = drafts.create(entry.target, item, at);
            const prior = await find(item, {start: view.request.start, mergeRequestId: view.request.mergeRequestId,
                position: record.spec?.data.position});
            if (prior.kind === "absent") continue;
            if (prior.kind === "posted") await tx.posted(item, prior.url);
            if (prior.kind === "staged") await tx.staged(item, prior.draftId);
            if (prior.kind === "uncertain") await tx.uncertain([item]);
            throw new Error(entry.tr("stale"));
        }
        tx.validate(tx.rows);
        if (choice === "github") await sendGithub(entry, job, tx, records);
        else await sendGitlab(entry, job, tx, records, choice);
    });
}

module.exports = {action, submit, recover};
