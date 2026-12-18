function field(path) {
    if (!path.startsWith('"')) return path.split("\t")[0];
    const quoted = /^"((?:\\.|[^"\\])*)"/.exec(path);
    if (!quoted) throw new Error("Unterminated quoted Git path.");
    const escapes = { a: "\x07", b: "\b", t: "\t", n: "\n", v: "\v", f: "\f", r: "\r", '"': '"', "\\": "\\" };
    return quoted[1].replace(/(?:\\[0-7]{3})+|\\./g, (value) => {
        if (/^\\[0-7]/.test(value))
            return decodeURIComponent(
                value.replace(/\\([0-7]{3})/g, (_, n) => "%" + parseInt(n, 8).toString(16).padStart(2, "0")),
            );
        if (!(value[1] in escapes)) throw new Error("Invalid quoted Git path.");
        return escapes[value[1]];
    });
}
function coordinates(header) {
    const from = /^(?:rename|copy) from (.+)$/m.exec(header);
    const to = /^(?:rename|copy) to (.+)$/m.exec(header);
    const old = /^--- (.+)$/m.exec(header),
        dest = /^\+\+\+ (.+)$/m.exec(header);
    let oldPath = from ? field(from[1]) : old && field(old[1]).replace(/^a\//, "");
    let newPath = to ? field(to[1]) : dest && field(dest[1]).replace(/^b\//, "");
    if (newPath === "/dev/null") newPath = null;
    if (oldPath === "/dev/null") oldPath = null;
    let path = newPath || oldPath;
    if (!path) {
        const pair = /^diff --git (.+)$/m.exec(header)?.[1] || "";
        const quoted = /^"(?:\\.|[^"\\])*" (.+)$/.exec(pair);
        const same = /^a\/(.+) b\/\1$/.exec(pair);
        path = quoted ? field(quoted[1]).replace(/^b\//, "") : same?.[1];
    }
    if (!path) throw new Error("Could not read the file path in the Git diff.");
    return { path, oldPath: oldPath || path, newPath: newPath || path };
}

// Match Diff.FromPatch's UTF-8 byte budget, including non-ASCII source.
const MAX_BYTES = 2 * 1024 * 1024;
function bytes(text) {
    if (!/[^\x00-\x7f]/.test(text)) return text.length;
    return encodeURIComponent(text).replace(/%../g, ".").length;
}

// Rune accepts incomplete hunks, so check both sides before giving the
// renderer (or a publication anchor) any lines from a published patch.
function inspect(patch, start) {
    const hunks = [];
    let added = 0, removed = 0, count = 0, old = 0, next = 0;
    for (const line of patch.slice(start).split("\n")) {
        if (line.startsWith("@@ ")) {
            const h = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line);
            if (!h || old || next) return { reason: "truncated" };
            old = Number(h[2] ?? 1);
            next = Number(h[4] ?? 1);
            hunks.push([Number(h[1]), old, Number(h[3]), next]);
        } else if (line.startsWith("+")) {
            added++;
            next--;
            count++;
        } else if (line.startsWith("-")) {
            removed++;
            old--;
            count++;
        } else if (line.startsWith(" ")) {
            old--;
            next--;
            count++;
        } else if (line && !line.startsWith("\\ ")) return { reason: "truncated" };
        if (count > 10000) return { reason: "oversized" };
        if (old < 0 || next < 0) return { reason: "truncated" };
    }
    if (old || next || !count) return { reason: "truncated" };
    return { added, removed, hunks };
}

