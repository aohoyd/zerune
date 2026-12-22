// The request page owns private comments. Only a rendering projection crosses
// into packages/desktop/plugins/review/panel.js. Chat keeps its own storage and actions.
const provider = require("./provider");
const post = require("./post");

async function account(reader, directory, request) {
    const target = post.target(request.url);
    const user = JSON.parse(await provider.run(reader, directory, target.cli,
        ["api", "--hostname", target.host, "user"]));
    const login = user.login || user.username;
    if (!Number.isSafeInteger(user.id) || user.id < 1 || typeof login !== "string" || !login)
        throw new Error("Missing provider account");
    return {host: target.host, id: String(user.id), login};
}

function collection(raw, account, request) {
    const data = raw ? JSON.parse(raw) : {version: 1, revision: "", items: [], summary: ""};
    if (data.version !== 1 || !Array.isArray(data.items) || typeof data.summary !== "string")
        throw new Error("Unknown draft format");
    const unplaced = new Set(data.items.filter(item => item.placement.kind === "inline" &&
        (!sameRevision(item, request) || !supported(item.placement, request))));
    return {raw, account, data, unplaced};
}

function step(state, event) {
    switch (event.kind) {
        case "load":
            if (state.kind !== "saving") return [{kind: "loading", job: event.job}, "load"];
            break;
        case "save":
            if (state.kind === "ready" && state.saved === event.previous)
                return [{kind: "saving", saved: state.saved, job: event.job}, "save"];
            break;
        case "loaded":
        case "conflict":
        case "saved":
            if (event.job === state.job)
                return [{kind: "ready", saved: event.saved}, event.kind === "saved" ? "notify" : "refresh"];
            break;
        case "failed":
            if (event.job === state.job) return [
                state.kind === "saving" ? {kind: "ready", saved: state.saved} : {kind: "failed"},
                "refresh",
            ];
            break;
        case "unauthorized":
            if (event.saved === state.saved && event.job === state.job) return [{kind: "failed"}, "refresh"];
            break;
    }
    return [state];
}

function snapshot(r) {
    return {url: r.url, base: r.base, head: r.head};
}

function supported(p, request) {
    const file = request.inventory.find(f => f.path === p.newPath);
    return require("./discussions").inHunk(file, p);
}

function sameRevision(item, request) {
    return item.snapshot.head === request.head && item.snapshot.base === request.base;
}

function sameOwner(a, b) {
    return a?.id === b.id && a.login === b.login;
}

function editorStep(state, event) {
    if (event.kind === "submit" && state.kind === "editing")
        return {kind: "saving", previous: state.previous, body: event.body};
    if (event.kind === "failed" && state.kind === "saving")
        return {...state, kind: "recovering", hint: event.hint};
    if (event.kind === "verified" && state.kind === "recovering") {
        const {latest, item, summary} = event;
        const {previous, body, hint} = state;
        // Never retry an edit on top of another user's text or a discarded item.
        const same = sameOwner(latest?.account, previous.account) && !latest.data.intent &&
            (!item || JSON.stringify(latest.data.items.find(c => c.id === item.id)) === JSON.stringify(item)) &&
            (!summary || latest.data.summary === previous.data.summary);
        return same ? {kind: "editing", previous: latest, body, hint} : {kind: "copy", body, hint};
    }
    return state;
}

// A reply keeps a thread ID as its only publication target, even when it
// shares an inline card location with its parent.
function records(saved, remote, tr) {
    const parents = new Map(remote.filter(c => c.threadId).map(c => [c.threadId, c]));
    return saved.data.items.map(item => {
        const p = item.placement, reply = p.kind === "reply";
        const parent = reply && parents.get(p.threadId);
        const author = {kind: "user", label: reply ? tr("replyDraft", {name: parent?.author.label || p.threadId}) : tr("private")};
        const row = {id: item.id, body: item.body, author, draft: true, snapshot: item.snapshot,
            placement: reply ? parent?.placement || {kind: "general"} : p};
        if (parent) row.projected = parent.projected;
        else if (saved.unplaced.has(item)) row.needsLocation = true;
        else if (p.kind === "inline")
            row.projected = {path: p.newPath, side: p.side, startLine: p.startLine, endLine: p.endLine};
        return row;
    });
}

