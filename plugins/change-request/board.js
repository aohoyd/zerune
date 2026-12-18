const ui = require("@opencode/ui"),
    row = require("./board_row"),
    list = require("./list"),
    machine = require("./board_state");
const filters = ["Authored", "Reviewing", "All"];
function register(ctx, load, release) {
    const process = ctx.GetService("Process"),
        server = ctx.GetService("Server"),
        menu = ctx.GetService("Menu");
    const preferences = ctx.GetService("Store").Value("board", { server: "", directory: "", filter: "Authored" });
    const search = ctx.CreateEditor(""),
        cache = new Map();
    let handle,
        current,
        visit;
    const refresh = () => handle?.Refresh();
    const detail = require("./detail").attach(ctx, load, () => {
        release();
        if (current?.scroll > 0) ctx.GetService("Layout").ScrollSet("board-list", current.scroll);
    }, refresh, () => {
        const {server, filter, scroll} = current;
        const snapshot = machine.snapshot(current.state);
        const mark = {server, filter, scroll, query: search.Text()};
        // Keep ordinary paginated lists intact, without retaining unbounded
        // provider responses for every chat in the window.
        if (snapshot && JSON.stringify(snapshot).length <= 48000) mark.snapshot = snapshot;
        return mark;
    });
    search.Changed.Connect(refresh);
    const key = (repo, board) => [board.server, repo.host + "/" + repo.path, board.filter].join("|");
    function dispatch(board, event) {
        if (board !== current) return;
        const [state, effect] = machine.step(board.state, event);
        board.state = state;
        refresh();
        if (!effect) return;
        task.defer(async () => {
            const stale = () => current !== board || state !== board.state;
            if (stale()) return;
            try {
                if (effect.kind === "resolve") {
                    const repo = await list.repository(process, board.directory);
                    if (stale()) return;
                    const old = machine.snapshot(state);
                    if (old && key(repo, board) !== key(old.repository, board)) detail.close();
                    const hit = cache.get(key(repo, board));
                    dispatch(board, {
                        kind: "resolved",
                        repository: repo,
                        cached: hit?.snapshot,
                        fresh: !!hit && Date.now() - hit.time < 300000 && event.kind !== "refresh",
                    });
                } else {
                    const repo = effect.repository;
                    const page = await list.fetch(process, board.directory, repo, board.filter, effect.cursor);
                    if (stale()) return;
                    if (!effect.cursor)
                        cache.set(key(repo, board), { time: Date.now(), snapshot: { repository: repo, page } });
                    dispatch(board, { kind: "loaded", page });
                }
            } catch (e) {
                if (!stale()) dispatch(board, { kind: "failed", message: String(e) });
            }
        });
    }
    function choose(server, directory, filter, save) {
        detail.close();
        search.SetText("");
        current = { server, directory, filter, scroll: 0, state: { kind: "idle" } };
        if (save) preferences.Set({ server, directory, filter });
        if (directory) dispatch(current, { kind: "select" });
        else refresh();
    }
    handle = ctx.AddSlot({
        id: "board",
        at: "pull-requests.main",
        render(view, props) {
            const owner = props.server || "",
                projects = props.projects || [],
                board = current;
            const header = ui.text("Pull requests", {
                size: 26,
                weight: "medium",
                color: "text-strong",
                role: "heading",
                grow: 1,
            });
            const message = (text) =>
                ui.col({ pad: 32, gap: 20 }, [ui.row({}, [header]), ui.text(text, { wrap: true, color: "text-weak" })]);
            if (!server.IsLocal()) return message("Open a local project to browse pull requests.");
            const names = new Map(projects.map((p) => [p.directory, p.name || p.directory]));
            const options = projects.map((p) => ({
                id: p.directory,
                title: names.get(p.directory),
                detail: p.directory,
            }));
            if (
                !board ||
                board.server !== owner ||
                (board.directory ? !names.has(board.directory) : options.length > 0)
            ) {
                const saved = preferences.Get();
                const dir =
                    saved.server === owner && names.has(saved.directory)
                        ? saved.directory
                        : names.has(props.directory)
                          ? props.directory
                          : projects[0]?.directory || "";
                task.defer(() => {
                    if (current === board)
                        choose(owner, dir, filters.includes(saved.filter) ? saved.filter : "Authored", false);
                });
                return message("Loading projects…");
            }
            if (!options.length) return message("Open a project to see its requests.");
            const page = detail.render(props);
            if (page) return page;
            const state = board.state,
                snapshot = machine.snapshot(state);
            if (visit !== props.focusToken) {
                visit = props.focusToken;
                if (
                    snapshot &&
                    state.kind === "ready" &&
                    Date.now() - (cache.get(key(snapshot.repository, board))?.time || 0) >= 300000
                )
                    task.defer(() => {
                        if (board.state === state) dispatch(board, { kind: "refresh" });
                    });
            }
            const narrow = (props.width || 800) < 768;
            const project = ui.button({
                key: "board-project",
                text: names.get(board.directory),
                icon: "folder",
                size: "small",
                variant: "ghost",
                onPress: async () => {
                    const dir = await menu.OpenAsync({
                        anchorKey: "board-project",
                        items: options,
                        label: "Choose project",
                    });
                    if (dir && current === board && dir !== board.directory) choose(owner, dir, board.filter, true);
                },
            });
            const context = [project],
                repo = snapshot?.repository || state.repository;
            if (repo)
                context.push(
                    ui.text(repo.host + "/" + repo.path, {
                        size: 12,
                        color: "text-weak",
                        shrink: true,
                        minW: 0,
                        truncate: true,
                    }),
                );
            const tabs = filters.map((filter) => {
                const active = filter === board.filter;
                return ui.col(
                    {
                        key: "board-" + filter,
                        role: "tab",
                        label: filter,
                        focusable: true,
                        hover: "surface-hover",
                        onPress: () => {
                            if (!active) choose(owner, board.directory, filter, true);
                        },
                    },
                    [
                        ui.box({ px: 8, h: 34, center: true }, [
                            ui.text(filter, {
                                size: 13,
                                weight: "medium",
                                color: active ? "text-strong" : "text-weak",
                            }),
                        ]),
                        ui.box({ h: 2, w: "full", radius: 1, fill: active ? "text-strong" : undefined }),
                    ],
                );
            });
            const divider = () => ui.divider({ color: "border-weak" });
            const body = [
                ui.row({ w: "full", align: "center" }, [
                    header,
                    ui.iconButton({
                        key: "board-refresh",
                        icon: "refresh",
                        label: "Refresh requests",
                        help: "Refresh requests",
                        variant: "ghost-muted",
                        size: "small",
                        onPress: () => dispatch(board, { kind: "refresh" }),
                    }),
                ]),
                ui.row({ w: "full", align: "center", gap: 8, mt: 12, mb: 20 }, context),
                ui.row({ gap: 12 }, tabs),
                divider(),
            ];
            const rows = [],
                notice = (text) =>
                    rows.push(
                        ui.box({ px: 16, py: 16 }, [ui.text(text, { size: 13, color: "text-weak", wrap: true })]),
                    );
            if (state.kind === "failed") notice(state.message);
            else if (state.kind !== "ready") notice(state.kind === "refreshing" ? "Refreshing…" : "Loading…");
            let shown = 0;
            if (snapshot) {
                const query = search.Text().toLowerCase().split(/\s+/).filter(Boolean);
                for (const item of snapshot.page.items) {
                    const label = [item.title, item.number, item.author, item.status].join(" · ").toLowerCase();
                    if (!query.every((word) => label.includes(word))) continue;
                    if (rows.length) rows.push(divider());
                    shown++;
                    rows.push(
                        row(item, false, () => {
                            if (current === board) detail.open(board.directory, item);
                        }),
                    );
                }
                if (!shown)
                    notice(snapshot.page.items.length ? "No matching requests." : "No open requests for this filter.");
                if (snapshot.page.cursor && state.kind !== "appending")
                    rows.push(
                        ui.button({
                            key: "board-more",
                            text: "Load more",
                            variant: "ghost",
                            size: "small",
                            onPress: () => dispatch(board, { kind: "more" }),
                        }),
                    );
            }
            body.push(
                ui.col(
                    {
                        w: "full",
                        minH: 0,
                        shrink: true,
                        mt: 22,
                        fill: "surface-1",
                        border: "border-weak",
                        radius: 10,
                        clip: true,
                    },
                    [
                        ui.row({ w: "full", align: "center", px: 12, h: 38, gap: 8 }, [
                            ui.icon("magnifying-glass", { size: 15, color: "icon-weak" }),
                            ui.field({
                                key: "board-search",
                                label: "Search pull requests",
                                editor: search,
                                variant: "bare",
                                grow: 1,
                                minW: 0,
                                placeholder: "Search pull requests",
                            }),
                        ]),
                        divider(),
                        ui.col(
                            {
                                key: "board-list",
                                minH: 0,
                                shrink: true,
                                scrollY: true,
                                onScroll: view.Handler((event) => {
                                    board.scroll = event.y;
                                }),
                            },
                            rows,
                        ),
                    ],
                ),
            );
            if (snapshot)
                body.push(
                    ui.text(shown + " of " + snapshot.page.items.length + (snapshot.page.cursor ? "+" : ""), {
                        size: 12,
                        mt: 12,
                        color: "text-weak",
                    }),
                );
            const gutter = narrow ? 16 : Math.max(32, ((props.width || 800) - 1000) / 2);
            return ui.col(
                {
                    key: "board-master",
                    grow: 1,
                    minW: 0,
                    clip: true,
                    h: "full",
                    px: gutter,
                    pt: narrow ? 20 : 32,
                    pb: 20,
                },
                body,
            );
        },
    });
    function resume(mark) {
        const {server, filter, scroll, query, snapshot} = mark.list;
        if (!detail.resume(mark)) return false;
        if (snapshot || current?.server !== server || current?.directory !== mark.directory || current?.filter !== filter) {
            current = {server, directory: mark.directory, filter, scroll,
                state: snapshot ? {kind: "ready", snapshot} : {kind: "idle"}};
            if (!snapshot) dispatch(current, {kind: "select"});
        }
        current.scroll = scroll;
        search.SetText(query);
        refresh();
        return true;
    }
    return {close: detail.close, resume};
}
module.exports = { register };