function parse(request, raw) {
    if (raw && !raw.startsWith("diff --git ")) throw new Error("Provider returned an unrecognized patch.");
    if (bytes(raw) >= 16 * 1024 * 1024 - 4) throw new Error("Request data exceeds the review limit.");
    const inventory = request.inventory;
    let additions = 0, deletions = 0;
    for (const patch of raw ? raw.split(/(?=^diff --git )/m) : []) {
        const start = patch.indexOf("\n@@ ");
        const binary = patch.indexOf("\nGIT binary patch");
        const header = patch.slice(0, start >= 0 ? start + 1 : binary >= 0 ? binary + 1 : patch.length);
        let location;
        try {
            location = coordinates(header);
        } catch (error) {
            if (!(error instanceof URIError)) throw error;
            // A Git path may contain bytes forge review coordinates cannot represent.
            request.unavailableFiles++;
            continue;
        }
        const { path, oldPath, newPath } = location;
        if (request.patches[path] != null) throw new Error("The request has ambiguous duplicate file paths.");
        const status = header.includes("\nnew file mode ") ? "added"
            : header.includes("\ndeleted file mode ") ? "deleted"
            : header.includes("\nrename to ") ? "renamed" : "modified";
        let result;
        if (binary >= 0 || header.includes("\nBinary files ")) result = { reason: "binary" };
        else if (bytes(patch) + (patch.endsWith("\n") ? 0 : 1) > MAX_BYTES) result = { reason: "oversized" };
        else if (start >= 0) result = inspect(patch, start + 1);
        else if (header.includes("\n--- ") || header.includes("\n@@")) result = { reason: "truncated" };
        else result = { reason: status === "renamed" ? "rename" : "noText" };
        const { reason, added = 0, removed = 0, hunks = [] } = result;
        const body = reason ? header : patch;
        request.patches[path] = body.endsWith("\n") ? body : body + "\n";
        inventory.push({ path, oldPath, newPath, status, added, removed, hunks, reason, bytes: bytes(request.patches[path]) });
        additions += added;
        deletions += removed;
    }
    request.incomplete = (request.changedFiles != null && request.changedFiles !== inventory.length + request.unavailableFiles) ||
        (request.additions != null && (request.additions !== additions || request.deletions !== deletions)) ||
        inventory.some(f => f.reason === "oversized" || f.reason === "truncated");
    return request;
}

function snapshot(request) {
    return {
        url: request.url, base: request.base, head: request.head,
        files: request.inventory.map(({ oldPath, newPath, hunks }) => ({ oldPath, newPath, hunks })),
    };
}

// Cross-VM calls copy their arguments and result. Transfer only the active
// group, and reject a stale view before returning bytes from a new pin.
function group(state, reference, paths) {
    if (state?.kind !== "ready" || state.reference !== reference || !paths.length || paths.length > 64) return null;
    let remaining = MAX_BYTES;
    const patches = [];
    for (const path of paths) {
        const patch = state.request.patches[path];
        if (!patch) return null;
        remaining -= bytes(patch);
        if (remaining < 0) return null;
        patches.push(patch);
    }
    return patches.join("");
}

function published(discussions) {
    if (discussions?.records) return {records: discussions.records, generation: discussions.generation};
    return {};
}

function reading(previous, phase = "reading") {
    return {kind: "loading", phase, ...published(previous)};
}

function step(state, event) {
    switch (event.kind) {
        case "loaded":
            if (state.kind === "loading") {
                const r = event.request;
                return [{
                    kind: "ready", request: r, snapshot: event.snapshot || snapshot(r),
                    reference: r.url + "@" + r.base + ".." + r.head,
                    discussions: reading(event.discussions),
                }, "discussions"];
            }
            break;
        case "prepare":
            if (state.kind === "ready")
                return [{kind: "suspended", request: {...state.request}, snapshot: state.snapshot,
                    discussions: published(state.discussions)}, "retain"];
            break;
        case "failed":
            if (state.kind === "loading") return [{ kind: "failed", url: state.url, message: event.message }];
            break;
        case "discussions":
            if (state.kind === "ready" && state.discussions.kind === "loading") {
                if (state.discussions.phase === "queued")
                    return [{ ...state, discussions: reading(state.discussions) }, "discussions"];
                return [{ ...state, discussions: { ...published(state.discussions), ...event.result } }];
            }
            break;
        case "retryDiscussions":
            if (state.kind !== "ready") break;
            if (state.discussions.kind !== "loading")
                return [{ ...state, discussions: reading(state.discussions) }, "discussions"];
            // A read started before publication cannot confirm the new comments.
            if (state.discussions.phase === "reading")
                return [{ ...state, discussions: reading(state.discussions, "queued") }];
            break;
    }
    return [state];
}

