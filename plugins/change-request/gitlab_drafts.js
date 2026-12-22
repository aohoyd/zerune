const post = require("./post");

// docs.gitlab.com/api/metadata/ and docs.gitlab.com/api/draft_notes/
// Before 19.7 a server can silently ignore ids and publish every draft.
// Neither a prerelease nor a successful draft POST proves selective support.
async function action(entry, target) {
    try {
        const {version} = await post.read(entry, target, "metadata");
        const release = /^(\d{1,3})\.(\d{1,3})\.\d+(?:-ee|-ce)?$/.exec(version);
        if (release && (+release[1] > 19 || +release[1] === 19 && +release[2] >= 7)) return "gitlab";
    } catch (_) {
        // A host can allow private drafts without exposing version metadata.
    }
    return "stage";
}

const route = target => target.root + "/draft_notes";

function create(target, record, at) {
    const {body, position} = post.payload(record, record.body, target, at);
    return {route: route(target), data: {note: body, position}};
}

function sameFields(actual, expected, fields) {
    return fields.every(key => (actual?.[key] ?? null) === (expected?.[key] ?? null));
}

function samePosition(actual, expected) {
    // A general draft may have a text position with every coordinate null.
    if (actual?.position_type && actual.position_type !== "text") return false;
    if (!sameFields(actual, expected, ["base_sha", "start_sha", "head_sha", "old_path", "new_path",
        "old_line", "new_line"])) return false;
    if (!expected?.line_range) return !actual?.line_range;
    return ["start", "end"].every(key => sameFields(actual?.line_range?.[key], expected.line_range[key],
        ["line_code", "type", "old_line", "new_line"]));
}

function matches(draft, owner, record, pin, expected) {
    if (!Number.isSafeInteger(draft?.id) || draft.id < 1 || String(draft.author_id) !== owner.id ||
        !Number.isSafeInteger(pin.mergeRequestId) || draft.merge_request_id !== pin.mergeRequestId ||
        draft.resolve_discussion !== false || draft.discussion_id || draft.commit_id ||
        draft.note?.replace(/\r\n/g, "\n") !== record.body.replace(/\r\n/g, "\n") + "\n\n" + post.marker(record.id))
        return false;
    const pos = draft.position, p = record.placement;
    if (p.kind === "general") return !draft.line_code && samePosition(pos, null);
    if (pos?.position_type !== "text" || !pin.start || pos.start_sha !== pin.start) return false;
    if (expected) return samePosition(pos, expected);
    // An interrupted create can be recovered after the MR has moved. Use
    // the stored coordinates and original revision, never the latest patch.
    const side = p.side + "_line";
    return pos.base_sha === record.snapshot.base && pos.head_sha === record.snapshot.head &&
        pos.old_path === p.oldPath && pos.new_path === p.newPath && pos[side] === p.endLine &&
        (p.startLine === p.endLine ? !pos.line_range :
            pos.line_range?.start?.[side] === p.startLine && pos.line_range?.end?.[side] === p.endLine);
}

async function bulk(entry, target, owner, request, records) {
    const ids = records.map(record => record.draftId);
    if (!ids.length || new Set(ids).size !== ids.length || ids.some(id => !Number.isSafeInteger(id) || id < 1))
        throw new Error(entry.tr("invalid"));
    const rows = await post.marked(entry, target, route(target), new Set(records.map(r => r.item.id)), new Set(ids));
    for (const {draftId, item, spec} of records) {
        const draft = rows.get(item.id);
        if (draft?.id !== draftId || !matches(draft, owner, item, request, spec.data.position))
            throw new Error(entry.tr("stale"));
    }
    // A successful HTTP response can still ignore missing IDs. Reconcile
    // each marker in the MR discussions before recording any receipt.
    return {route: route(target) + "/bulk_publish", data: {ids}, empty: true};
}

// Pagination and authorization can be slow. Re-read the selected IDs directly
// at publication time, with a bounded number of CLI processes in flight.
async function verifySelected(entry, records, revision) {
    const {target, owner, request} = entry;
    for (let i = 0; i < records.length; i += 4) {
        const reads = records.slice(i, i + 4).map(async ({draftId, item, spec}) => {
            const draft = await post.read(entry, target, route(target) + "/" + draftId);
            if (draft?.id !== draftId || !matches(draft, owner, item, request, spec.data.position))
                throw new Error(entry.tr("stale"));
        });
        if (i + 4 >= records.length) reads.push(revision());
        await Promise.all(reads);
    }
}

module.exports = {action, route, create, matches, bulk, verifySelected};
