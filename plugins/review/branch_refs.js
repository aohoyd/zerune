const heads = "refs/heads/";
const remotes = "refs/remotes/";
// The request and its ordinary target ref are separate actions in SelectAsync.
const requestAction = "show-request";

function short(ref) {
    return ref.replace(/^refs\/(heads|remotes)\//, "");
}

function sameCheckout(a, b) {
    return a.repository === b.repository && a.root === b.root &&
        a.branch === b.branch && a.detached === b.detached;
}

function requestTarget(info) {
    const r = info.request;
    return r && info.branch === heads + r.headBranch && info.refs.includes(r.refs[0]) && r.refs[0];
}

function options(info, tr) {
    const rows = [], promoted = new Set();
    const local = tr("local"), remote = tr("remote"), suggested = tr("suggested");
    const target = requestTarget(info);
    if (target) {
        const r = info.request;
        const id = (r.forge === "gitlab" ? "!" : "#") + r.number;
        rows.push({ value: requestAction, label: id + "  " + r.title, description: "→ " + short(target), group: suggested });
    } else if (info.branch && info.requestPending) {
        rows.push({ value: requestAction, label: tr("checkRequest"), group: suggested });
    }
    if (info.branch?.startsWith(heads)) {
        // CheckoutAsync excludes symbolic refs. Match the entire branch, including any slashes.
        const suffix = "/" + info.branch.slice(heads.length);
        const names = new Set(info.remotes || []);
        const copies = new Set();
        for (const ref of info.refs) {
            if (!ref.startsWith(remotes) || !ref.endsWith(suffix)) continue;
            const name = ref.slice(remotes.length, -suffix.length);
            // A tracking ref remains usable when remote metadata is unavailable.
            // Never interpret origin/team/foo as a copy of foo unless origin/team
            // is itself a known remote.
            if (name && (names.has(name) || name === info.remote || (!names.size && !name.includes("/"))))
                copies.add(name);
        }
        const ordered = [...copies].sort();
        const tracking = ordered.indexOf(info.remote);
        if (tracking > 0) ordered.unshift(ordered.splice(tracking, 1)[0]);
        for (const name of ordered) {
            const ref = remotes + name + suffix;
            promoted.add(ref);
            rows.push({ value: ref, label: short(ref), group: suggested });
        }
    }
    for (const ref of info.refs) {
        if (!promoted.has(ref)) rows.push({ value: ref, label: short(ref), group: ref.startsWith(heads) ? local : remote });
    }
    return rows;
}

function selection(opened, current, action) {
    if (!sameCheckout(opened, current)) return null;
    if (action !== requestAction) return current.refs.includes(action) ? action : null;
    const target = requestTarget(current);
    const a = opened.request, b = current.request;
    if (!target || target !== requestTarget(opened) || a.url !== b.url || a.source !== b.source ||
        a.target !== b.target || a.baseBranch !== b.baseBranch) return null;
    return target;
}

module.exports = { options, requestAction, requestTarget, sameCheckout, selection, short };