// Provider results are plain data. Charge for the VM's containers and slots
// as well as strings, and stop walking as soon as the comparison cannot fit.
function retainedBytes(value, budget, seen = new Set()) {
    if (typeof value === "string") return 64 + 3 * value.length;
    if (!value || typeof value !== "object" || seen.has(value)) return 0;
    seen.add(value);
    let bytes = 192;
    if (Array.isArray(value)) {
        bytes += 32 * value.length;
        for (const child of value) {
            if (bytes > budget) return bytes;
            bytes += retainedBytes(child, budget - bytes, seen);
        }
    } else {
        for (const key of Object.keys(value)) {
            bytes += 96 + 3 * key.length;
            if (bytes > budget) return bytes;
            bytes += retainedBytes(value[key], budget - bytes, seen);
        }
    }
    return bytes;
}

// Only retain provider data. Each visit gets fresh readers, draft ownership,
// publication guards and callbacks. The Review VM reserves the remaining
// 256 KiB (32 KiB on web) for bookmarks and native document handles.
function suspended(web) {
    const budget = (web ? 352 : 2816) * 1024;
    const cache = new Map();
    function prepare(owner, entry, prepared) {
        const {directory, item, generation} = entry;
        const {url, base, head} = entry.state.request;
        const key = JSON.stringify([owner, directory, url, base, head]);
        cache.delete(key);
        // The list row is an identity token owned by the board. Only freeze
        // admitted data, with a separate request shell for overview updates.
        const fixed = 1536 + 3 * (key.length + owner.length + directory.length) + retainedBytes(item, budget);
        if (fixed > budget) return;
        if (!prepared) {
            const [view, effect] = step(entry.state, {kind: "prepare"});
            if (effect !== "retain") return;
            const objects = new Set();
            const bytes = retainedBytes(view, budget - fixed, objects);
            if (bytes + fixed > budget) return;
            for (const object of objects) Object.freeze(object);
            prepared = {view, bytes};
        }
        const bytes = prepared.bytes + fixed;
        if (bytes > budget) return;
        return {key, owner, directory, item, generation, url, base, head, prepared, bytes};
    }
    function keep(entry, offset) {
        if (!entry) return;
        const {key, bytes} = entry;
        let total = bytes;
        for (const saved of cache.values()) total += saved.bytes;
        for (const [id, saved] of cache) {
            if (cache.size < 8 && total <= budget) break;
            total -= saved.bytes;
            cache.delete(id);
        }
        cache.set(key, {...entry, offset});
    }
    function take(owner, directory, url, pin, item) {
        for (const [id, saved] of cache) {
            if (saved.owner !== owner || saved.directory !== directory || saved.url !== url) continue;
            // A list row has no revisions. Only the same object from the
            // unchanged list can resume its pin. A refreshed row reads anew.
            if (pin ? pin.url !== url || saved.head !== pin.head || saved.base !== pin.base ||
                (pin.generation != null && pin.generation !== saved.generation) :
                !item || saved.item !== item) continue;
            cache.delete(id);
            const {view} = saved.prepared;
            // Overview checks update only the top-level request metadata.
            return {...view, request: {...view.request}, prepared: saved.prepared, resumeOffset: saved.offset};
        }
    }
    function forget(owner) {
        for (const [id, saved] of cache) if (saved.owner === owner) cache.delete(id);
    }
    return {prepare, keep, take, forget, clear: () => cache.clear()};
}

