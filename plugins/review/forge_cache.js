// Match packages/desktop/plugins/review/panel.js's eight-session working set.
// Native Review retains the document, file and scroll offset. Never keep its
// handle, an overlay ticket or a callback in a suspended entry.
function attach(web) {
    // Reserve eight 4 KiB selection and filter bookmarks for local_comments.
    const budget = (web ? 128 : 1024) * 1024 - 32768;
    const entries = new Map();
    function remember(owner, data, kind = "selected", time = Date.now()) {
        const { sessionKey, sid, base, target, revision, request } = owner;
        entries.delete(sessionKey);
        const bytes = 384 + 3 * (sessionKey.length + sid.length + base.length + target.length);
        if (target.length > 16384 || bytes > budget) return;
        const entry = { sid, base, target, revision, bytes, kind, time };
        // Keep the badge even when a single discussion exceeds the allowance.
        const { overlay, ...metadata } = request;
        const info = JSON.stringify({ ...owner.checkout, request: { ...metadata, refs: [base] }, requestPending: true });
        if (bytes + 3 * info.length <= budget) {
            entry.info = info;
            entry.bytes += 3 * info.length;
        }
        if (data?.account?.host && data.account.id && entry.info) {
            const text = JSON.stringify(data);
            if (entry.bytes + 3 * text.length <= budget) {
                entry.text = text;
                entry.bytes += 3 * text.length;
            }
        }
        let total = entry.bytes;
        for (const saved of entries.values()) total += saved.bytes;
        for (const [key, saved] of entries) {
            if (entries.size < 8 && total <= budget) break;
            total -= saved.bytes;
            entries.delete(key);
        }
        entries.set(sessionKey, entry);
    }
    function match(owner) {
        const saved = entries.get(owner.sessionKey);
        return saved?.target === owner.target && saved.revision === owner.revision ? saved : null;
    }
    function restore(owner, account, active) {
        const saved = match(owner);
        if (!account?.host || !account.id || (!active && !saved?.text)) return null;
        const data = active || JSON.parse(saved.text);
        if (data.account?.host !== account.host || data.account.id !== account.id) return null;
        if (!saved?.text) return { data, fresh: false };
        entries.delete(owner.sessionKey);
        entries.set(owner.sessionKey, saved);
        data.account = account;
        const age = Date.now() - saved.time;
        return { data, fresh: age >= 0 && age < 60000 };
    }
    return {
        remember, match, restore,
        select(owner, kind, refresh) {
            const saved = match(owner);
            if (!saved) return remember(owner, null, kind);
            saved.kind = kind;
            if (refresh) saved.time = 0;
        },
        get: key => entries.get(key),
        remove: key => entries.delete(key),
        clear: () => entries.clear(),
        forget(sid) {
            for (const [key, saved] of entries) if (saved.sid === sid) entries.delete(key);
        },
    };
}

function disclosures(previous, records) {
    const saved = new Map();
    for (const r of previous) if (r.disclosure) saved.set(r.threadId || r.id, r.disclosure);
    for (const r of records) {
        const choice = saved.get(r.threadId || r.id);
        if (choice) r.disclosure = choice;
    }
}

module.exports = { attach, disclosures };
