const ui = require("@opencode/ui");

function step(state, event) {
    switch (event.kind) {
        case "open":
            if (state.kind === "list" || state.kind === "failed")
                return [{ kind: "opening", selection: event.selection }, "load"];
            break;
        case "loaded":
            if (state.kind === "opening" || state.kind === "detail") {
                const section = state.returnTo || state.section || state.selection.bookmark?.section || "changes";
                return [{ kind: "detail", selection: state.selection, request: event.request,
                    section, revision: event.revision, drafts: event.drafts,
                    submit: event.submit, handoff: event.handoff,
                    discussions: event.discussions, retry: event.retry }, state.kind === "opening" ?
                    (section === "changes" ? "mount" : "detail") : undefined];
            }
            break;
        case "revision":
        case "drafts":
            if (state.kind === "detail") return [{...state}];
            break;
        case "discussions":
        case "retryDiscussions":
            if (state.kind === "detail") return [{ ...state, discussions: event.discussions }];
            break;
        case "section":
            if (state.returnTo) break;
            if (state.kind === "detail" && (state.section !== event.section || event.bookmark))
                return [{ ...state, section: event.section }, event.section === "changes" ? "mount" : "hide"];
            break;
        case "handoff":
        case "preview":
            if (state.kind === "detail" && !state.returnTo)
                return [{...state, section: event.kind, returnTo: state.section}, "hide"];
            break;
        case "dismiss":
            if (state.returnTo) {
                const {returnTo, ...page} = state;
                return [{...page, section: returnTo}, returnTo === "changes" ? "mount" : undefined];
            }
            break;
        case "failed":
            if (state.kind === "opening")
                return [{ kind: "failed", selection: state.selection, message: event.message }];
            break;
        case "back":
            if (state.kind !== "list") return [{ kind: "list" }, "close"];
            break;
    }
    return [state];
}

// RunAsync doesn't expose a process handle. Supervise reads so Back also
// cancels the command in flight and prevents later pages from being fetched.
function reader(process, current) {
    const children = new Set();
    return {
        async RunAsync(spec) {
            if (!current()) throw new Error("Review closed.");
            const child = process.Spawn(spec);
            children.add(child);
            const stdout = [], stderr = [];
            let remaining = 16 * 1024 * 1024;
            const output = child.Output.Connect((stream, chunk) => {
                if (remaining < 0) return;
                remaining -= chunk.length;
                if (remaining < 0) child.Kill();
                else (stream === "stderr" ? stderr : stdout).push(chunk);
            });
            try {
                const exit = await child.WaitAsync();
                if (!current()) throw new Error("Review closed.");
                if (remaining < 0) throw new Error("Request data exceeds the review limit.");
                return { ...exit, ok: exit.code === 0, stdout: stdout.join(""), stderr: stderr.join("") };
            } finally {
                output.Disconnect();
                children.delete(child);
            }
        },
        cancel() {
            for (const child of children) child.Kill();
        },
    };
}

