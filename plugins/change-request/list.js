const provider = require("./provider");
const query =
    "query($search:String!, $after:String) {\n  search(type: ISSUE, query:$search, first:30, after:$after) {\n    pageInfo { hasNextPage endCursor }\n    nodes { ... on PullRequest {\n      url title number additions deletions author { login } isDraft reviewDecision mergeable\n      commits(last:1) { nodes { commit { statusCheckRollup { state } } } }\n    } }\n  }\n}";
const encode = ' | map((. // "") | tostring | @uri) | join("|")';
const ghRows =
    '.data.search | (if .pageInfo.hasNextPage then "cursor|" + .pageInfo.endCursor else empty end),\n    (.nodes[] | [.url,.title,.number,.author.login, ([\n       (if .isDraft then "Draft" else empty end),\n       (.reviewDecision | if . == "APPROVED" then "Approved" elif . == "CHANGES_REQUESTED" then "Changes requested" else empty end),\n       (if .mergeable == "CONFLICTING" then "Conflicts" else empty end),\n       (.commits.nodes[0].commit.statusCheckRollup.state | if . then "CI " + ascii_downcase else empty end)\n    ] | join(" \u00b7 ")),.additions,.deletions] ';
const glRows =
    '.[] | [.web_url,.title,.iid,.author.username, ([\n    (if .draft or .work_in_progress then "Draft" else empty end),\n    (if .has_conflicts then "Conflicts" else empty end),\n    (if .detailed_merge_status == "not_approved" then "Approval needed" else empty end),\n    ((.head_pipeline.status // .pipeline.status) | if . then "CI " + . else empty end)\n] | join(" \u00b7 ")),.additions,.deletions] ';
async function enrich(process, cwd, repo, items) {
    const ids = items.map((i) => i.number.slice(1)).filter((id) => /^\d+$/.test(id));
    if (!ids.length) return;
    const q =
        "query($path:ID!){project(fullPath:$path){mergeRequests(first:30,iids:" +
        JSON.stringify(ids) +
        "){nodes{iid diffStatsSummary{additions deletions} approvalsLeft approvedBy{nodes{username}}}}}}";
    let result;
    try {
        const raw = await provider.run(process, cwd, "glab", [
            "api",
            "graphql",
            "--hostname",
            repo.host,
            "-f",
            "query=" + q,
            "-f",
            "path=" + repo.path,
        ]);
        result = JSON.parse(raw);
    } catch {
        return;
    }
    for (const n of result?.data?.project?.mergeRequests?.nodes || []) {
        const item = items.find((i) => i.number === "!" + n.iid);
        if (!item) continue;
        if (n.diffStatsSummary) {
            item.additions = Number(n.diffStatsSummary.additions);
            item.deletions = Number(n.diffStatsSummary.deletions);
        }
        if (n.approvalsLeft === 0 && n.approvedBy?.nodes?.length)
            item.status = item.status ? item.status + " · Approved" : "Approved";
    }
}
async function fetch(process, cwd, repo, filter, cursor) {
    const gh = repo.host === "github.com";
    let args;
    if (gh) {
        const qualifier = filter === "Authored" ? " author:@me" : filter === "Reviewing" ? " review-requested:@me" : "";
        args = [
            "api",
            "graphql",
            "--hostname",
            repo.host,
            "-f",
            "query=" + query,
            "-f",
            "search=repo:" + repo.path + " is:pr is:open sort:updated-desc" + qualifier,
            "--jq",
            ghRows + encode + ")",
        ];
        if (cursor) args.push("-f", "after=" + cursor);
    } else {
        args = [
            "mr",
            "list",
            "-R",
            "https://" + repo.host + "/" + repo.path,
            "--order",
            "updated_at",
            "--sort",
            "desc",
            "--page",
            cursor || "1",
            "--per-page",
            "30",
            "--output",
            "json",
            "--jq",
            glRows + encode,
        ];
        if (filter !== "All") args.push(filter === "Authored" ? "--author" : "--reviewer", "@me");
    }
    const raw = await provider.run(process, cwd, gh ? "gh" : "glab", args);
    const page = { items: [] };
    for (const line of raw.split(/\r?\n/).filter(Boolean)) {
        const fields = line.replace(/^"(.*)"$/, "$1").split("|");
        if (fields[0] === "cursor") {
            page.cursor = fields[1];
            continue;
        }
        if (fields.length !== 7) throw new Error("Could not read the provider's request list.");
        const [url, title, number, author, status, added, removed] = fields.map((v) => decodeURIComponent(v));
        page.items.push({
            url,
            title,
            number: (gh ? "#" : "!") + number,
            author,
            status,
            additions: added === "" ? undefined : Number(added),
            deletions: removed === "" ? undefined : Number(removed),
        });
    }
    if (!gh) {
        await enrich(process, cwd, repo, page.items);
        if (page.items.length === 30) page.cursor = String(Number(cursor || "1") + 1);
    }
    return page;
}
module.exports = { fetch, repository: (process, cwd) => provider.remote(process, cwd, "origin") };
