// packages/desktop/plugins/review/panel.js keeps the reading position in the
// Review panel. A publication preview temporarily replaces the page body.
const ui = require("@opencode/ui");
const post = require("./post");
const comments = require("./publish_comment");

function step(state, event) {
    switch (event.kind) {
        case "open":
            if (state.kind === "idle") return [{kind: "checking", job: event.job}, "inspect"];
            break;
        case "ready":
            if (state.kind === "checking" && state.job === event.job)
                return [{kind: "preview", ...event.preview}];
            break;
        case "toggle":
            if (state.kind === "preview" && !state.single) {
                const selected = new Set(state.selected);
                if (selected.has(event.id)) selected.delete(event.id);
                else selected.add(event.id);
                return [{...state, selected}];
            }
            break;
        case "choose":
            if (state.kind === "preview" && !state.single && !state.access[event.decision])
                return [{...state, decision: event.decision}];
            break;
        case "submit":
            if (state.kind === "preview" && state === event.preview)
                return [{kind: "submitting", job: event.job}, "send"];
            break;
        case "check":
            if (state.kind === "uncertain" && state.saved === event.saved)
                return [{kind: "reconciling", job: event.job}, "reconcile"];
            break;
        case "finish":
            if (state.job === event.job) return [event.result, "finish"];
            break;
        case "dismiss":
            if (!["submitting", "reconciling", "idle"].includes(state.kind)) return [{kind: "idle"}, "hide"];
            break;
    }
    return [state];
}

function summaryItem(op, data) {
    return {id: op.id, body: data.summary, placement: {kind: "general"}};
}

function confirmed(data, op, url) {
    const ids = new Set(op.ids);
    const items = data.items.filter(item => !ids.has(item.id));
    const receipt = {id: op.id, head: op.head, ids: op.ids, summary: op.summary, decision: op.decision, url};
    return {...data, items, intent: null, receipts: [...(data.receipts || []).slice(-255), receipt],
        ...(op.summary ? {summary: "", summarySnapshot: null} : {})};
}

