const post = require("./post");
const {address} = require("./provider");

// docs.github.com/en/pull-requests/reference/pull-request-reviews
// Anyone with read access may review. Branch protections separately control
// which approvals count. Never submit the account's existing pending review.
async function permissions(entry, target, owner, tr, review = true) {
    const [repo, number] = address(target.url);
    const [org, name] = repo.path.split("/");
    const query = 'query { viewer { login } repository(owner:"' + org + '",name:"' + name +
        '") { isArchived viewerPermission pullRequest(number:' + number +
        ') { locked viewerDidAuthor reviews(first:1,states:[PENDING]) { totalCount } } } }';
    const {data} = await post.read(entry, target, "graphql", ["-f", "query=" + query]);
    const repoInfo = data?.repository, pr = repoInfo?.pullRequest;
    const role = repoInfo?.viewerPermission;
    if (!pr || data.viewer.login !== owner.login || !role || repoInfo.isArchived ||
        pr.locked && !["WRITE", "MAINTAIN", "ADMIN"].includes(role)) throw new Error(tr("denied"));
    if (review && pr.reviews.totalCount) throw new Error(tr("pendingReview"));
    const reason = pr.viewerDidAuthor ? tr("self") : "";
    return {approve: reason, changes: reason, role};
}

// docs.github.com/en/rest/pulls/reviews#create-a-review-for-a-pull-request
// General comments and replies have their own endpoints. Submit these first
// so a failed comment cannot be followed by approval.
function operations(items, summary, decision, single) {
    const calls = [], inline = [];
    for (const item of items) {
        if (!single && item.placement.kind === "inline") inline.push(item.id);
        else calls.push({kind: "comment", ids: [item.id]});
    }
    if (inline.length || summary || decision !== "comment")
        calls.push({kind: "review", ids: inline, summary, decision});
    return calls;
}

const events = {comment: "COMMENT", approve: "APPROVE", changes: "REQUEST_CHANGES"};
const states = {comment: "COMMENTED", approve: "APPROVED", changes: "CHANGES_REQUESTED"};
const route = target => target.inline.replace(/comments$/, "reviews");

function review(target, op, summary, records) {
    const comments = records.map(({item, at}) => {
        const payload = post.payload(item, item.body, target, at);
        delete payload.commit_id;
        return payload;
    });
    return {route: route(target), data: {
        commit_id: op.head, event: events[op.decision], comments,
        body: (summary ? summary + "\n\n" : "") + post.marker(op.id),
    }};
}

function receipt(target, owner, op, summary, response) {
    if (response?.commit_id !== op.head || response.state !== states[op.decision] ||
        !response.submitted_at || !Number.isSafeInteger(response.id) || response.id < 1 ||
        !post.matches(response, owner, summary, op.id)) return null;
    return target.url + "#pullrequestreview-" + response.id;
}

async function recover(entry, target, owner, op, summary) {
    const row = await post.find(entry, target, route(target),
        r => receipt(target, owner, op, summary, r));
    return receipt(target, owner, op, summary, row);
}

module.exports = {permissions, operations, review, receipt, recover};
