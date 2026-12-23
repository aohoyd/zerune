const ui = require("@opencode/ui");
const discussion = require("./ext_comments");
const cards = require("./discussion_cards");
const suspended = require("./forge_cache");
const unavailable = { kind: "unavailable" };

function start(owner, ticket, data, candidate) {
    if (owner.requestPending) return [{ kind: "checking", attempt: 0, owner, ticket, data, candidate }, "read"];
    return [{ kind: "starting", owner, ticket, data, candidate }, "read"];
}

function reading(state) {
    return state.kind === "starting" || state.kind === "loading" || state.kind === "checking" || state.kind === "waiting";
}

function step(state, event) {
    switch (event.kind) {
        case "preview":
            if (state.kind === "preview" && state.owner.key === event.owner.key && state.owner.doc === event.owner.doc) return [state];
            return [{ kind: "preview", owner: event.owner }];
        case "discovering":
            if (state.kind === "discovering" && state.sid === event.sid && state.label === event.label) return [state];
            return [{ kind: "discovering", sid: event.sid, label: event.label }];
        case "owner":
            if (!event.owner) return [unavailable];
            if (state.kind !== "preview" && state.owner?.key === event.owner.key && state.owner.doc === event.owner.doc) {
                if (state.kind === "hidden" && state.owner.requestPending && !event.owner.requestPending)
                    return [{ kind: "hidden", owner: event.owner }];
                return [state];
            }
            if (event.load) return start(event.owner, event.ticket);
            return [{ kind: "hidden", owner: event.owner }];
        case "toggle":
            if (state.owner && state.kind !== "hidden") return [{ kind: "hidden", owner: state.owner }];
            break;
        case "deliveries": {
            const pending = new Map(state.pending || []);
            for (const {sourceId, kind} of event.rows) {
                if (["staged", "uncertain", "busy"].includes(kind)) pending.set(sourceId, kind);
                else pending.delete(sourceId);
            }
            return [{ ...state, pending: [...pending].slice(-2048) }];
        }
        case "focus":
            if (state.kind === "hidden" || state.kind === "preview" ||
                (reading(state) && state.kind !== "loading" && !state.data)) return [state];
            // A pending CLI read may already hold the pre-focus identity. Retire
            // its ticket and keep records hidden until a new read identifies us.
            return start(state.owner, event.ticket, null, state.data || state.candidate);
        case "posted": break;
        case "select":
        case "refresh":
            // Automatic discovery may have finished while the diff was switching.
            if (reading(state) || (event.kind === "select" && state.kind === "visible")) return [state];
            break;
        case "pending":
            if (state.kind !== "checking" || event.ticket !== state.ticket) return [state];
            if (state.attempt === 7) return [state, "changed"];
            return [{ ...state, kind: "waiting", attempt: state.attempt + 1 }, "wait"];
        case "timeout":
            if (state.kind !== "waiting" || event.ticket !== state.ticket) return [state];
            return [{ ...state, kind: "checking" }, "retry"];
        case "checked":
            if (state.kind !== "checking" || event.ticket !== state.ticket) return [state];
            if (event.owner?.key !== state.owner.key) return [state, "changed"];
            return start(event.owner, state.ticket, state.data, state.candidate);
        case "started":
            if (state.kind !== "starting" || state.ticket !== event.ticket) return [state];
            return [{ ...state, kind: "loading" }];
        case "identified":
            if (state.kind !== "loading" || state.ticket !== event.ticket) return [state];
            return [{ kind: event.hit?.fresh ? "visible" : "loading", owner: state.owner,
                ticket: state.ticket, data: event.hit?.data }];
        case "disconnected":
            if (state.kind !== "starting" && state.kind !== "loading" && state.kind !== "visible") return [state];
            return [{ kind: "disconnected", owner: state.owner, data: state.data, message: event.message }];
        case "connected":
            if (state.kind !== "disconnected") return [state];
            return start(state.owner, event.ticket, state.data);
        case "result":
            if (!reading(state) || event.ticket !== state.ticket) return [state];
            return [{ data: state.data, ...event.result, owner: state.owner, ticket: state.ticket }];
        default: return [state];
    }
    return state.owner ? start(state.owner, event.ticket, state.data) : [state];
}

