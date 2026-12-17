const ui = require("@opencode/ui");
const discussion = require("./ext_comments");
const cards = require("./discussion_cards");
const unavailable = { kind: "unavailable" };

function step(state, event) {
    switch (event.kind) {
        case "owner":
            if (!event.owner) return [unavailable];
            if (state.owner?.key === event.owner.key && state.owner.doc === event.owner.doc) return [state];
            if (event.restore) return [{ kind: "loading", owner: event.owner, ticket: event.ticket }, "read"];
            return [{ kind: "hidden", owner: event.owner }];
        case "toggle":
            if (state.owner && state.kind !== "hidden") return [{ kind: "hidden", owner: state.owner }];
            break;
        case "select":
        case "refresh":
            if (state.kind === "loading") return [state];
            break;
        case "result":
            if (state.kind !== "loading" || event.ticket !== state.ticket) return [state];
            return [{ ...event.result, owner: state.owner, ticket: state.ticket }];
        default: return [state];
    }
    return state.owner ? [{ kind: "loading", owner: state.owner, ticket: event.ticket }, "read"] : [state];
}

function attach(ctx, env, redraw) {
    const live = ctx.GetService("Contracts").Use("change-request.review");
    const system = ctx.GetService("System");
    const tr = (key, vars) => env.I18n.T("forge." + key, vars);
    let state = unavailable, version = 0;
    // Keep only opt-ins across routing and checkout reloads. Discussion data stays with the routed document.
    const enabled = new Map();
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
        return { sid, doc, key, sessionKey, target, revision, request, base, fixture: !!info.fixture || info.repository === info.root,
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
        if (old === next) return;
        state = next;
        version++;
        if (next.kind === "hidden") enabled.delete(next.owner.sessionKey);
        if (effect === "read") {
            const { sessionKey, base, target } = next.owner;
            enabled.delete(sessionKey);
            if (target.length <= 16384) {
                if (enabled.size >= 8) enabled.delete(enabled.keys().next().value);
                enabled.set(sessionKey, { target, base });
            }
        }
        if ((old.kind === "loading" || old.kind === "visible") && event.kind !== "result" && !old.owner.fixture) {
            task.defer(() => live.Get()?.releaseOverlay?.(old.ticket));
        }
        if (effect === "read") task.defer(() => read(next));
    }
    function read(pending) {
        const { owner: o, ticket } = pending;
        if (state !== pending || !current(o.sid, o.doc)) return;
        let result;
        if (o.fixture) {
            const data = o.request.overlay || { request: o.request, records: [], snapshot: null };
            result = { kind: "visible", data: { ...data, fixture: true } };
        } else {
            try {
                if (live.Get()?.readOverlay?.(o.sid, o.request, ticket)) return;
                result = { kind: "failed", message: tr("unavailable") };
            } catch (error) {
                result = { kind: "failed", message: String(error) };
            }
        }
        dispatch({ kind: "result", ticket, result });
        redraw();
    }
    live.Changed.Connect(() => {
        if ((state.kind !== "loading" && state.kind !== "visible") || state.owner.fixture) return;
        const { owner: o, ticket } = state;
        if (!current(o.sid, o.doc)) return;
        const result = live.Get()?.overlayResult?.(ticket);
        if (state.kind === "visible") {
            if (result?.kind === "posted") act("refresh", o.sid, o.doc, o.key);
            return;
        }
        if (result?.kind === "loading") return;
        dispatch({ kind: "result", ticket, result: result || { kind: "failed", message: tr("unavailable") } });
        redraw();
    });
    function act(kind, sid, doc, key) {
        if (!current(sid, doc) || state.owner.key !== key) return;
        dispatch({ kind, ticket: system.RandomId() });
        redraw();
    }
    function reset() { dispatch({ kind: "owner", owner: null }); }
    env.Sessions.RoutedChanged.Connect(reset);
    ctx.Disposing.Connect(reset);

    function visible(sid, doc) {
        return state.kind === "visible" && current(sid, doc) ? state.data : null;
    }
    function canPublish(data) {
        return !!(data?.fixture || (data?.request.head && data.request.base));
    }
    function rows(sid, doc, changed) {
        const data = visible(sid, doc);
        if (!data?.records.length) return [];
        const request = state.owner.request;
        // A marker in the remote text is untrusted. Only a receipt for this
        // session and destination can identify a local copy of a root or reply.
        const receipts = new Map();
        for (const c of env.comments.ReviewList(sid, request.url)) {
            if (c.sourceId && c.publication.kind === "posted") receipts.set(c.publication.url, c.sourceId);
        }
        const anchors = new Map();
        const records = data.records.map((record, index) => {
            const id = "forge:" + request.url + ":" + (record.threadId || record.id);
            const replies = record.replies || [];
            const sourceIds = [record, ...replies].map(note => receipts.get(note.url)).filter(Boolean);
            const row = { ...record, index, id, version, forge: request.forge, replies, sourceIds };
            row.canReply = !!record.threadId && canPublish(data) &&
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
        const data = visible(sid, doc);
        if (!data || c.version !== version) return;
        const request = state.owner.request;
        if (kind === "replies" || kind === "original") {
            const record = data.records[c.index];
            if (!record) return;
            const current = record.disclosure || {};
            record.disclosure = {...current, [kind]: cards.step(current[kind], kind)};
            redraw();
            return;
        }
        if (kind === "attach") discussion.attachDiscussion(ctx, sid, request, data, c);
        if (kind === "open") system.OpenExternal(c.url || request.url);
        if (kind === "reply" && c.canReply) publish(sid, doc, "forge-reply-" + system.RandomId(), c.threadId);
    }

    function postLabel(sid, doc) {
        if (!canPublish(visible(sid, doc))) return null;
        return tr(state.owner.request.forge === "gitlab" ? "postMR" : "postPR");
    }

    function publish(sid, doc, id, threadId) {
        const selected = state;
        const data = visible(sid, doc);
        if (!canPublish(data)) return;
        const { owner: o, ticket } = selected;
        const comments = env.comments;
        const reference = comments.ReviewLocalContext(sid)?.reference;
        const fresh = () => state === selected && current(sid, doc) &&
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
                    for (const saved of comments.ReviewList(sid, o.request.url)) {
                        if (!saved.sourceId) continue;
                        if (saved.sourceId.startsWith("forge-new-") || saved.placement.kind === "reply" || rows.has(saved.sourceId))
                            rows.set(saved.sourceId, saved);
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
                }
                if (!sourceId || !fresh()) return;
                if (!o.fixture) {
                    const checkout = await doc.CheckoutAsync(true);
                    if (!fresh() || owner(sid, doc, checkout)?.key !== o.key) throw new Error(tr("changed"));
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
                    api?.previewOverlay?.(sid, origin, data.request, data.snapshot || { files: [] }, parent) :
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
        const saved = enabled.get(sessionKey);
        if (saved && base?.info && saved.base !== base.selectedRef) enabled.delete(sessionKey);
        const o = base?.info && base.selectedRef === doc.BranchBase() ? owner(sid, doc, base.info) : null;
        const restore = o && o.target === enabled.get(sessionKey)?.target &&
            (o.key !== state.owner?.key || o.doc !== state.owner.doc);
        dispatch({ kind: "owner", owner: o, restore, ticket: restore ? system.RandomId() : null });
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
            status: selected ? status(o, id) : null };
    }
    function status(o, id) {
        const failed = state.kind === "failed";
        const loading = state.kind === "loading";
        const key = failed ? "failed" : loading ? "loading" : state.data.records.length ? "visible" : "empty";
        const items = [ui.text(tr(key, { id }), {
            size: 12, color: failed ? "status-danger" : "text-muted", shrink: true, minW: 0, fadeOut: true,
            help: failed ? state.message : undefined,
        })];
        const post = postLabel(o.sid, o.doc);
        if (post) {
            items.push(ui.row({ key: "review-forge-post", role: "button", label: post, focusable: true,
                h: 24, px: 6, radius: 4, align: "center", hover: "surface-hover", press: "surface-press",
                onPress: () => publish(o.sid, o.doc),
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
        decorate, reset,
        select(sid, doc, info) { act("select", sid, doc, owner(sid, doc, info)?.key); },
        refresh(sid, doc) { act("refresh", sid, doc, state.owner?.key); },
        visible, rows, heading, body, action, publish, postLabel,
    };
}
module.exports = { attach };
