const comparison = require("./snapshot");
const env = { GH_PROMPT_DISABLED: "1", GIT_TERMINAL_PROMPT: "0", NO_COLOR: "1" };
async function run(process, cwd, program, args, branchLookup, limit) {
    const out = await process.RunAsync({ program, args, cwd, timeout: 45, env });
    if (limit && out.stdout.length + out.stderr.length > limit) throw new Error("Request data exceeds the review limit.");
    if (out.ok) return out.stdout;
    if (branchLookup && /no (pull requests found|merge request)/i.test(out.stderr))
        throw new Error("No request found for this branch. Paste a request URL.");
    throw new Error(
        program + ": " + (out.timedOut ? "Timed out" : out.error || out.stderr || "Command failed").slice(0, 1200),
    );
}
function repository(host, path) {
    if (
        !/^[\w.-]+(:\d+)?$/.test(host) ||
        !/^[\w.-]+\/[\w./-]+$/.test(path) ||
        path.split("/").some((part) => !part || part === "." || part === "..")
    )
        throw new Error("Unsupported repository address.");
    return { host: host.toLowerCase(), path };
}
function sameRepository(host, actual, expected) {
    // Repository paths parsed by address() are ASCII. Branch and file names are case-sensitive.
    return actual === expected || (host === "github.com" && typeof expected === "string" &&
        /^[\x00-\x7f]+$/.test(actual) && /^[\x00-\x7f]+$/.test(expected) && actual.toLowerCase() === expected.toLowerCase());
}
function address(url) {
    const gh = /^https:\/\/github\.com\/([\w.-]+\/[\w.-]+)\/pull\/(\d+)\/?$/.exec(url);
    if (gh) return [repository("github.com", gh[1]), gh[2]];
    const gl = /^https:\/\/([^/]+)\/(.+)\/-\/merge_requests\/(\d+)\/?$/.exec(url);
    if (gl) return [repository(gl[1], gl[2]), gl[3]];
    throw new Error("Enter a GitHub pull request or GitLab merge request URL.");
}
async function remote(process, cwd, name) {
    const url = (await run(process, cwd, "git", ["remote", "get-url", "--", name])).trim();
    const m = /^(https?|ssh):\/\/([^/]+)\/(.+)$/.exec(url);
    const scp = /^[^@]+@([^:]+):(.+)$/.exec(url);
    if (!m && !scp) throw new Error("Unsupported repository address.");
    let host = m ? m[2].replace(/^.*@/, "") : scp[1];
    if (m && m[1] === "ssh") host = host.replace(/:\d+$/, "");
    const repo = repository(host, (m ? m[3] : scp[2]).replace(/\/$/, "").replace(/\.git$/, ""));
    if (repo.host !== "github.com" && repo.host !== "gitlab.com")
        await run(process, cwd, "glab", ["auth", "status", "--hostname", repo.host]);
    return repo;
}
async function current(process, cwd, namedBranch) {
    const branch = namedBranch || (await run(process, cwd, "git", ["branch", "--show-current"])).trim();
    if (!branch) throw new Error("No current branch. Paste a request URL.");
    const name = (
        await run(process, cwd, "git", ["for-each-ref", "--format=%(upstream:remotename)", "refs/heads/" + branch])
    ).trim();
    return [await remote(process, cwd, name || "origin"), branch];
}
async function metadata(process, cwd, repo, selector, branchLookup, currentBranch = false, optionalPatch = false, overview = false) {
    const gh = repo.host === "github.com";
    const args = gh
        ? [
              "pr",
              "view",
              "--json",
              "url,title,state,author,changedFiles,additions,deletions,headRepository,headRepositoryOwner,headRefName,headRefOid,baseRefName,baseRefOid",
          ]
        : ["mr", "view", "--output", "json"];
    if (gh && branchLookup) {
        // gh resolves the checkout's base repository, including branches tracking forks.
        if (!currentBranch) args.push("--", selector);
    } else args.push("-R", (gh ? "" : "https://") + repo.host + "/" + repo.path, "--", selector);
    let r;
    if (gh && overview) {
        args[3] += ",body,isDraft,reviewDecision";
        const detailed = args.slice();
        detailed[3] += ",statusCheckRollup";
        try {
            r = JSON.parse(await run(process, cwd, "gh", detailed, branchLookup));
        } catch {
            // Restricted tokens can read the patch without access to check runs.
        }
    }
    if (!r) r = JSON.parse(await run(process, cwd, gh ? "gh" : "glab", args, branchLookup));
    const url = gh ? r.url : r.web_url;
    const [target] = address(url);
    if (target.host !== repo.host) throw new Error("Provider returned a request on another host.");
    const head = gh ? r.headRefOid : r.diff_refs?.head_sha;
    const base = gh ? r.baseRefOid : r.diff_refs?.base_sha;
    const revisions = head && base && /^[\da-f]+$/i.test(head) && /^[\da-f]+$/i.test(base);
    if (!revisions && !optionalPatch)
        throw new Error("The provider did not return review revisions. Refresh after the diff is prepared.");
    return {
        url,
        title: r.title,
        description: gh ? r.body : r.description,
        state: (r.state === "merged" || r.state === "MERGED") ? "merged" :
            !["opened", "OPEN"].includes(r.state) ? "closed" :
            (r.isDraft || r.draft || r.work_in_progress) ? "draft" : "open",
        reviewDecision: gh ? r.reviewDecision :
            r.detailed_merge_status === "not_approved" || r.approvals_left > 0 ? "REVIEW_REQUIRED" :
            r.approved || (r.approvals_left === 0 && r.approved_by?.length) ? "APPROVED" : undefined,
        checks: gh ? (r.statusCheckRollup || []).map(c => ({
            name: c.name || c.context, status: c.conclusion || c.state || c.status,
        })) : [r.head_pipeline || r.pipeline].filter(Boolean).map(c => ({
            name: "CI", status: c.status,
        })),
        open: gh ? r.state === "OPEN" : r.state === "opened",
        author: gh ? r.author?.login : r.author?.username,
        source: gh
            ? (r.headRepositoryOwner?.login || "?") + "/" + (r.headRepository?.name || "?")
            : String(r.source_project_id),
        target: target.path,
        head: revisions ? head : null,
        base: revisions ? base : null,
        start: gh ? undefined : r.diff_refs?.start_sha,
        mergeRequestId: gh ? undefined : r.id,
        headBranch: gh ? r.headRefName : r.source_branch,
        baseBranch: gh ? r.baseRefName : r.target_branch,
        changedFiles: gh ? r.changedFiles : parseInt(r.changes_count, 10) || undefined,
        additions: gh ? r.additions : undefined,
        deletions: gh ? r.deletions : undefined,
        inventory: [],
        unavailableFiles: 0,
        patches: Object.create(null),
    };
}
async function load(process, cwd, url, options) {
    const byUrl = /^https?:\/\//i.test(url);
    const [repo, selector] = byUrl ? address(url) : await current(process, cwd, url);
    const r = await metadata(process, cwd, repo, selector, !byUrl, !url, options?.optionalPatch, options?.overview);
    const pin = options?.pin;
    // The provider diff endpoints follow the current request. Never substitute
    // that comparison for a saved revision which is no longer available.
    if (pin && (!sameRepository(repo.host, pin.url, r.url) || pin.head !== r.head || pin.base !== r.base))
        throw new Error("The pinned request revision is unavailable. Use Open PR or MR to review the latest revision.");
    if (!options?.optionalPatch) return loadPatch(process, cwd, r);
    if (!r.head || !r.base) return r;
    try {
        return await loadPatch(process, cwd, r);
    } catch (_) {
        // A missing or malformed patch must not hide a discussion. Discard partial files
        // and re-read metadata in case the revision changed while the patch was loading.
        return metadata(process, cwd, repo, selector, !byUrl, !url, true);
    }
}
async function revision(process, cwd, request) {
    const [repo, id] = address(request.url);
    const latest = await metadata(process, cwd, repo, id, false, false, false, true);
    if (!sameRepository(repo.host, latest.url, request.url))
        throw new Error("The provider returned a different request.");
    return latest;
}
async function loadPatch(process, cwd, r) {
    const [target, id] = address(r.url);
    const gh = target.host === "github.com";
    const raw = await run(
        process,
        cwd,
        gh ? "gh" : "glab",
        gh
            ? ["pr", "diff", r.url, "--color=never"]
            : ["mr", "diff", id, "--raw", "-R", "https://" + target.host + "/" + target.path],
    );
    const after = await metadata(process, cwd, target, id, false);
    if (after.changedFiles !== r.changedFiles || after.head !== r.head || after.base !== r.base || after.open !== r.open ||
        after.start !== r.start || after.mergeRequestId !== r.mergeRequestId ||
        !sameRepository(target.host, after.source, r.source) || !sameRepository(target.host, after.url, r.url) ||
        after.baseBranch !== r.baseBranch || after.headBranch !== r.headBranch)
        throw new Error("The request changed while loading. Open it again to review the latest revision.");
    return comparison.parse(r, raw);
}
async function verify(process, directory, request, expected) {
    const [repo] = address(request.url);
    if (!request.open || !sameRepository(repo.host, request.url, expected.url) ||
        !sameRepository(repo.host, repo.host + "/" + repo.path, expected.target) ||
        request.headBranch !== expected.headBranch || request.baseBranch !== expected.baseBranch)
        throw new Error("The request changed. Reopen the base picker.");
    let path = request.source;
    if (repo.host !== "github.com") {
        if (!/^[1-9]\d*$/.test(request.source)) throw new Error("Missing GitLab source project.");
        const project = JSON.parse(await run(process, directory, "glab",
            ["api", "--hostname", repo.host, "projects/" + request.source]));
        path = project.path_with_namespace;
    }
    if (!path || !sameRepository(repo.host, repo.host + "/" + path, expected.source))
        throw new Error("The source repository changed. Reopen the base picker.");
    // Keep the exact watcher URL as the publication and receipt key.
    request.url = expected.url;
}
module.exports = { run, remote, address, load, revision, snapshot: comparison.snapshot, verify, sameRepository };
