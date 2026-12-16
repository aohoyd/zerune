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
async function metadata(process, cwd, repo, selector, branchLookup, currentBranch = false, optionalPatch = false) {
    const gh = repo.host === "github.com";
    const args = gh
        ? [
              "pr",
              "view",
              "--json",
              "url,title,state,author,headRepository,headRepositoryOwner,headRefName,headRefOid,baseRefName,baseRefOid",
          ]
        : ["mr", "view", "--output", "json"];
    if (gh && branchLookup) {
        // gh resolves the checkout's base repository, including branches tracking forks.
        if (!currentBranch) args.push("--", selector);
    } else args.push("-R", (gh ? "" : "https://") + repo.host + "/" + repo.path, "--", selector);
    const r = JSON.parse(await run(process, cwd, gh ? "gh" : "glab", args, branchLookup));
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
        open: gh ? r.state === "OPEN" : r.state === "opened",
        author: gh ? r.author?.login : r.author?.username,
        source: gh
            ? (r.headRepositoryOwner?.login || "?") + "/" + (r.headRepository?.name || "?")
            : String(r.source_project_id),
        target: target.path,
        head: revisions ? head : null,
        base: revisions ? base : null,
        headBranch: gh ? r.headRefName : r.source_branch,
        baseBranch: gh ? r.baseRefName : r.target_branch,
        inventory: [],
        unavailableFiles: 0,
        patches: Object.create(null),
    };
}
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
function coordinates(patch) {
    const header = patch.split(/^@@ |^GIT binary patch/m)[0];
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
function snapshot(request) {
    return {
        url: request.url,
        base: request.base,
        head: request.head,
        files: request.inventory.map((file) => {
            const patch = request.patches[file.path];
            const { oldPath, newPath } = coordinates(patch);
            const hunks = [];
            for (const line of patch.split("\n")) {
                const h = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line);
                if (h) hunks.push([Number(h[1]), Number(h[2] ?? 1), Number(h[3]), Number(h[4] ?? 1)]);
            }
            return { oldPath, newPath, hunks };
        }),
    };
}
async function load(process, cwd, url, options) {
    const byUrl = /^https?:\/\//i.test(url);
    const [repo, selector] = byUrl ? address(url) : await current(process, cwd, url);
    const r = await metadata(process, cwd, repo, selector, !byUrl, !url, options?.optionalPatch);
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
    if (after.head !== r.head || after.base !== r.base || after.open !== r.open ||
        !sameRepository(target.host, after.source, r.source) || !sameRepository(target.host, after.url, r.url) ||
        after.baseBranch !== r.baseBranch || after.headBranch !== r.headBranch)
        throw new Error("The request changed while loading. Open it again to review the latest revision.");
    if (raw && !raw.startsWith("diff --git ")) throw new Error("Provider returned an unrecognized patch.");
    for (const patch of raw ? raw.split(/(?=^diff --git )/m) : []) {
        let path;
        try {
            path = coordinates(patch).path;
        } catch (err) {
            if (!(err instanceof URIError)) throw err;
            // A Git path may contain bytes the forge's JSON review coordinates cannot represent.
            r.unavailableFiles++;
            continue;
        }
        const start = patch.indexOf("\n@@ ");
        const lines = start < 0 ? [] : patch.slice(start).split("\n");
        const status = patch.includes("\nnew file mode ")
            ? "added"
            : patch.includes("\ndeleted file mode ")
              ? "deleted"
              : patch.includes("\nrename to ")
                ? "renamed"
                : "modified";
        r.inventory.push({
            path,
            status,
            added: lines.filter((l) => l.startsWith("+")).length,
            removed: lines.filter((l) => l.startsWith("-")).length,
        });
        r.patches[path] = patch;
    }
    return r;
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
module.exports = { run, remote, address, load, snapshot, verify, sameRepository };