function attach(ctx, load, release, refresh, listBookmark) {
    const contracts = ctx.GetService("Contracts"),
        process = ctx.GetService("Process"),
        i18n = ctx.GetService("I18n"),
        system = ctx.GetService("System");
    const t = (id, args) => i18n.T("detail." + id, args);
    let state = { kind: "list" }, mount, detail, visit;
    function ask(range, thread) {
        if (state.kind !== "detail" || state.returnTo) return;
        const {item, directory} = state.selection;
        state.handoff.open({visit, item, directory, section: state.section, list: listBookmark()}, range, thread);
    }
    function dispatch(event) {
        if (event.kind === "ask") return ask(event.range, event.thread);
        const old = state;
        const [next, effect] = step(old, event);
        if (next === old) return;
        state = next;
        if (event.kind === "section" && state.section !== "overview" && state.drafts.read()?.data.items.length)
            state.drafts.load();
        if (effect === "load") {
            const { selection } = state;
            load(selection.directory, selection.item, selection.reader, (result) => {
                if (selection === state.selection) dispatch(result);
            }, selection.bookmark);
        } else if (effect === "mount" || effect === "detail") {
            if (event.kind === "loaded") detail = contracts.Provide("change-request.detail", {});
            const mark = event.kind === "loaded" ? state.selection.bookmark : event.bookmark;
            const target = mark ? {id: mark.thread, path: mark.path, offset: mark.offset, reference: mark.reference,
                token: system.RandomId()} : event.id ? {id: event.id, token: system.RandomId()} : null;
            if (effect === "mount") mount = contracts.Provide("change-request.changes", {target});
            if (event.kind === "loaded" && (state.selection.bookmark || event.resumed)) {
                const page = state;
                task.defer(() => {
                    if (state.revision === page.revision) task.spawn(() => page.revision.check());
                });
            }
        } else if (effect === "hide") {
            mount?.Withdraw();
            mount = undefined;
        } else if (effect === "close") {
            mount?.Withdraw();
            detail?.Withdraw();
            mount = detail = undefined;
            old.selection.reader.cancel();
            release();
        }
        refresh();
    }
    const close = () => dispatch({ kind: "back" });
    function open(directory, item, bookmark) {
        const selection = { directory, item, bookmark, reader: reader(process, () => selection === state.selection) };
        dispatch({ kind: "open", selection });
    }
    function check(page) {
        if (state.revision !== page.revision || state.submit?.busy()) return;
        page.drafts.load();
        task.spawn(() => page.revision.check());
    }
    function tabs(page, drafts, compact) {
        const { request, discussions } = page;
        const revision = page.revision.view();
        const counts = {
            changes: request.changedFiles ?? request.inventory.length,
            discussions: discussions.records || drafts.records.length ?
                (discussions.records?.length || 0) + drafts.records.length : undefined,
        };
        const children = ["overview", "changes", "discussions"].map(section => {
            const selected = section === page.section;
            const label = t(section) + (counts[section] == null ? "" : " (" + counts[section] + ")");
            return ui.col({
                key: "board-" + section, role: "tab", label, help: compact ? label : undefined,
                selected, focusable: true, hover: "surface-hover",
                onPress: () => dispatch({ kind: "section", section }),
            }, [
                ui.box({ h: 34, px: compact ? 4 : 8, center: true }, [
                    ui.text(compact && revision.target ? t(section) : label, {
                        size: compact ? 12 : 13, weight: "medium", color: selected ? "text-strong" : "text-weak",
                    }),
                ]),
                ui.box({ h: 2, w: "full", radius: 1, fill: selected ? "text-strong" : undefined }),
            ]);
        });
        const busy = ["checking", "updating"].includes(revision.kind);
        const label = revision.kind === "pinned" ? "" : t(revision.kind);
        const help = [label, revision.message, revision.target?.head].filter(Boolean).join("\n");
        children.push(ui.text(label, {role: "status", size: 12, minW: 0, grow: 1, truncate: true, help,
            color: revision.target || revision.message ? "text-strong" : "text-weak"}));
        if (revision.target) children.push(ui.button({
            key: "board-update", text: t("update"), size: "small", variant: "neutral", help,
            disabled: busy || drafts.kind === "saving" || drafts.kind === "loading", onPress: page.revision.update,
        }));
        children.push(ui.iconButton({
            key: "board-check", size: "small", variant: "ghost-muted", icon: "refresh",
            label: t("refresh"), help: t("refresh"), disabled: busy || drafts.kind === "saving",
            onPress: () => check(page),
        }));
        return ui.row({h: 36, px: compact ? 8 : 12, gap: 4, align: "center"}, children);
    }
    function overview(r, px) {
        const heading = id => ui.text(t(id), {size: 15, weight: "medium", color: "text-strong", mt: 10});
        const line = text => ui.text(text, {size: 14, color: "text-weak", wrap: true});
        const status = code => code ? code.toLowerCase().replace(/_/g, " ") : t("unavailable");
        const checks = r.checks.map(c => line([c.name, status(c.status)].filter(Boolean).join(" · ")));
        const review = {APPROVED: "approved", CHANGES_REQUESTED: "changesRequested", REVIEW_REQUIRED: "reviewRequired"};
        return ui.col({key: "board-summary", grow: 1, minH: 0, scrollY: true, px, py: 14, gap: 8}, [
            heading("description"),
            r.description ? ui.markdown({source: r.description, w: "full"}) : line(t("noDescription")),
            heading("review"), line(review[r.reviewDecision] ? t(review[r.reviewDecision]) : status(r.reviewDecision)),
            heading("checks"), ...(checks.length ? checks : [line(t("unavailable"))]),
        ]);
    }
    function discussions(page, px, drafts, compact) {
        const records = drafts.records.concat(page.discussions.records || []);
        const body = text => ui.text(text, {size: 14, lineHeight: 20, wrap: true, color: "text-base"});
        const muted = text => ui.text(text, {size: 12, wrap: true, color: "text-weak"});
        if (!records.length) return ui.col({px, py: 24}, [muted(t("empty"))]);
        return ui.virtualList({
            key: "board-threads", w: "full", grow: 1, minH: 0, px, py: 16, gap: 12, count: records.length,
            estimatedRowHeight: 110, version: page.request.url + page.request.base + page.request.head + i18n.Locale().id +
                (page.discussions.generation || page.discussions.kind) + drafts.revision,
            rowKey: i => records[i].id,
            renderRow(i) {
                const c = records[i], p = c.placement;
                let place = p.newPath || p.oldPath || t("general");
                if (p.kind === "inline") {
                    const lines = p.startLine === p.endLine ? p.startLine : p.startLine + "–" + p.endLine;
                    place = (p.side === "old" ? p.oldPath : p.newPath) + ":" + lines + " · " + t(p.side);
                    if (!c.projected) place += " · " + (c.needsLocation ? i18n.T("drafts.relocate") : t("outdated"));
                }
                if (c.resolution) place += " · " + t(c.resolution);
                const rows = [
                    ui.row({align: "center", gap: 8}, [
                        ui.text(c.author.label, {size: 13, weight: "medium", color: "text-strong"}),
                        ui.text(place, {size: 12, color: "text-weak", minW: 0, grow: 1, truncate: true, help: place}),
                        ...(c.draft ? [] : [discussButton(c)]),
                        ...(c.draft || c.threadId ? [ui.button({
                            key: "board-action-" + c.id, size: "small", variant: "ghost",
                            text: i18n.T(c.draft ? "drafts.manage" : "drafts.respond"),
                            disabled: drafts.kind !== "ready" || page.revision.view().kind === "updating",
                            onPress: () => page.drafts.act({kind: c.draft ? "actions" : "reply", id: c.id}),
                        })] : []),
                        ui.icon("chevron-right", {size: 14, color: "icon-weak"}),
                    ]),
                    ...(c.needsLocation ? [muted(i18n.T("drafts.relocateHint")), muted(p.excerpt)] : []),
                    body(c.body),
                ];
                for (const reply of c.replies || [])
                    rows.push(ui.divider({color: "border-weak"}), muted(reply.author.label), body(reply.body));
                return ui.col({
                    key: "board-thread-" + c.id, role: "button", focusable: true, label: c.author.label + " · " + place,
                    w: "full", pad: 14, gap: 8, radius: 8, border: "border-weak", hover: "surface-hover",
                    onPress: () => {
                        if (state.selection === page.selection) dispatch({kind: "section", section: "changes", id: c.id});
                    },
                }, rows);
            },
        });
        function discussButton(c) {
            const label = i18n.T("rune.review.attachToChat");
            const props = {
                key: "board-discuss-" + c.id, size: "small", icon: "ask-ai",
                onPress: () => {
                    if (state.selection === page.selection) ask(undefined, c.id);
                },
            };
            return compact ? ui.iconButton({...props, label, help: label, variant: "ghost-muted"}) :
                ui.button({...props, text: label, variant: "ghost"});
        }
    }
    function render(props) {
        if (visit !== props.focusToken) {
            visit = props.focusToken;
            const page = state;
            if (page.kind === "detail") task.defer(() => check(page));
        }
        if (state.kind === "list") return null;
        const { item, directory } = state.selection;
        const r = state.request, title = r?.title || item.title;
        const author = r?.author || item.author;
        const status = r ? t(r.state) : item.status;
        const branch = r && [r.headBranch, r.baseBranch].join(" → ");
        const meta = [r?.head.slice(0, 9), status, author && "@" + author, branch].filter(Boolean).join(" · ");
        const url = r?.url || item.url;
        const provider = item.number.startsWith("!") ? "GitLab" : "GitHub";
        const compact = props.width > 0 && props.width < 600;
        const link = provider + " " + item.number;
        const openProvider = () => system.OpenExternal(url);
        const drafts = state.drafts?.view();
        const preview = state.returnTo;
        const picker = state.section === "handoff" ? state.handoff : state.submit;
        const actions = [];
        if (drafts && !preview) {
            const failed = drafts.kind === "failed", ready = drafts.kind === "ready";
            const updating = state.revision.view().kind === "updating";
            actions.push(ui.button({
                key: "board-ask", text: i18n.T("handoff.ask"), size: "small", variant: "ghost",
                disabled: updating || drafts.kind === "saving" || drafts.kind === "loading",
                onPress: () => ask(),
            }));
            if (ready && !drafts.claimed) actions.push(ui.iconButton({
                key: "board-general", size: "small", variant: "ghost-muted", icon: "comment",
                disabled: updating,
                label: i18n.T("drafts.add"), help: i18n.T("drafts.add"),
                onPress: () => state.drafts.act({kind: "general"}),
            }));
            actions.push(ui.button({
                key: "board-review", size: "small", variant: "neutral",
                text: ready && drafts.claimed ? i18n.T("submit.check") :
                    i18n.T("drafts." + (ready ? "review" : failed ? "retry" : drafts.kind), {count: drafts.records.length}),
                disabled: updating || (!ready && !failed),
                help: failed ? i18n.T("drafts.unavailable") : i18n.T("drafts.private"),
                onPress: () => failed ? state.drafts.load() : state.drafts.act({kind: "review"}),
            }));
        }
        const rows = [
            ui.row({ h: props.headerHeight - 37, w: "full", align: "center", gap: compact ? 4 : 10, px: compact ? 8 : 16 }, [
                ui.iconButton({
                    key: "board-back", icon: "arrow-left", label: preview ? i18n.T("submit.close") : t("back"),
                    help: preview ? i18n.T("submit.close") : t("back"), size: "small", variant: "ghost-muted",
                    disabled: drafts?.kind === "saving" || state.submit?.busy(), onPress: preview ? picker.dismiss : close,
                }),
                ui.col({grow: 1, minW: 0, gap: 3}, [
                    ui.text(compact ? item.number + " " + title : title, {role: "heading", truncate: true, help: title,
                        size: 16, weight: "medium", color: "text-strong"}),
                    ui.text(meta, {size: 12, truncate: true, help: meta, color: "text-weak"}),
                ]),
                compact ? ui.iconButton({key: "board-provider", icon: "arrow-up-right", label: link,
                    size: "small", variant: "ghost-muted", help: link + "\n" + url, onPress: openProvider}) :
                    ui.button({key: "board-provider", text: link, size: "small", variant: "ghost",
                        help: url, onPress: openProvider}),
                ...actions,
            ]),
            ...(r && !preview ? [tabs(state, drafts, compact)] : []),
            ui.divider({ color: "border-weak" }),
        ];
        const px = Math.max(16, ((props.width || 800) - 920) / 2);
        let message, retry;
        if (state.kind === "failed") {
            const auth = /auth|log in|unauthorized|401|403/i.test(state.message);
            const hint = auth ? t(item.number.startsWith("!") ? "gitlabLogin" : "githubLogin") : t("failed");
            message = hint + "\n" + state.message;
            retry = () => open(directory, item, state.selection.bookmark);
            if (state.selection.bookmark)
                rows.push(ui.button({text: t("update"), size: "small", onPress: () => open(directory, item)}));
        } else if (preview) rows.push(picker.render(px, props.width));
        else if (state.section === "overview") rows.push(overview(r, px));
        else if (state.section === "discussions") {
            if (state.discussions.kind === "failed") {
                message = t("failedDiscussions") + "\n" + state.discussions.message;
                retry = state.retry;
            } else if (!state.discussions.records) message = t("loadingDiscussions");
            if (state.discussions.records || drafts.records.length) {
                if (message) {
                    rows.push(ui.row({px, gap: 8, align: "center"}, [
                        ui.text(message, {size: 12, grow: 1, minW: 0, truncate: true, help: message}),
                        ...(retry ? [ui.button({text: t("retry"), size: "small", variant: "ghost", onPress: retry})] : []),
                    ]));
                    message = undefined;
                }
                rows.push(discussions(state, px, drafts, compact));
            }
        } else if (props.review === "disabled") message = t("disabled");
        else if (state.kind === "opening" || props.review === "starting") message = t("loading");
        if (message) {
            const notices = [ui.text(message, { role: "status", size: 14, wrap: true, color: "text-weak" })];
            if (retry)
                notices.push(ui.button({
                    key: "board-retry", text: t("retry"), variant: "ghost",
                    onPress: retry,
                }));
            rows.push(ui.col({ w: "full", minH: 0, shrink: true, scrollY: true, pad: 24, gap: 12 }, notices));
        }
        const fill = message || state.section !== "changes";
        return ui.col({ key: "board-detail", w: "full", minW: 0, ...(fill ? {h: "full", minH: 0} : {}) }, rows);
    }
    function resume(mark) {
        const r = state.request;
        if (state.submit?.busy() || state.drafts?.view().kind === "saving") return false;
        if (state.kind === "detail" && !state.returnTo && state.selection.directory === mark.directory &&
            r.url === mark.pin.url && r.base === mark.pin.base && r.head === mark.pin.head) {
            dispatch({kind: "section", section: mark.section, bookmark: mark});
            return true;
        }
        close();
        open(mark.directory, mark.item, mark);
        return true;
    }
    return {open, close, render, resume};
}

module.exports = { attach, reader };
