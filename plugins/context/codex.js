// Adapt the local Codex rollout to packages/desktop/plugins/context/analyze.js.
// The live header counts the last request including output. Cached input is a
// subset of Codex input, and reasoning is already included in output.
function local(session) {
    return !!session && session.agent === "codex" && Array.isArray(session.allowances);
}

function snapshot(session, data, measured, finalize, prevSnap) {
    const groups = Object.create(null);
    const media = { count: 0, bytes: 0, mimes: [], sampleDims: [] };
    const parts = data.parts;
    for (let i = 0; i < parts.length; i++) {
        const p = parts[i];
        const id = p.category;
        if (id === "media") media.count++;
        const b = groups[id] || (groups[id] = { id, estTok: 0, count: 0, items: [] });
        b.count++;
        b.estTok += p.tokens;
        b.items.push({ id: String(i), cat: id, label: p.title, tokens: p.tokens, chars: p.chars, ref: ref(i, p) });
    }
    // An instruction may repeat across turns. Codex does not report a directory count.
    if (groups.agents_local) groups.agents_local.count = null;
    const rawBuckets = Object.values(groups);
    for (const b of rawBuckets) b.items.sort((a, b) => b.tokens - a.tokens);
    let sessIn = 0, sessRead = 0, sessWrite = 0, cacheMissCount = 0, previous = 0;
    const steps = data.requests.map((r, i) => {
        const fresh = Math.max(0, r.input - r.read - r.write);
        sessIn += fresh;
        sessRead += r.read;
        sessWrite += r.write;
        if (i > 0 && r.input && r.read * 2 < r.input) cacheMissCount++;
        const delta = Math.max(0, r.input - previous);
        previous = r.input;
        return { index: i + 1, prompt: r.input, delta, cacheRead: r.read,
            primaryCat: r.primary || "chat", label: r.label || "" };
    });
    const last = data.requests[data.requests.length - 1];
    const estTotal = rawBuckets.reduce((n, b) => n + b.estTok, 0);
    const snap = finalize({
        sid: session.id, source: "codex", rawBuckets, media, steps, measured, estTotal, baseEstTok: estTotal,
        lastIn: last ? Math.max(0, last.input - last.read - last.write) : 0,
        lastRead: last ? last.read : 0, lastWrite: last ? last.write : 0,
        sessIn, sessRead, sessWrite, cacheMissCount, cacheStepCount: steps.length, compacted: data.compacted,
    }, null, session.contextWindow || data.limit, prevSnap, false);
    snap.hasRaw = parts.length > 0;
    return snap;
}

function ref(index, p) {
    return { kind: "codex", messageID: String(index), partID: p.key };
}

// The usage event can reach the desktop before Codex flushes the rollout.
// Retry once, keeping the live header until the same request is on disk.
function step(state, event) {
    if (event.kind === "read") {
        if (state && state.key === event.key) return { state };
        // messagesVersion includes staged rewinds, even if the measured total hasn't changed.
        const prev = state && state.kind === "ready" && state.version === event.version
            && state.snap.measured === event.measured && state.snap.limit === event.limit ? state : null;
        return { state: { kind: "loading", key: event.key, prev }, effect: "read" };
    }
    const key = state.key;
    if (event.kind === "lag" && state.kind === "loading") {
        return { state: { kind: "waiting", key }, effect: "delay" };
    }
    if (event.kind === "elapsed" && state.kind === "waiting") {
        return { state: { kind: "retrying", key }, effect: "read" };
    }
    if (event.kind === "loaded") {
        return { state: { kind: "ready", key, version: event.version, parts: event.parts, snap: event.snap }, effect: "refresh" };
    }
    return { state: { kind: "error", key, reason: "usage.unavailable" }, effect: "refresh" };
}

function leave(env, sid) {
    const { lastSid, db } = env.state;
    if (sid !== lastSid) return;
    const entry = db[lastSid];
    if (!entry || !entry.key.startsWith("codex:")) return;
    env.state.rawOpening = 0;
    if (entry.kind !== "ready") delete db[lastSid];
    if (env.Sessions.CancelCodexContext) env.Sessions.CancelCodexContext("all");
}

