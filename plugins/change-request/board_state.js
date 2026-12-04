function snapshot(state) {
    switch (state.kind) {
        case "failed":
        case "resolving":
            return state.previous;
        case "ready":
        case "refreshing":
        case "appending":
            return state.snapshot;
        default:
            return null;
    }
}

function step(state, event) {
    const previous = snapshot(state);
    switch (event.kind) {
        case "select":
            return [{ kind: "resolving" }, { kind: "resolve" }];
        case "refresh":
            return [{ kind: "resolving", previous }, { kind: "resolve" }];
        case "resolved": {
            if (state.kind !== "resolving") break;
            const repository = event.repository;
            const fetch = { kind: "fetch", repository };
            if (
                previous &&
                previous.repository.host === repository.host &&
                previous.repository.path === repository.path
            )
                return [{ kind: "refreshing", snapshot: previous }, fetch];
            if (event.cached)
                return event.fresh
                    ? [{ kind: "ready", snapshot: event.cached }, null]
                    : [{ kind: "refreshing", snapshot: event.cached }, fetch];
            return [{ kind: "loading", repository }, fetch];
        }
        case "more":
            if ((state.kind === "ready" || state.kind === "failed") && previous?.page.cursor)
                return [
                    { kind: "appending", snapshot: previous },
                    { kind: "fetch", repository: previous.repository, cursor: previous.page.cursor },
                ];
            break;
        case "failed":
            return [
                {
                    kind: "failed",
                    message: event.message,
                    previous,
                    repository: state.kind === "loading" ? state.repository : previous?.repository,
                },
                null,
            ];
        case "loaded": {
            const repository = state.kind === "loading" ? state.repository : previous?.repository;
            if (!repository) break;
            let page = event.page;
            if (state.kind === "appending") {
                const items = state.snapshot.page.items.slice();
                const seen = new Set(items.map((item) => item.url));
                for (const item of page.items) {
                    if (!seen.has(item.url)) {
                        items.push(item);
                        seen.add(item.url);
                    }
                }
                page = { items, cursor: page.cursor };
            }
            return [{ kind: "ready", snapshot: { repository, page } }, null];
        }
    }
    return [state, null];
}

module.exports = { snapshot, step };