function attach(ctx, entry, report) {
    const system = ctx.GetService("System"), process = ctx.GetService("Process"),
        server = ctx.GetService("Server"), service = ctx.GetService("Comments"), i18n = ctx.GetService("I18n");
    const tr = (key, vars) => i18n.T("submit." + key, vars);
    const request = entry.state.request, target = post.target(request.url);
    const api = target.cli === "gh" ? require("./github_review") : require("./gitlab_review");
    const read = entry.drafts.read;
    let state = {kind: "idle"};

    function dispatch(event) {
        const [next, effect] = step(state, event);
        if (state === next) return;
        state = next;
        if (effect === "inspect") report({kind: "preview"});
        else report({kind: effect === "hide" ? "dismiss" : "drafts"});
        if (effect === "finish" && state.posted?.length) {
            entry.dispatch({kind: "retryDiscussions"});
            task.spawn(() => entry.revision.check());
        }
        return effect;
    }
    const dismiss = () => dispatch({kind: "dismiss"});
    const busy = () => state.kind === "submitting" || state.kind === "reconciling";
    function ensure(job, saved) {
        if (state.job !== job || saved !== read() || !server.IsLocal() || !entry.revision.valid(job.token))
            throw new Error(tr("stale"));
    }
    async function permissions(job, saved) {
        ensure(job, saved);
        const access = await api.permissions(entry, target, saved.account, tr);
        const latest = await entry.revision.guard(job.token);
        ensure(job, saved);
        if (!latest.open || latest.state !== request.state || latest.author !== request.author)
            throw new Error(tr("closed"));
        if (latest.state === "draft") access.approve = access.changes = tr("draft");
        return access;
    }
    function open(single, previous) {
        const saved = read(), job = {token: entry.revision.capture()};
        if (!saved || dispatch({kind: "open", job}) !== "inspect") return;
        task.spawn(async () => {
            try {
                await entry.drafts.verify(saved);
                if (state.job !== job) return;
                if (saved.data.intent)
                    return dispatch({kind: "finish", job, result: {kind: "uncertain", saved}});
                let access;
                try {
                    access = await permissions(job, saved);
                } catch (error) {
                    if (saved !== read()) throw error;
                    // A publication denial permits private editing only for the verified owner.
                    await entry.drafts.verify(saved);
                    const message = String(error.message || error);
                    access = {comment: message, approve: message, changes: message};
                }
                const items = saved.data.items.filter(c => !single || c.id === single);
                const resume = previous && previous.saved.account.id === saved.account.id;
                const selected = new Set(items.filter(c => !saved.unplaced.has(c) &&
                    (!resume || previous.selected.has(c.id))).map(c => c.id));
                if (!single && saved.data.summary.trim() &&
                    (!resume || previous.selected.has("summary") || !previous.saved.data.summary.trim())) selected.add("summary");
                const decision = resume && !access[previous.decision] ? previous.decision : "comment";
                const preview = {saved, single, access, selected, items, token: job.token, decision};
                dispatch({kind: "ready", job, preview});
            } catch (error) {
                dispatch({kind: "finish", job, result: {kind: "failed", message: String(error.message || error)}});
            }
        });
    }

    async function finishError(job, saved, error, posted = []) {
        let result = {kind: posted.length ? "partial" : "failed", posted};
        if (saved === read() && saved.data.intent) {
            // Dispatch or reconciliation may have outlived the CLI login.
            try {
                await entry.drafts.verify(saved);
                result = {kind: "uncertain", saved, posted};
            } catch (verification) {
                error = verification;
            }
        }
        dispatch({kind: "finish", job, result: {...result, message: String(error.message || error)}});
    }

    async function publish(job, preview) {
        const {selected, items, decision, access, single} = preview;
        const chosen = items.filter(c => selected.has(c.id));
        const calls = api.operations(chosen, selected.has("summary"), decision, single);
        const posted = [];
        let saved = preview.saved;
        try {
            ensure(job, saved);
            if (saved.data.intent || !calls.length || access[decision] ||
                decision === "changes" && !selected.has("summary")) throw new Error(tr("invalid"));
            // Validate every location before the first write. Check each remote
            // thread/version again if preceding calls could have taken time.
            const prepare = item => comments.prepareDraft(entry, target, item, service, tr);
            if (calls.length > 1) for (const item of chosen) await prepare(item);
            if (selected.has("summary")) await prepare(summaryItem({}, saved.data));
            for (const call of calls) {
                ensure(job, saved);
                const op = {...call, id: system.RandomId(), head: request.head, base: request.base};
                const records = [];
                for (const id of op.ids) records.push(await prepare(chosen.find(c => c.id === id)));
                if (op.kind === "comment" && op.summary) records.push({item: summaryItem(op, saved.data)});
                const summary = op.summary ? saved.data.summary : "";
                const first = records[0];
                const spec = op.kind === "comment" ? post.comment(target, first.item, first.item.body, first.at) :
                    api.review(target, op, summary, records);
                await entry.drafts.verify(saved);
                const fresh = await permissions(job, saved);
                if (JSON.stringify(fresh) !== JSON.stringify(access)) throw new Error(tr("stale"));
                // Only this successful CAS authorizes one dispatch. Reopening an
                // existing intent can perform reads, never a second write.
                saved = await entry.drafts.commit(saved, {...saved.data, intent: op});
                let response;
                try {
                    ensure(job, saved);
                } catch (error) {
                    saved = await entry.drafts.commit(saved, {...saved.data, intent: null});
                    throw error;
                }
                try {
                    response = await post.write(process, entry.directory, target, spec);
                } catch (error) {
                    if (!error.rejected) throw new Error(tr("uncertain"));
                    saved = await entry.drafts.commit(saved, {...saved.data, intent: null});
                    throw new Error(tr("rejected", {status: error.rejected}));
                }
                const url = op.kind === "comment" ?
                    comments.confirmDraft(target, saved.account, first.item, response) :
                    await api.receipt(target, saved.account, op, summary, response, entry);
                if (!url) throw new Error(tr("uncertain"));
                saved = await entry.drafts.commit(saved, confirmed(saved.data, op, url));
                posted.push(saved.data.receipts[saved.data.receipts.length - 1]);
            }
            dispatch({kind: "finish", job, result: {kind: "complete", posted}});
        } catch (error) {
            await finishError(job, saved, error, posted);
        }
    }

    async function reconcile(job, saved) {
        const {data, account} = saved, op = data.intent;
        try {
            await entry.drafts.verify(saved);
            const item = op.summary ? summaryItem(op, data) : data.items.find(c => c.id === op.ids[0]);
            const url = op.kind === "comment" ? await comments.recoverDraft(entry, target, account, item) :
                await api.recover(entry, target, account, op, op.summary ? data.summary : "");
            if (!url) throw new Error(tr("unconfirmed"));
            const next = await entry.drafts.commit(saved, confirmed(data, op, url));
            const posted = next.data.receipts.slice(-1);
            dispatch({kind: "finish", job, result: {kind: "reconciled", posted}});
        } catch (error) {
            await finishError(job, saved, error);
        }
    }

    function render(px, width) {
        const view = state;
        const text = (value, strong) => ui.text(value, {size: strong ? 14 : 13, lineHeight: 20,
            wrap: true, color: strong ? "text-strong" : "text-weak"});
        const button = (key, label, action, disabled, primary) => ui.button({
            key: "submit-" + key, text: label, size: "small", variant: primary ? "primary" : "neutral",
            disabled: !!disabled, onPress: () => { if (state === view) action(); },
        });
        const rows = [text(tr(view.kind), true)];
        const footer = [];
        const saved = read();
        if (view.message && view.message !== tr(view.kind)) rows.push(text(view.message));
        if (view.kind === "preview" && (view.saved !== saved || !view.access.comment && !entry.revision.valid(view.token))) {
            rows.push(text(tr("stale")));
        } else if (view.kind === "preview") {
            const {single, access, decision, selected} = view;
            const edit = (kind, id) => {
                dismiss();
                entry.drafts.act({kind, id}, () => open(null, view));
            };
            const toggle = (id, label, disabled) => ui.checkbox({
                key: "select-" + id, text: label, checked: selected.has(id), disabled: !!disabled,
                onChange: () => { if (state === view) dispatch({kind: "toggle", id}); },
            });
            rows.push(text("@" + saved.account.login + " → " + request.url, true),
                text(request.base + " → " + request.head), text(tr("visibility")));
            const line = nodes => width < 410 ? ui.col({gap: 6}, nodes) : ui.row({gap: 6, align: "center"}, nodes);
            if (!single) {
                rows.push(line(["comment", "approve", "changes"].map(choice =>
                    button(choice, tr(choice), () => dispatch({kind: "choose", decision: choice}),
                        access[choice], decision === choice))));
                for (const reason of new Set([access.approve, access.changes])) if (reason) rows.push(text(reason));
                const summary = saved.data.summary;
                rows.push(line([
                    toggle("summary", i18n.T("drafts.summary"), !summary.trim()),
                    button("summary", tr("edit"), () => edit("summary")),
                    button("add", i18n.T("drafts.add"), () => edit("general")),
                ]));
                if (summary) rows.push(text(summary, true));
            } else if (access.comment) rows.push(text(access.comment));
            for (const item of view.items) {
                const p = item.placement, moved = saved.unplaced.has(item);
                const label = entry.drafts.location(p) + (p.kind === "reply" ? " · " + p.threadId : "");
                const fields = single ? [] : [toggle(item.id, tr("include"), moved)];
                fields.push(text(label, true));
                if (moved) fields.push(text(i18n.T("drafts.relocate"), true));
                if (p.excerpt) fields.push(text(p.excerpt));
                fields.push(text(item.body, true));
                if (!single) fields.push(button(item.id, i18n.T("drafts.manage"), () => edit("actions", item.id)));
                rows.push(ui.col({w: "full", pad: 12, gap: 8, radius: 8, border: "border-weak"}, fields));
            }
            const needsSummary = decision === "changes" && !selected.has("summary");
            if (needsSummary) rows.push(text(tr("needsSummary")));
            const submit = () => {
                if (saved !== read() || !entry.revision.valid(view.token)) return;
                const job = {token: view.token};
                if (dispatch({kind: "submit", job, preview: view}) === "send") task.spawn(() => publish(job, view));
            };
            const label = single ? tr("publish") : tr("send", {decision: tr(decision), count: selected.size});
            footer.push(button("send", label, submit,
                access[decision] || needsSummary || (!selected.size && decision === "comment"), true));
        } else if (view.kind === "uncertain" && saved && saved === view.saved) {
            const op = saved.data.intent;
            rows.push(text(request.url), text(op.head), text(tr(op.decision || "comment"), true));
            if (op.summary) rows.push(text(saved.data.summary));
            for (const c of saved.data.items) if (op.ids.includes(c.id))
                rows.push(text(entry.drafts.location(c.placement)), text(c.body, true));
            footer.push(button("recover", tr("check"), () => {
                const job = {};
                if (read() === saved && dispatch({kind: "check", saved, job}) === "reconcile")
                    task.spawn(() => reconcile(job, saved));
            }));
        }
        for (const receipt of view.posted || []) {
            const count = receipt.ids.length + (receipt.summary ? 1 : 0);
            rows.push(text(tr("posted", {decision: tr(receipt.decision || "comment"), count}), true), text(receipt.url));
        }
        if (!busy()) footer.unshift(button("close", tr(view.kind === "preview" ? "cancel" : "close"), dismiss));
        return ui.col({key: "board-preview", grow: 1, minH: 0}, [
            ui.col({grow: 1, minH: 0, scrollY: true, px, py: 14, gap: 10}, rows),
            width < 410 ? ui.col({px, py: 10, gap: 6}, footer) : ui.row({px, py: 10, gap: 10, align: "center"}, footer),
        ]);
    }

    return {open, render, dismiss, busy};
}

module.exports = {attach};
