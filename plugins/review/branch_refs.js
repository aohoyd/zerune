// Match request targets only against the repository and source branch they describe.
async function discover(ctx, doc, sid, request) {
    const sessions = ctx.GetService("Sessions");
    const current = sessions.Routed();
    if (!doc.HasBranchBases() || current?.id !== sid || !current.directory) return null;
    const known = request?.open && request.directory === current.directory && request.baseBranch;
    const target = known ? request.url.split("://")[1]?.split("/")[0] + "/" + request.target : undefined;
    const info = await doc.CheckoutAsync(true, target);
    const owner = sessions.Routed();
    if (!info || owner?.id !== sid || owner.serverId !== current.serverId || owner.directory !== current.directory) return null;
    const candidate = known && info.targetRemote && "refs/remotes/" + info.targetRemote + "/" + request.baseBranch;
    info.requestRef = candidate && request.headBranch === info.branch?.slice("refs/heads/".length) && info.refs.includes(candidate) ? candidate : null;
    return info;
}
module.exports = { discover };
