const runCheckoutGit = require("./checkout_git");
// The official list in packages/gui-plugins/src/review/model.ts offers the server default.
// A native review can compare any ref already present on the session's own checkout.
async function discover(ctx, doc, sid, request) {
    const sessions = ctx.GetService("Sessions");
    const current = sessions.Routed();
    if (!doc.HasBranchBases() || current?.id !== sid || !current.directory) return null;
    const directory = current.directory;
    const process = ctx.GetService("Process");
    async function git(args) {
        const reply = await runCheckoutGit(process, directory, args, 10);
        if (!reply.ok) throw new Error(reply.error || reply.stderr || "Could not read branches.");
        return reply.stdout.replace(/[\r\n]+$/, "");
    }
    const checkout = await git(["rev-parse", "--path-format=absolute", "--git-common-dir", "--show-toplevel"]);
    const [repository, root] = checkout.split(/\r?\n/);
    const output = await git(["for-each-ref", "--count=8193", "--format=%(refname)%09%(HEAD)%09%(symref)%09%(upstream:remotename)", "refs/heads", "refs/remotes"]);
    // Resolve a known request target against the target repository's remote, including fork PRs.
    let targetRef = null;
    if (request?.open && request.directory === directory && request.baseBranch) {
        const remotes = await git(["remote", "-v"]);
        const target = request.url.split("://")[1]?.split("/")[0] + "/" + request.target;
        for (const row of remotes.split("\n")) {
            const match = /^(\S+)\s+(\S+)\s+\(fetch\)$/.exec(row);
            if (!match) continue;
            const address = match[2].replace(/^(?:https?|ssh|git):\/\//, "").replace(/^[^/@]+@/, "")
                .replace(/^([^/:]+):(?=[^/])/, "$1/").replace(/\.git\/?$/, "").replace(/\/$/, "");
            if (address === target) { targetRef = "refs/remotes/" + match[1] + "/" + request.baseBranch; break; }
        }
    }
    const owner = sessions.Routed();
    if (!doc.HasBranchBases() || owner?.id !== sid || owner.serverId !== current.serverId || owner.directory !== directory) return null;
    const refs = [], defaults = new Map();
    let branch = null, remote = null;
    for (const row of output.split("\n")) {
        const [ref, head, target, upstream] = row.replace(/\r$/, "").split("\t");
        if (!ref) continue;
        if (head === "*") {
            branch = ref;
            remote = upstream || null;
        }
        if (target) {
            if (ref.startsWith("refs/remotes/") && ref.endsWith("/HEAD"))
                defaults.set(ref.slice(13, -5), target);
        } else refs.push(ref);
    }
    if (output.split("\n").length > 8192) throw new Error("Too many branches to list (limit 8192).");
    const candidate = defaults.get(remote) || defaults.get("origin") || (defaults.size === 1 && Array.from(defaults.values())[0]);
    const currentName = branch?.slice("refs/heads/".length);
    const defaultName = candidate && candidate.slice("refs/remotes/".length).split("/").slice(1).join("/");
    const defaultRef = candidate && defaultName !== currentName && refs.includes(candidate) ? candidate : null;
    const requestRef = request?.headBranch === currentName && refs.includes(targetRef) ? targetRef : null;
    const detached = !branch && refs.length ? await git(["rev-parse", "--verify", "HEAD"]).catch(() => null) : null;
    return { repository, root, branch, detached, remote, refs, defaultRef, requestRef };
}
module.exports = { discover };
