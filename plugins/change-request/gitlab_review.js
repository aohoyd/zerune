const post = require("./post");
const {address} = require("./provider");

async function reviewer(entry, target, owner) {
    const rows = await post.read(entry, target, target.root + "/reviewers");
    return rows.find(row => String(row.user?.id) === owner.id)?.state;
}

// docs.gitlab.com/api/merge_request_approvals/ and
// docs.gitlab.com/user/project/merge_requests/reviews/
async function canComment(entry, target, owner, tr) {
    const [repo, number] = address(target.url);
    const query = 'query { currentUser { username } project(fullPath:"' + repo.path +
        '") { mergeRequest(iid:"' + number + '") { userPermissions { createNote } } } }';
    const {data} = await post.read(entry, target, "graphql", ["-f", "query=" + query]);
    if (data?.currentUser?.username !== owner.login ||
        data?.project?.mergeRequest?.userPermissions?.createNote !== true) throw new Error(tr("denied"));
}

async function permissions(entry, target, owner, tr) {
    await canComment(entry, target, owner, tr);
    const restricted = tr("gitlabRole");
    let approvals;
    try {
        approvals = await post.read(entry, target, target.root + "/approvals");
    } catch (_) {
        return {approve: restricted, changes: restricted};
    }
    if (approvals.user_can_approve !== true || approvals.user_has_approved !== false)
        return {approve: restricted, changes: restricted};
    const approve = approvals.require_password_to_approve ? tr("reauth") : "";
    try {
        const state = await reviewer(entry, target, owner);
        if (state && state !== "requested_changes") {
            const result = await post.read(entry, target, "graphql",
                ["-f", 'query=query { __type(name:"MergeRequestRequestChangesInput") { name } }']);
            if (result.data?.__type?.name) return {approve, changes: ""};
        }
    } catch (_) {
        // Older hosts may still allow ordinary comments and SHA-bound approvals.
    }
    return {approve, changes: tr("gitlabChanges")};
}

// docs.gitlab.com/api/draft_notes/ — bulk_publish on older hosts publishes
// every server draft, including those created outside this preview.
function operations(items, summary, decision) {
    const calls = items.map(c => ({kind: "comment", ids: [c.id]}));
    if (summary) calls.push({kind: "comment", summary: true, ids: []});
    if (decision !== "comment") calls.push({kind: decision, decision, ids: []});
    return calls;
}

function rejected(response) {
    // Mutation errors and pre-execution GraphQL request errors are definitive.
    // A field error after dispatch can still accompany a successful mutation.
    const errors = response?.data?.mergeRequestRequestChanges?.errors;
    return Array.isArray(errors) && errors.length > 0 ||
        response?.data === undefined && Array.isArray(response?.errors) && response.errors.length > 0;
}

function review(target, op) {
    if (op.kind === "approve") return {route: target.root + "/approve", data: {sha: op.head}};
    // docs.gitlab.com/api/graphql/reference/mutations/#mergerequestrequestchanges
    // This mutation has no SHA parameter. The caller rechecks the pin just
    // before dispatch, and verifies the reviewer's state after the response.
    const [repo, number] = address(target.url);
    return {route: "graphql", rejected, data: {query: 'mutation { mergeRequestRequestChanges(input:{projectPath:"' +
        repo.path + '",iid:"' + number + '"}) { errors mergeRequest { iid } } }'}};
}

async function recover(entry, target, owner, op) {
    const latest = await require("./provider").revision(entry.reader, entry.directory, entry.state.request);
    if (latest.base !== op.base || latest.head !== op.head) return null;
    if (op.kind === "approve") {
        const approvals = await post.read(entry, target, target.root + "/approvals");
        return approvals.user_has_approved === true ? target.url : null;
    }
    return await reviewer(entry, target, owner) === "requested_changes" ? target.url : null;
}

function receipt(target, owner, op, summary, response, entry) {
    if (op.kind === "approve") return response?.user_has_approved === true ? target.url : null;
    const result = response?.data?.mergeRequestRequestChanges;
    if (!Array.isArray(result?.errors) || result.errors.length ||
        String(result.mergeRequest?.iid) !== address(target.url)[1]) return null;
    return recover(entry, target, owner, op);
}

module.exports = {canComment, permissions, operations, review, receipt, recover};