function attach(ctx, env, redraw) {
    const live = ctx.GetService("Contracts").Use("change-request.review");
    const system = ctx.GetService("System");
    const tr = (key, vars) => env.I18n.T("forge." + key, vars);
    let state = unavailable, version = 0;
    const cache = suspended.attach(ctx.GetService("App").Platform === "web");
    function posted(o, rows) {
        if (destination(o.sid, o.doc) !== o.key) return;
        if (rows) dispatch({kind: "deliveries", rows});
        if (state.kind === "hidden") {
            cache.select(o, "hidden", true);
            return redraw();
        }
        act("posted", o.sid, o.doc, o.key);
    }
    const post = require("./forge_post").attach(ctx, env, live, owner, destination, redraw, posted);
    const batch = require("./forge_batch").attach(ctx, env, live, owner, destination, redraw, posted, post);
    const scope = session => JSON.stringify([session.serverId, session.id]);
    function owner(sid, doc, info) {
        const session = env.Sessions.Routed(), request = info?.request;
        const base = doc.BranchBase();
        if (session?.id !== sid || !request || info.branch !== "refs/heads/" + request.headBranch ||
            !request.refs.includes(base) || !info.refs.includes(base)) return null;
        const revision = doc.BranchRefsRevision();
        const sessionKey = scope(session);
        const target = JSON.stringify([sessionKey, session.directory, info.root, info.repository,
            info.branch, base, request.url, request.source, request.target, request.baseBranch]);
        const key = revision + ":" + target;
        // A hot plugin may still be running against the pre-flag fixture host, where
        // the synthetic repository and checkout root are the same folder.
        const checkout = { root: info.root, repository: info.repository, branch: info.branch, refs: [base], fixture: info.fixture };
        return { sid, doc, key, sessionKey, target, revision, request, base, checkout, requestPending: info.requestPending,
            fixture: !!info.fixture || info.repository === info.root,
            serverId: session.serverId, directory: session.directory };
    }
    function current(sid, doc) {
        const o = state.owner, session = env.Sessions.Routed();
        return o && o.sid === sid && o.doc === doc && session?.id === sid &&
            session.serverId === o.serverId && session.directory === o.directory &&
            doc.Source() === "branch" && doc.BranchBase() === o.base && doc.BranchRefsRevision() === o.revision;
    }
    function dispatch(event) {
        const old = state;
        const [next, effect] = step(old, event);
        if (effect === "changed") throw new Error(tr("changed"));
        if (old === next) return;
        if (next.owner && old.owner?.key === next.owner.key && event.kind !== "deliveries") {
            if (event.kind === "identified" || event.result?.kind === "visible")
                next.pending = event.pending || event.result?.data?.pending || [];
            else next.pending = event.result?.pending || old.pending;
        }
        state = next;
        post.sync(next.owner, null, next.data);
        batch.sync(next.owner);
        if (effect === "wait") {
            task.delay(Math.min(0.1 * (1 << next.attempt), 1), () => {
                if (state === next && current(next.owner.sid, next.owner.doc)) dispatch({ kind: "timeout", ticket: next.ticket });
            });
            return;
        }
        if (effect === "retry") return read(next);
        version++;
        if (next.kind === "hidden") cache.select(next.owner, "hidden");
        if (effect === "read") cache.select(next.owner, "selected", event.kind === "refresh" || event.kind === "posted");
        if (event.kind === "result" && next.kind === "visible") {
            const previous = old.data || (old.candidate && cache.restore(next.owner, next.data.account, old.candidate)?.data);
            if (previous) suspended.disclosures(previous.records, next.data.records);
            cache.remember(next.owner, next.data);
        }
        if ((old.kind === "loading" || old.kind === "visible") &&
            old.ticket !== next.ticket && !old.owner.fixture) {
            const ticket = old.ticket;
            task.defer(() => live.Get()?.releaseOverlay?.(ticket));
        }
        if (effect === "read") {
            const retry = event.kind === "refresh" && old.kind === "failed";
            task.defer(() => read(next, retry, event.kind === "posted"));
        }
    }
    async function read(pending, retry = false, reconciled = false) {
        const { owner: o, ticket } = pending;
        if (state !== pending || !current(o.sid, o.doc)) return;
        let result;
        if (o.fixture && pending.kind !== "checking") {
            const data = o.request.overlay || { request: o.request, records: [], snapshot: null };
            const hit = cache.restore(o, data.account);
            if (hit?.fresh) {
                dispatch({ kind: "started", ticket });
                dispatch({ kind: "identified", ticket, hit, pending: hit.data.pending });
                return redraw();
            }
            if (hit) suspended.disclosures(hit.data.records, data.records);
            result = { kind: "visible", data: { ...data, fixture: true } };
        } else {
            try {
                // An unchanged checkout recheck doesn't bump BranchRefsRevision.
                if (pending.kind === "checking") {
                    const info = await o.doc.CheckoutAsync(true, undefined, retry);
                    if (state !== pending || !current(o.sid, o.doc)) return;
                    if (info?.requestPending) return dispatch({ kind: "pending", ticket });
                    return dispatch({ kind: "checked", ticket, owner: owner(o.sid, o.doc, info) });
                }
                const api = live.Get();
                if (!api) {
                    dispatch({ kind: "disconnected", message: tr("unavailable") });
                    return redraw();
                }
                const identify = !!(pending.data || pending.candidate?.account || cache.match(o)?.text);
                if (api.readOverlay?.(o.sid, o.request, ticket, identify, reconciled)) return dispatch({ kind: "started", ticket });
                result = { kind: "failed", message: tr("unavailable") };
            } catch (error) {
                if (state !== pending || !current(o.sid, o.doc)) return;
                result = { kind: "failed", message: String(error) };
            }
        }
        dispatch({ kind: "result", ticket, result });
        redraw();
    }
    live.Changed.Connect(() => {
        post.changed();
        batch.changed();
        if (!["loading", "visible", "disconnected"].includes(state.kind) || state.owner.fixture) return;
        const { owner: o, ticket } = state;
        if (!current(o.sid, o.doc)) return;
        const api = live.Get();
        if (!api || state.kind === "disconnected") {
            dispatch(api ? { kind: "connected", ticket: system.RandomId() } :
                { kind: "disconnected", message: tr("unavailable") });
            return redraw();
        }
        let result = api.overlayResult?.(ticket);
        if (state.kind === "visible") {
            if (result?.kind === "posted") act("refresh", o.sid, o.doc, o.key);
            return;
        }
        if (result?.kind === "loading") return;
        if (result?.kind === "accountChanged") {
            cache.remember(o);
            result = { kind: "failed", message: tr("unavailable"), data: null, pending: [] };
        } else if (result?.kind === "failed" && state.candidate) {
            result.data = cache.restore(o, result.account, state.candidate)?.data;
        }
        if (result?.kind === "identified") {
            if (result.posted) cache.select(o, "selected", true);
            const hit = cache.restore(o, result.account, state.data || state.candidate);
            if (hit) hit.data.pending = result.pending;
            if (!hit) cache.remember(o);
            const request = hit?.fresh ? hit.data.request : null;
            if (api.resumeOverlay?.(ticket, request)) {
                dispatch({ kind: "identified", ticket, hit, pending: result.pending });
                return redraw();
            }
            api.releaseOverlay?.(ticket);
            result = { kind: "failed", message: tr("unavailable"), data: hit?.data };
        }
        dispatch({ kind: "result", ticket, result: result || { kind: "failed", message: tr("unavailable") } });
        redraw();
    });
    function act(kind, sid, doc, key) {
        if (!current(sid, doc) || state.owner.key !== key) return;
        post.cancel(false);
        dispatch({ kind, ticket: system.RandomId() });
        redraw();
    }
    function reset() { dispatch({ kind: "owner", owner: null }); }
    env.Sessions.RoutedChanged.Connect(reset);
    ctx.Disposing.Connect(() => { reset(); cache.clear(); });
    function forget(sid) {
        if (state.owner?.sid === sid || state.sid === sid) reset();
        cache.forget(sid);
    }

    function visible(sid, doc) {
        return state.kind === "visible" && current(sid, doc) ? state.data : null;
    }
    function pendingLabel(sid, doc) {
        if (state.kind === "discovering" && state.sid === sid) return state.label;
        if (current(sid, doc)) {
            if (state.kind === "failed" || state.kind === "disconnected") return tr("unavailable");
            if (reading(state) || state.kind === "preview") {
                if (cache.match(state.owner)?.text) return state.owner.request.title;
                return env.I18n.T("request.loadingDiscussions");
            }
        }
    }
    function canPublish(data) {
        return !!(data?.fixture || (data?.request.head && data.request.base));
    }
    function rows(sid, doc, changed, local) {
        const data = current(sid, doc) && state.data;
        if (!destination(sid, doc) || (!data?.records && !local?.size)) return [];
        const request = state.owner.request;
        // A marker in the remote text is untrusted. Only a receipt for this
        // session and destination can identify a local copy of a root or reply.
        const receipts = new Map();
        for (const [id, delivery] of state.pending || []) {
            const source = local?.get(id);
            if (source) local.set(id, {...source, delivery});
        }
        for (const c of env.comments.ReviewList(sid, request.url)) {
            if (!c.sourceId) continue;
            const source = local?.get(c.sourceId);
            if (c.publication.kind !== "posted") {
                if (source && !source.delivery && ["submitting", "uncertain"].includes(c.publication.kind))
                    local.set(c.sourceId, {...source, delivery: "uncertain"});
                continue;
            }
            receipts.set(c.publication.url, c.sourceId);
            // Keep the receipt on this render only. A different request can
            // share the same checkout and cached local projections.
            if (source) local.set(c.sourceId, { ...source, delivery: null, receipt: c.publication });
        }
        post.sync(state.owner, local);
        if (!data?.records) return [];
        const anchors = new Map();
        const records = data.records.map((record, index) => {
            const id = "forge:" + request.url + ":" + (record.threadId || record.id);
            const replies = record.replies || [];
            const sourceIds = [record, ...replies].map(note => receipts.get(note.url)).filter(Boolean);
            const row = { ...record, index, id, version, forge: request.forge, account: data.account,
                replies, sourceIds, posted: receipts.has(record.url) };
            row.canReply = state.kind === "visible" && !!record.threadId && canPublish(data) &&
                (request.forge === "github" ?
                /^[1-9]\d*$/.test(record.threadId) && Number.isSafeInteger(Number(record.threadId)) :
                request.forge === "gitlab" && /^[a-f\d]{1,128}$/i.test(record.threadId));
            const p = row.placement;
            if (p.kind !== "general") {
                row.context = { status: "unavailable", reason: tr("unplaced") };
                const path = p.side === "old" ? p.oldPath : p.newPath;
                // Prefer the displayed destination of a rename, even for an old-side
                // thread. Retain the original paths for source checks and attachments.
                row.placement = { ...p, path: cards.filePath(p, changed) };
                if (p.kind === "inline" && path && typeof p.excerpt === "string") {
                    const input = { kind: "inline", path, side: p.side, startLine: p.startLine,
                        endLine: p.endLine, excerpt: p.excerpt, sourceVersion: p.sourceVersion };
                    const key = JSON.stringify(input);
                    if (!anchors.has(key)) anchors.set(key, { input, rows: [] });
                    anchors.get(key).rows.push(row);
                }
            }
            return row;
        });
        // A single native window can be 128 KiB. Bound both the response in flight
        // and retained source text, sharing a projection between matching threads.
        const pending = [...anchors.values()];
        let remaining = 1024 * 1024;
        for (let first = 0; first < pending.length; first += 16) {
            const batch = pending.slice(first, first + 16);
            const projections = env.comments.ReviewForgeProject?.(sid, batch.map(a => a.input), true) || [];
            projections.forEach((result, index) => {
                const length = result.context?.text?.length || 0;
                if (length > remaining) return;
                remaining -= length;
                for (const row of batch[index].rows) {
                    Object.assign(row, result);
                    if (row.projected) row.placement = { ...row.placement, path: row.projected.path };
                }
            });
        }
        return records;
    }

    function heading(c) {
        return (c.forge === "gitlab" ? "GitLab" : "GitHub") + " · " + c.author.label;
    }
    function body(c) {
        const text = discussion.discussionBody(c);
        if (c.projected || c.placement.kind !== "inline") return text;
        const location = discussion.location(c.placement, key => env.I18n.T("comments." + key));
        const reason = c.context?.status === "loading" ? tr("locating") : c.context?.reason || tr("unplaced");
        return [location, reason, c.placement.excerpt, text].filter(Boolean).join("\n");
    }
    function action(sid, doc, c, kind) {
        const data = current(sid, doc) && state.data;
        if (!data || c.version !== version) return;
        post.cancel();
        const request = state.owner.request;
        if (kind === "replies" || kind === "original") {
            const record = data.records[c.index];
            if (!record) return;
            const current = record.disclosure || {};
            record.disclosure = {...current, [kind]: cards.step(current[kind], kind)};
            cache.remember(state.owner, data, "selected", cache.match(state.owner)?.time ?? 0);
            redraw();
            return;
        }
        if (kind === "attach" || kind === "collect") discussion.attachDiscussion(ctx, sid, request, data, c, kind);
        if (kind === "open") system.OpenExternal(c.url || request.url);
        if (kind === "reply" && c.canReply) publish(sid, doc, "forge-reply-" + system.RandomId(), c.threadId);
    }

    // Keep the verified checkout destination across the menu, even when
    // discussions are hidden or a read finishes while the menu is open.
    function destination(sid, doc) {
        return current(sid, doc) && state.kind !== "preview" ? state.owner.key : null;
    }
    function postLabel(sid, doc) {
        return destination(sid, doc) && tr(state.owner.request.forge === "gitlab" ? "postMR" : "postPR");
    }
    function control(sid, doc, c) {
        if (!c.forge && destination(sid, doc)) return post.control(state.owner, c);
    }

    function saved(sid, doc, c) {
        if (!destination(sid, doc)) return;
        if (c.receipt) return system.OpenExternal(c.receipt.url);
        if (c.delivery) return;
        if (c.file || c.author.kind === "user")
            return post.begin(state.owner, state.data, c.id, c.file ? c.comment : c.body);
        publish(sid, doc, c.id);
    }

    function publish(sid, doc, id, threadId) {
        post.cancel();
        const selected = state;
        const data = visible(sid, doc);
        const key = destination(sid, doc);
        const local = !canPublish(data);
        if (!key || (local && (!id || threadId))) return;
        const { owner: o, ticket } = selected;
        const comments = env.comments;
        const reference = comments.ReviewLocalContext(sid)?.reference;
        const fresh = () => (local || state === selected) && destination(sid, doc) === key &&
            comments.ReviewLocalContext(sid)?.reference === reference;
        const toast = ctx.GetService("Toast");
        const label = postLabel(sid, doc);
        task.spawn(async () => {
            try {
                if (!fresh()) return;
                let sourceId = id;
                if (threadId && !o.fixture) {
                    // Reuse an interrupted reply's marker unless the reviewer explicitly starts another.
                    const drafts = comments.ReviewList(sid, o.request.url).filter(c =>
                        c.placement.kind === "reply" && c.placement.threadId === threadId &&
                        c.publication.kind !== "posted");
                    if (drafts.length) sourceId = await ctx.GetService("Dialog").SelectAsync({
                        title: tr("reply"), body: o.request.url,
                        options: [...drafts.map(c => ({ value: c.sourceId, group: tr("retry"),
                            label: c.body.slice(0, 100).replace(/\s+/g, " ") })),
                            { value: id, label: tr("newReply") }],
                    });
                    if (!sourceId || !fresh()) return;
                }
                if (!sourceId) {
                    // The native diff owns its draft menus. This picker also reaches file
                    // comments, general findings and interrupted posts after a restart.
                    const rows = new Map();
                    for (const draft of comments.ReviewLocalDrafts(sid))
                        rows.set(draft.id, { body: draft.comment, placement: { path: draft.file } });
                    for (const local of comments.ReviewLocalList(sid)) rows.set(local.id, local);
                    for (const record of comments.ReviewList(sid, o.request.url)) {
                        if (!record.sourceId) continue;
                        if (record.sourceId.startsWith("forge-new-") || record.placement.kind === "reply" || rows.has(record.sourceId))
                            rows.set(record.sourceId, record);
                    }
                    const options = [];
                    for (const [value, row] of rows) {
                        const p = row.placement;
                        const who = row.author?.label || env.I18n.T("comments.you");
                        const group = !row.sourceId ? who :
                            tr(row.publication.kind === "posted" ? "posted" : "retry");
                        const path = p.path || (p.side === "old" ? p.oldPath : p.newPath);
                        const location = p.kind === "reply" ? tr("reply") + " · " :
                            path ? path + (p.startLine ? ":" + p.startLine : "") + " · " : "";
                        options.push({ value, group, label: location + row.body.slice(0, 100).replace(/\s+/g, " ") });
                    }
                    sourceId = await ctx.GetService("Dialog").SelectAsync({
                        title: label, body: o.request.url,
                        options: [{ value: "forge-new-" + system.RandomId(), label: tr("new") }, ...options],
                    });
                    threadId = rows.get(sourceId)?.placement.threadId;
                    if (sourceId && !threadId && !sourceId.startsWith("forge-new-") && fresh()) {
                        const local = comments.ReviewLocalList(sid, sourceId)[0] || comments.ReviewLocalDrafts(sid, sourceId)[0];
                        if (!local) return;
                        const record = rows.get(sourceId);
                        if (record?.publication?.kind === "posted") return system.OpenExternal(record.publication.url);
                        if (local.file || local.author.kind === "user") {
                            if (env.threads.focusThread(sid, sourceId, doc)) saved(sid, doc, local);
                            return;
                        }
                    }
                }
                if (!sourceId || !fresh()) return;
                if (!o.fixture) {
                    const checkout = await doc.CheckoutAsync(true);
                    if (!fresh() || checkout?.requestPending || owner(sid, doc, checkout)?.key !== o.key) throw new Error(tr("changed"));
                }
                const origin = { reference, sourceId, branchBase: o.base, revision: o.revision };
                let parent = null;
                if (threadId) {
                    origin.threadId = threadId;
                    const root = data.records.find(record => record.threadId === threadId);
                    if (root) parent = root.author.label + " · " + root.body.replace(/\s+/g, " ").slice(0, 120);
                }
                const api = live.Get();
                const started = o.fixture ?
                    api?.previewOverlay?.(sid, origin, data?.request || o.request, data?.snapshot || { files: [] }, parent) :
                    local ? api?.publishLocal?.(sid, origin, o.request) :
                    api?.publishOverlay?.(sid, ticket, origin, parent);
                if (!started) toast.Error(label, tr("unavailable"));
            } catch (error) {
                toast.Error(label, String(error.message || error));
            }
        });
    }

    function decorate(sid, doc, base) {
        const session = env.Sessions.Routed();
        if (session?.id !== sid) return base;
        const sessionKey = scope(session);
        const saved = cache.get(sessionKey);
        const pending = base?.discovery === "loading" || base?.discovery === "failed";
        if (saved && pending && saved.base === doc.BranchBase()) {
            if (!current(sid, doc) && saved.info && saved.revision === doc.BranchRefsRevision()) {
                const restored = owner(sid, doc, JSON.parse(saved.info));
                if (restored?.target === saved.target) {
                    if (saved.kind === "hidden") dispatch({ kind: "owner", owner: restored });
                    else dispatch({ kind: "preview", owner: restored });
                }
            }
            if (!current(sid, doc)) {
                if (saved.kind === "hidden") return base;
                dispatch({ kind: "discovering", sid, label: base.discovery === "failed" ?
                    tr("unavailable") : env.I18n.T("request.loadingDiscussions") });
                return base;
            }
        } else {
            const o = base?.info && base.selectedRef === doc.BranchBase() ? owner(sid, doc, base.info) : null;
            if (saved && base?.info && !base.info.requestPending &&
                (saved.target !== o?.target || saved.revision !== o.revision)) cache.remove(sessionKey);
            // A matching checkout opens discussions by default. Only an explicit
            // hide for this session and destination overrides discovery.
            const hidden = saved?.kind === "hidden" && saved.target === o?.target;
            const load = o && !hidden &&
                (state.kind === "preview" || o.key !== state.owner?.key || o.doc !== state.owner.doc);
            dispatch({ kind: "owner", owner: o, load, ticket: load ? system.RandomId() : null });
        }
        const o = state.owner;
        if (!o) return base;
        const request = o.request;
        const gitlab = request.forge === "gitlab";
        const number = (gitlab ? "!" : "#") + request.number;
        const id = (gitlab ? "MR " : "PR ") + number;
        const selected = state.kind !== "hidden";
        const label = tr(selected ? "hide" : "show", { id });
        // packages/desktop/plugins/review/panel.js keeps the picker and totals inline.
        // On a narrow sidebar the base and request replace the static Git title.
        function button() {
            const ink = selected ? "status-success" : "text-muted";
            const badge = ui.row({
                key: "review-forge-toggle", h: 24, px: 4, gap: 2, align: "center", radius: 4, shrink: false,
                fill: selected ? "badge-success-bg" : undefined,
                role: "button", focusable: true, selected, label, help: label + "\n" + request.title,
                hover: "surface-hover", press: "surface-press", onPress: () => act("toggle", sid, doc, o.key),
            }, [
                ui.icon("project-pull-request", { size: 11, color: ink }),
                ui.text(number, { size: 11, weight: 490, lineHeight: 15, color: ink, noWrap: true }),
            ]);
            return ui.row({ align: "center", shrink: true, minW: 0 }, [base.button(), badge]);
        }
        return { ...base, button, version: base.version + ":" + version, omitTitle: !!base.spacing,
            status: selected ? status(o, id, base) : null,
            review: destination(sid, doc) ? threads => (threads?.reviewable || state.pending?.length > 0) &&
                batch.button(o, state.data) : null };
    }
    function status(o, id, base) {
        const failed = state.kind === "failed" || state.kind === "disconnected" || base.discovery === "failed";
        const loading = reading(state) || state.kind === "preview";
        const key = failed ? "failed" : !state.data ? "loading" : state.data.records.length ? "visible" : "empty";
        const caption = key === "loading" && cache.match(o)?.text ? id : tr(key, { id });
        const items = [ui.text(caption, {
            size: 12, color: failed ? "status-danger" : "text-muted", shrink: true, minW: 0, fadeOut: true,
            help: failed ? state.message : undefined,
        })];
        const selected = state;
        const post = canPublish(visible(o.sid, o.doc)) && postLabel(o.sid, o.doc);
        if (post) {
            items.push(ui.row({ key: "review-forge-post", role: "button", label: post, focusable: true,
                h: 24, px: 6, radius: 4, align: "center", hover: "surface-hover", press: "surface-press",
                onPress: () => { if (state === selected) publish(o.sid, o.doc); },
            }, [ui.text(post, { size: 12, color: "text-base" })]));
        }
        if (!loading) {
            const label = failed ? env.I18n.T("common.retry") : tr("refresh");
            items.push(ui.iconButton({ key: "review-forge-refresh", icon: "refresh", label, help: label,
                size: "small", variant: "ghost-muted",
                onPress: () => act("refresh", o.sid, o.doc, o.key),
            }));
        }
        return ui.row({ key: "review-forge-status", role: "status", align: "center", px: 12, h: 28, gap: 6 }, items);
    }
    return {
        decorate, reset, forget, pendingLabel,
        review(sid, doc, threads) {
            if (state.owner && destination(sid, doc) && (threads?.reviewable || state.pending?.length))
                batch.review(state.owner, state.data);
        },
        focus(sid) {
            post.cancel();
            if (!current(sid, state.owner?.doc)) return;
            const before = state;
            dispatch({ kind: "focus", ticket: system.RandomId() });
            if (state !== before) redraw();
        },
        select(sid, doc, info) { act("select", sid, doc, owner(sid, doc, info)?.key); },
        refresh(sid, doc) { act("refresh", sid, doc, state.owner?.key); },
        visible, rows, heading, body, action, publish, postLabel, destination, post, saved, control, batch,
    };
}
module.exports = { attach };