// Equal hunks alone do not prove that the unchanged regions stayed the same.
// Git's index header names both blobs, including the absent side of an add/delete.
function unchanged(before, after) {
    const paths = [];
    for (const f of after.inventory) {
        const patch = after.patches[f.path];
        if (f.reason || before.patches[f.path] !== patch) continue;
        if (/^index [a-f\d]{7,64}\.\.[a-f\d]{7,64}(?: [0-7]+)?$/m.test(patch)) paths.push(f.path);
    }
    return paths;
}

function samePin(a, b) {
    return a.base === b.base && a.head === b.head && a.source === b.source &&
        a.state === b.state && a.author === b.author &&
        a.baseBranch === b.baseBranch && a.headBranch === b.headBranch;
}

function revisionStep(state, event) {
    switch (event.kind) {
        case "check":
            if (state.kind !== "checking" && state.kind !== "updating")
                return [{kind: "checking", job: event.job, token: state.token, target: state.target}, "read"];
            break;
        case "checked":
            if (state.kind === "checking" && event.job === state.job) {
                if (event.target) return [{kind: "changed", target: event.target}];
                return [{kind: "current", token: state.token || {}}, "overview"];
            }
            break;
        case "update":
            if (state.target && state.kind !== "checking" && state.kind !== "updating")
                return [{kind: "updating", target: state.target, job: event.job}, "load"];
            break;
        case "replacement":
            if (state.kind === "updating" && state.job === event.job) return [{kind: "replaced"}, "swap"];
            break;
        case "error":
            if (state.job === event.job)
                return [{kind: state.kind === "updating" ? "updateFailed" : "checkFailed",
                    target: state.target, message: event.message}];
            break;
    }
    return [state];
}

function revisions(entry, current, refresh, swap, tr) {
    const provider = require("./provider");
    const {reader, directory} = entry;
    const request = entry.state.request;
    let state = {kind: "pinned", token: {}};
    function dispatch(event) {
        if (!current()) return;
        const [next, effect] = revisionStep(state, event);
        if (state === next) return;
        state = next;
        if (effect === "overview") {
            const {title, description, checks, reviewDecision} = event.latest;
            Object.assign(request, {title, description, checks, reviewDecision});
        }
        if (effect === "swap") swap(event.request);
        else refresh(effect);
        return effect;
    }
    async function check() {
        const job = {};
        if (dispatch({kind: "check", job}) !== "read") return;
        try {
            const latest = await provider.revision(reader, directory, request);
            dispatch({kind: "checked", job, latest, target: samePin(request, latest) ? null : latest});
            return latest;
        } catch (error) {
            dispatch({kind: "error", job, message: String(error)});
        }
    }
    function update() {
        const job = {};
        if (dispatch({kind: "update", job}) !== "load") return;
        task.spawn(async () => {
            try {
                const next = await provider.load(reader, directory, request.url, {pin: state.target, overview: true});
                if (!current() || state.job !== job) return;
                if (!samePin(state.target, next)) throw new Error(tr("changed"));
                await entry.drafts.reanchor(next);
                dispatch({kind: "replacement", job, request: next});
            } catch (error) {
                dispatch({kind: "error", job, message: String(error)});
            }
        });
    }
    // A changed target, failed check, or replacement invalidates every preview
    // opened against the previous token, even if the refs later move back.
    const capture = () => current() && ["pinned", "current"].includes(state.kind) ? state.token : null;
    const valid = token => !!token && capture() === token;
    return {
        check, update, capture, valid, view: () => state,
        async guard(token) {
            if (!valid(token)) throw new Error(tr("changed"));
            const latest = await check();
            if (!latest || !valid(token)) throw new Error(tr(state.kind === "checkFailed" ? "checkFailed" : "changed"));
            return latest;
        },
    };
}

module.exports = { parse, snapshot, group, step, revisions, unchanged, suspended };