function visible(env, sid) {
    const session = env.Sessions.Routed();
    // Narrow views use the More menu, outside the desktop tab strip.
    return session && session.id === sid && (env.Layout.Narrow() || env.Layout.PanelState("main", sid) === "visible")
        ? session : null;
}

// The host keeps watching RoutedChanged after Disconnect. Check only during long reads.
async function read(env, sid, part) {
    if (!visible(env, sid)) return leave(env, sid);
    const timer = setInterval(() => {
        if (!visible(env, sid)) leave(env, sid);
    }, 200);
    try {
        return await env.Sessions.CodexContextAsync(sid, part);
    } finally {
        clearInterval(timer);
    }
}

function canOpen(env, sid, index) {
    const session = visible(env, sid);
    return session && session.messagesVersion === index.version;
}

function rawRouted(env, rm, close) {
    // Read the route in the dialog itself, even when the new tab has no Context panel.
    const session = env.Sessions.Routed();
    if (local(session) && session.id === rm.sid) return true;
    task.spawn(() => {
        if (env.state.rawModal !== rm) return;
        // Dialog.Close skips onDismiss and closes whichever dialog is current.
        if (env.Dialog.IsOpen("raw")) env.Dialog.Close();
        close(env);
    });
    return false;
}

function load(env, db, session, finalize, empty) {
    const sid = session.id;
    const version = session.messagesVersion;
    const prevSnap = db[sid] && db[sid].snap;
    const key = `codex:${session.contextTokens}:${session.contextWindow}:${version}:${session.busy}`;
    function dispatch(event) {
        const { state, effect } = step(db[sid], event);
        if (!effect) return state;
        db[sid] = state;
        const current = () => db[sid] === state && env.state.lastSid === sid;
        if (effect === "delay") {
            setTimeout(() => { if (current()) dispatch({ kind: "elapsed" }); }, 500);
        } else if (effect === "read") {
            task.spawn(async () => {
                if (!current()) return;
                try {
                    const data = await read(env, sid, "");
                    if (!current()) return;
                    if (data) {
                        const last = data.requests[data.requests.length - 1];
                        const measured = last ? last.total || last.input + last.output : 0;
                        if (session.contextTokens != null && session.contextTokens !== measured) {
                            return dispatch({ kind: "lag" });
                        }
                        return dispatch({ kind: "loaded", version, parts: data.parts, snap: snapshot(session, data, measured, finalize, prevSnap) });
                    }
                } catch (_) {}
                if (current()) dispatch({ kind: "failed" });
            });
        } else {
            env.refresh();
        }
        return state;
    }
    const state = dispatch({ kind: "read", key, version, measured: session.contextTokens, limit: session.contextWindow });
    if (state.kind === "ready") return state.snap;
    if (state.prev) return state.prev.snap;
    return empty(sid, state.kind === "error" ? "error" : "loading", state.reason, session, env.Models);
}

function raw(entry) {
    let totalChars = 0, totalEstTok = 0, messageCount = 0;
    const items = entry.parts.map((p, idx) => {
        const slot = p.role === "tools" ? "tools" : p.role === "developer" || p.role === "system" ? "system" : "messages";
        const offsetTok = totalEstTok;
        if (slot === "messages") messageCount++;
        totalChars += p.chars;
        totalEstTok += p.tokens;
        const item = { idx, slot, wire: p.role, role: p.role, cat: p.category, title: p.title,
            chars: p.chars, estTok: p.tokens, offsetTok, ref: ref(idx, p), meta: "Codex" };
        if (p.category === "media" && p.role !== "tool") item.labelKey = "rawModal.meta.imageAttachment";
        return item;
    });
    return { ok: true, source: "codex", version: entry.version, measuredPrompt: entry.snap.measured, messageCount, totalChars, totalEstTok, items };
}

async function preview(env, sid, item, truncatedMark, unavailable) {
    if (item.cat === "media") {
        if (env.Sessions.CancelCodexContext) env.Sessions.CancelCodexContext("preview");
        return { ok: true, meta: "image attachment", text: "" };
    }
    try {
        const part = await read(env, sid, item.ref.partID);
        if (part && part.text) return { ok: true, meta: item.role, chars: item.chars,
            text: part.text + (part.truncated ? truncatedMark : "") };
    } catch (_) {}
    return { ok: false, error: unavailable };
}

module.exports = { local, load, raw, leave, preview, canOpen, rawRouted };