async function range(entry, event, tr) {
    const {path, side, first, last} = event;
    const r = entry.state.request, file = r.inventory.find(f => f.path === path);
    if (!file || file.reason || !["new", "old"].includes(side) || !Number.isInteger(first) ||
        !Number.isInteger(last) || first < 1 || last < first || last - first >= 128)
        throw new Error(tr("range"));
    const p = {kind: "inline", oldPath: file.oldPath, newPath: file.newPath, side, startLine: first, endLine: last};
    require("./discussions").excerpts(r, [{placement: p, snapshot: r}], new Map([[path, file]]),
        post.target(r.url).cli === "glab");
    // Expanded unchanged lines may lie outside a published hunk. Never use
    // working-copy text for these selections, or the GitHub target tip for old.
    if (p.excerpt == null) {
        const source = side === "old" ? await post.oldSource(entry.reader, entry.directory, r) : r.head;
        const text = await post.published(entry.reader, entry.directory, r,
            {side, path: side === "old" ? file.oldPath : file.newPath}, source);
        const lines = text?.replace(/\r\n/g, "\n").split("\n");
        if (!lines || lines.length < last) throw new Error(tr("range"));
        p.excerpt = lines.slice(first - 1, last).join("\n");
        p.sourceVersion = "git:" + source;
    } else if (side === "new") p.sourceVersion = "git:" + r.head;
    if (p.excerpt.length > 16384 || /[\0\ufffd]/.test(p.excerpt)) throw new Error(tr("range"));
    return p;
}

