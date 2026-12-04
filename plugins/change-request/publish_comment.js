const forge = require("./post");
function attach(ctx) {
    const comments = ctx.GetService("Comments"),
        sessions = ctx.GetService("Sessions"),
        server = ctx.GetService("Server");
    const process = ctx.GetService("Process"),
        dialog = ctx.GetService("Dialog"),
        toast = ctx.GetService("Toast");
    const system = ctx.GetService("System"),
        i18n = ctx.GetService("I18n");
    const tr = (key) => i18n.T("publish." + key);
    async function post(record, cwd) {
        const state = record.publication;
        if (state.kind === "posted") {
            system.OpenExternal(state.url);
            return;
        }
        const id = record.id,
            target = forge.target(record.snapshot.review.url),
            p = record.placement;
        let place = tr("general");
        if (p.kind === "inline") {
            const lines = p.startLine === p.endLine ? p.startLine : p.startLine + "–" + p.endLine;
            place = (p.side === "old" ? p.oldPath : p.newPath) + ":" + lines + " · " + tr(p.side);
        }
        const body = await dialog.PromptAsync({
            multiline: true,
            title: tr("preview"),
            body: target.url + "\n" + place,
            initial: state.body || record.body,
            confirmLabel: tr("post"),
        });
        if (!body?.trim() || !comments.ReviewPublication(id, "preview", body)) return;
        let existing = await forge.reconcile(process, cwd, target, id, false);
        if (!existing && p.kind === "inline") existing = await forge.reconcile(process, cwd, target, id, true);
        let url = existing;
        if (!url) {
            const at = p.kind === "inline" ? await forge.anchor(process, cwd, target, record) : null;
            if (
                p.kind === "inline" &&
                !at &&
                !(await dialog.ConfirmAsync({
                    title: tr("stale"),
                    body: target.url + "\n" + tr("staleBody"),
                    confirmLabel: tr("asGeneral"),
                }))
            )
                return;
            if (!comments.ReviewPublication(id, "submit", body, !!at)) return;
            try {
                url = await forge.send(process, cwd, target, record, body, at);
            } catch (err) {
                comments.ReviewPublication(id, "uncertain");
                throw err;
            }
        }
        comments.ReviewPublication(id, "posted", url);
        toast.Success(tr("published"), target.url);
    }
    return (sid, input) => {
        const session = sessions.Routed();
        if (!server.IsLocal() || session?.id !== sid) return;
        const record = comments.ReviewPublication(input.id, "claim");
        if (!record) return;
        task.spawn(async () => {
            try {
                await post(record, session.directory);
            } catch (err) {
                toast.Error(tr("failed"), String(err));
            } finally {
                comments.ReviewPublication(input.id, "release");
            }
        });
    };
}
module.exports = { attach };
