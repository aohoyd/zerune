// Like packages/desktop/plugins/review/panel.js, keep the picked file with
// the comparison. Private text goes only into the explicit, editable prompt.
const ui = require("@opencode/ui");
const drafts = require("./drafts");
const idle = {kind: "idle"};

function step(state, event) {
    switch (event.kind) {
        case "open":
            if (state.kind === "idle") return [{kind: "reading", job: event.job}, "show"];
            break;
        case "ready":
            if (state.kind === "reading" && state.job === event.job)
                return [{kind: "choosing", ...event.view, selected: new Set()}];
            break;
        case "toggle":
            if (state.kind === "choosing") {
                const selected = new Set(state.selected);
                if (selected.has(event.id)) selected.delete(event.id);
                else selected.add(event.id);
                return [{...state, selected}];
            }
            break;
        case "openChat":
            if (state.kind === "choosing") return [{kind: "checking", job: event.job}, "check"];
            break;
        case "failed":
            if (state.job === event.job) return [{kind: "failed", message: event.message}];
            break;
        case "dismiss":
            if (state !== idle) return [idle, "hide"];
            break;
    }
    return [state];
}

function attach(ctx, entry, current, report) {
    const layout = ctx.GetService("Layout"), comments = ctx.GetService("Comments"),
        i18n = ctx.GetService("I18n"), dialog = ctx.GetService("Dialog");
    const tr = id => i18n.T("handoff." + id);
    const r = entry.state.request;
    let state = idle, focus;
    function dispatch(event) {
        if (!current()) return;
        const [next, effect] = step(state, event);
        if (state === next) return;
        state = next;
        if (effect === "show") report({kind: "handoff"});
        else report({kind: effect === "hide" ? "dismiss" : "drafts"});
        return effect;
    }
    const dismiss = () => dispatch({kind: "dismiss"});
    const fail = (job, error) => dispatch({kind: "failed", job, message: error.message || String(error)});
    function open(bookmark, explicit, discussion) {
        if (!current() || entry.submit.busy() || entry.revision.view().kind === "updating") return;
        const job = {};
        const position = JSON.parse(comments.ReviewBookmark() || "{}");
        // A direct Discuss press takes priority over an earlier diff selection.
        const selected = discussion ? null : explicit || position.selection;
        const thread = discussion || (selected ? null : focus?.thread);
        // A focused private card is only a return location. Resolve prompt
        // text strictly from the published discussion collection.
        const remote = entry.state.discussions.records?.find(c => c.id === thread);
        if (discussion && !remote) return;
        const path = discussion ? remote.placement.newPath || remote.placement.oldPath :
            selected?.path || position.path || focus?.path;
        const mark = {...bookmark, path, thread, offset: position.offset,
            pin: {url: r.url, head: r.head, base: r.base}, reference: entry.state.reference};
        const saved = entry.drafts.read();
        if (dispatch({kind: "open", job}) !== "show") return;
        task.spawn(async () => {
            try {
                const prompt = [tr("prompt"), r.title, mark.reference];
                if (selected) {
                    const p = await drafts.range(entry, selected, key => i18n.T("drafts." + key));
                    prompt.push(entry.drafts.location(p), p.excerpt);
                    mark.line = p.endLine;
                    mark.side = p.side;
                } else if (remote) {
                    const p = remote.placement;
                    prompt.push(remote.url, p.kind === "file" ? p.newPath || p.oldPath : entry.drafts.location(p));
                    if (remote.snapshot?.head) prompt.push(remote.snapshot.head);
                    if (p.excerpt) prompt.push(p.excerpt);
                    for (const note of [remote, ...(remote.replies || [])])
                        prompt.push(note.author.label + "\n" + note.body);
                } else if (path && r.inventory.some(f => f.path === path)) prompt.push(path);
                if (saved && (saved.data.items.length || saved.data.summary)) await entry.drafts.verify(saved);
                if (!current() || state.job !== job) return;
                const choices = (saved?.data.items || []).map(item => ({
                    id: item.id, label: [entry.drafts.location(item.placement), item.placement.threadId].filter(Boolean).join(" · "),
                    body: item.body,
                    head: item.snapshot?.head,
                }));
                if (saved?.data.summary) choices.push({id: "summary", label: i18n.T("drafts.summary"),
                    body: saved.data.summary, head: saved.data.summarySnapshot?.head});
                dispatch({kind: "ready", job, view: {saved, mark, prompt: prompt.join("\n\n"), choices}});
            } catch (error) { fail(job, error); }
        });
    }
    function create(view) {
        const job = {};
        if (dispatch({kind: "openChat", job}) !== "check") return;
        task.spawn(async () => {
            try {
                const parts = [view.prompt];
                if (view.selected.size) {
                    await entry.drafts.verify(view.saved);
                    if (state.job !== job || !current()) return;
                    for (const item of view.choices) if (view.selected.has(item.id))
                        parts.push([i18n.T("drafts.private"), item.label, item.head, item.body].filter(Boolean).join("\n"));
                }
                if (!current() || state.job !== job) return;
                if (entry.drafts.read() !== view.saved) throw new Error(i18n.T("drafts.conflict"));
                const mark = JSON.stringify(view.mark);
                layout.NewDraft(entry.directory, parts.join("\n\n"), entry.state.snapshot, mark);
                dismiss();
            } catch (error) { fail(job, error); }
        });
    }
    function render(px) {
        const view = state;
        const text = (value, strong) => ui.text(value, {size: 14, lineHeight: 20, wrap: true,
            color: strong ? "text-strong" : "text-weak"});
        const rows = [text(tr("ask"), true), text(tr("explain"))];
        if (view.kind === "choosing") {
            rows.push(text(view.prompt, true));
            if (view.saved !== entry.drafts.read()) rows.push(text(i18n.T("drafts.conflict")));
            else for (const item of view.choices) {
                rows.push(ui.col({gap: 6, pad: 12, radius: 8, border: "border-weak"}, [
                    ui.checkbox({key: "handoff-" + item.id, text: tr("include"), checked: view.selected.has(item.id),
                        onChange: () => { if (state === view) dispatch({kind: "toggle", id: item.id}); }}),
                    text(item.label), text(item.body, true),
                ]));
            }
        } else rows.push(text(view.message || tr("loading")));
        return ui.col({key: "board-handoff", grow: 1, minH: 0}, [
            ui.col({grow: 1, minH: 0, scrollY: true, gap: 12, px, py: 14}, rows),
            ui.row({px, py: 10, gap: 8}, [
                ui.button({key: "handoff-cancel", text: tr("cancel"), variant: "neutral", onPress: dismiss}),
                ...(view.kind === "choosing" ? [ui.button({key: "handoff-open", text: tr("open"), variant: "primary",
                    disabled: view.saved !== entry.drafts.read(), onPress: () => { if (state === view) create(view); }})] : []),
            ]),
        ]);
    }
    async function gutter(event) {
        const choice = await dialog.SelectAsync({title: event.path + ":" + event.first + "–" + event.last, options: [
            {value: "draft", label: i18n.T("drafts.add")}, {value: "ask", label: tr("ask")},
        ]});
        if (!current() || !choice) return;
        if (choice === "ask") report({kind: "ask", range: event});
        else entry.drafts.act(event);
    }
    return {open, render, dismiss, gutter, track(position) { focus = position; }};
}

module.exports = {attach};