function attach(ctx, entry, current, refresh, changed) {
    const comments = ctx.GetService("Comments"), dialog = ctx.GetService("Dialog"),
        system = ctx.GetService("System"), toast = ctx.GetService("Toast"), i18n = ctx.GetService("I18n");
    const tr = (key, vars) => i18n.T("drafts." + key, vars);
    const request = entry.state.request;
    const [repo, number] = provider.address(request.url);
    const url = "https://" + repo.host + "/" + (repo.host === "github.com" ?
        repo.path.toLowerCase() + "/pull/" : repo.path + "/-/merge_requests/") + number;
    let state = {kind: "idle"};
    const active = () => current() && entry.state.request === request;
    const read = () => active() && state.kind === "ready" ? state.saved : null;
    const remote = () => entry.state.discussions.records || [];

    function dispatch(event) {
        if (!active()) return;
        const [next, effect] = step(state, event);
        if (state === next) return;
        state = next;
        if (effect === "notify") changed.Set({url, revision: state.saved.data.revision});
        refresh();
        return effect;
    }
    function load(notice) {
        if (notice && (notice.url !== url || notice.revision === state.saved?.data.revision)) return;
        const job = {};
        if (dispatch({kind: "load", job}) !== "load") return;
        task.spawn(async () => {
            try {
                const owner = await account(entry.reader, entry.directory, request);
                if (!active() || state.job !== job) return;
                const raw = await comments.ReviewDraftsAsync(url, owner.id);
                dispatch({kind: "loaded", job, saved: collection(raw, owner, request)});
            } catch (_) {
                dispatch({kind: "failed", job});
            }
        });
    }

    async function verifyOwner(saved, job) {
        const valid = () => active() && saved === state.saved && job === state.job;
        if (!valid()) throw new Error(tr("conflict"));
        let owner;
        try {
            owner = await account(entry.reader, entry.directory, request);
        } catch (_) {
            dispatch({kind: "unauthorized", saved, job});
            throw new Error(tr("unavailable"));
        }
        if (!valid()) throw new Error(tr("conflict"));
        if (!sameOwner(owner, saved.account)) {
            dispatch({kind: "unauthorized", saved, job});
            throw new Error(tr("account"));
        }
    }

    // All changes, including publication intents and receipts, replace the
    // exact revision read by the caller. A stale window cannot reinsert a draft.
    async function commit(previous, data) {
        const job = {};
        if (dispatch({kind: "save", previous, job}) !== "save") throw new Error(tr("conflict"));
        try {
            await verifyOwner(previous, job);
            if (!active() || state.job !== job) throw new Error(tr("conflict"));
            const owner = previous.account;
            const raw = JSON.stringify({...data, revision: system.RandomId()});
            const result = await comments.ReviewDraftsAsync(url, owner.id, previous.raw, raw);
            if (result !== "saved") {
                dispatch({kind: "conflict", job, saved: collection(result, owner, request)});
                throw new Error(tr("conflict"));
            }
            const saved = collection(raw, owner, request);
            dispatch({kind: "saved", job, saved});
            return saved;
        } catch (error) {
            dispatch({kind: "failed", job});
            throw error;
        }
    }

    async function reanchor(next) {
        const saved = read();
        if (!saved) {
            if (state.kind === "failed") return;
            throw new Error(tr("conflict"));
        }
        if (saved.data.intent || entry.submit.busy()) return;
        const ranges = saved.data.items.filter(c => c.placement.kind === "inline" &&
            sameRevision(c, request) && !sameRevision(c, next));
        if (!ranges.length) return;
        const anchored = await post.reanchor(entry.reader, entry.directory, next, ranges.map(c => c.placement));
        if (saved !== read()) throw new Error(tr("conflict"));
        if (!anchored.size) return;
        const items = saved.data.items.map(c => {
            const placement = anchored.get(c.placement);
            return placement ? {...c, placement, snapshot: snapshot(next)} : c;
        });
        await commit(saved, {...saved.data, items});
    }

    async function edit(saved, item, placement, title, hint) {
        await verifyOwner(saved);
        const summary = !placement;
        let editor = {kind: "editing", previous: saved, body: summary ? saved.data.summary : item?.body || "", hint};
        const id = item?.id || "draft-" + system.RandomId();
        while (active()) {
            if (editor.kind === "recovering") {
                // A failed login clears the public draft projection. Keep the
                // unsaved text here until the original account can see it again.
                const latest = read();
                try {
                    if (sameOwner(latest?.account, saved.account)) await verifyOwner(latest);
                    else if (!sameOwner(await account(entry.reader, entry.directory, request), saved.account))
                        throw new Error(tr("account"));
                } catch (_) {
                    if (!active() || !await dialog.ConfirmAsync({title: tr("failed"), body: tr("verify"),
                        confirmLabel: i18n.T("detail.retry"), cancelLabel: tr("discardText")})) return;
                    continue;
                }
                if (!active()) return;
                editor = editorStep(editor, {kind: "verified", latest: latest === read() ? latest : null, item, summary});
                if (editor.kind === "copy") {
                    await dialog.PromptAsync({multiline: true, title: tr("failed"),
                        body: editor.hint + "\n" + tr("copy"), initial: editor.body, confirmLabel: tr("close")});
                    return;
                }
            }
            const body = await dialog.PromptAsync({multiline: true, title, body: editor.hint,
                initial: editor.body, confirmLabel: tr("save")});
            if (body == null || !active()) return;
            editor = editorStep(editor, {kind: "submit", body});
            const {previous} = editor;
            try {
                if (!summary && !body.trim()) throw new Error(tr("empty"));
                if (body.length > 65536) throw new Error(tr("long"));
                const data = {...previous.data};
                if (summary) {
                    data.summary = body;
                    data.summarySnapshot = body ? snapshot(request) : null;
                } else if (item) {
                    data.items = data.items.map(c => c.id === id ? {...c, body} : c);
                } else {
                    if (data.items.length >= 256) throw new Error(tr("limit"));
                    const original = snapshot(request);
                    data.items = data.items.concat([{id, placement, body, original, snapshot: original}]);
                }
                await commit(previous, data);
                return;
            } catch (error) {
                if (!active()) return;
                editor = editorStep(editor, {kind: "failed",
                    hint: tr("failed") + "\n" + String(error.message || error)});
            }
        }
    }

    async function action(event) {
        const saved = read();
        if (!saved) throw new Error(tr("unavailable"));
        const {items} = saved.data;
        if (entry.submit.busy()) return;
        if (event.kind === "review" || saved.data.intent) return entry.submit.open();
        switch (event.kind) {
            case "actions": {
                const item = items.find(c => c.id === event.id);
                if (!item) return;
                await verify(saved);
                const hint = saved.unplaced.has(item) ? tr("relocateHint") + "\n" + item.placement.excerpt + "\n\n" : "";
                const choice = await dialog.SelectAsync({title: tr("private"), body: hint + item.body, options: [
                    ...(hint ? [] : [{value: "post", label: i18n.T("submit.postNow")}]),
                    {value: "edit", label: tr("edit")}, {value: "discard", label: tr("discard")},
                ]});
                if (saved !== read()) return;
                if (choice === "post") return entry.submit.open(item.id);
                if (choice === "edit") return edit(saved, item, item.placement, tr("edit"), location(item.placement));
                if (choice === "discard") {
                    await verifyOwner(saved);
                    if (await dialog.ConfirmAsync({
                        title: tr("confirm"), body: item.body, confirmLabel: tr("discard"), destructive: true,
                    })) await commit(saved, {...saved.data, items: items.filter(c => c !== item)});
                }
                return;
            }
            case "reply": {
                const parent = remote().find(c => c.id === event.id);
                if (!parent?.threadId) throw new Error(tr("missing"));
                return edit(saved, null, {kind: "reply", threadId: parent.threadId},
                    tr("reply", {name: parent.author.label}), parent.body.slice(0, 200));
            }
            case "inline": {
                const p = await range(entry, event, tr);
                const canPost = supported(p, request);
                const moved = canPost ? [...saved.unplaced] : [];
                if (moved.length && read() === saved) {
                    await verify(saved);
                    const choice = await dialog.SelectAsync({title: location(p), body: p.excerpt, options: [
                        {value: "add", label: tr("add")},
                        ...moved.map(c => ({value: c.id, label: tr("move", {body: c.body.slice(0, 80)}),
                            description: location(c.placement)})),
                    ]});
                    if (!choice || read() !== saved) return;
                    if (choice !== "add") {
                        const item = moved.find(c => c.id === choice);
                        await verifyOwner(saved);
                        if (!item || !await dialog.ConfirmAsync({title: tr("confirmMove"),
                            body: item.body + "\n\n" + location(p) + "\n" + p.excerpt, confirmLabel: tr("place")})) return;
                        const replacement = {...item, placement: p, snapshot: snapshot(request)};
                        return commit(saved, {...saved.data, items: items.map(c => c === item ? replacement : c)});
                    }
                }
                if (read() === saved) return edit(saved, null, p, tr("add"),
                    canPost ? location(p) : location(p) + "\n" + tr("outsideHunk"));
                break;
            }
            case "general": return edit(saved, null, {kind: "general"}, tr("add"), tr("private"));
            case "summary": return edit(saved, null, null, tr("summary"), tr("private"));
        }
    }
    function location(p) {
        if (p.kind === "reply") return tr("reply", {name: remote().find(c => c.threadId === p.threadId)?.author.label || p.threadId});
        if (p.kind === "general") return i18n.T("detail.general");
        const lines = p.startLine === p.endLine ? p.startLine : p.startLine + "–" + p.endLine;
        return (p.side === "old" ? p.oldPath : p.newPath) + ":" + lines + " · " + i18n.T("detail." + p.side);
    }
    function act(event, resume) {
        if (entry.revision.view().kind === "updating") return;
        task.spawn(async () => {
            try {
                await action(event);
                if (resume && active()) resume();
            } catch (error) {
                if (active()) toast.Error(tr("private"), String(error.message || error));
            }
        });
    }
    async function verify(saved) {
        await verifyOwner(saved);
        if (saved !== read()) throw new Error(tr("conflict"));
        const raw = await comments.ReviewDraftsAsync(url, saved.account.id);
        if (saved !== read() || raw !== saved.raw) {
            if (active()) load();
            throw new Error(tr("conflict"));
        }
    }
    return {
        load, read, commit, act, reanchor, location, verify,
        view() {
            const saved = read();
            return {kind: state.kind, revision: saved?.data.revision,
                claimed: !!saved?.data.intent,
                records: saved ? records(saved, remote(), tr) : []};
        },
    };
}

module.exports = {attach, range, account};
