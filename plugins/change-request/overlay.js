// Contract calls pass plain values across plugin VMs. Keep a single cancellable read per
// window and notify Review through the existing contract when its ticket has a result.
const provider = require("./provider");
const idle = { kind: "idle" };

function step(state, event) {
    switch (event.kind) {
        case "begin": return [{ kind: "loading", job: event.job }, event.identify ? "identify" : "start"];
        case "continue": return [{ kind: "loading", job: state.job }, "continue"];
        case "release": return [idle];
        case "spawn": return [{ kind: "running", job: state.job, child: event.child }];
        case "exit": return [{ kind: "loading", job: state.job }];
        case "finish": return [{ kind: "complete", job: state.job, result: event.result }, "publish"];
        case "display": return [{ kind: "visible", job: state.job, request: event.request }];
        case "posted": return [{ kind: "posted", job: state.job }, "publish"];
    }
    return [state];
}

async function load(process, directory, expected, account) {
    const request = await provider.load(process, directory, expected.url, { optionalPatch: true });
    await provider.verify(process, directory, request, expected);
    const snapshot = provider.snapshot(request);
    const records = await require("./discussions").load(process, directory, request, snapshot, "overlay");
    // Keep source evidence in the records. The board owns its own patches and inventory.
    const { patches, inventory, ...metadata } = request;
    return { request: metadata, account, records };
}

function attach(ctx, publish, reviewingGit) {
    const sessions = ctx.GetService("Sessions"), server = ctx.GetService("Server");
    const process = ctx.GetService("Process");
    let state = idle;
    function current(job) {
        const session = sessions.Routed();
        return state.job === job && server.IsLocal() && session?.id === job.sid &&
            session.serverId === job.serverId && session.directory === job.directory;
    }
    function dispatch(event) {
        const old = state;
        const [next, effect] = step(old, event);
        state = next;
        if (old.kind === "running" && old.job !== next.job) old.child.Kill();
        if (effect === "start" || effect === "identify" || effect === "continue")
            task.spawn(() => read(next.job, effect, old.result));
        if (effect === "publish") publish();
    }
    async function read(job, phase, verified) {
        // Process.RunAsync cannot be cancelled. Expose the same interface to the providers
        // using a supervised process, and stop pagination even if cancellation races exit.
        const limit = 4 * 1024 * 1024;
        let remaining = limit;
        async function RunAsync(spec) {
            if (!current(job)) throw new Error("Review closed.");
            // A large optional patch cannot consume the budget for metadata and comments.
            const patch = spec.args[1] === "diff";
            const identity = spec.args[0] === "api" && spec.args[3] === "user";
            let budget = identity ? 64 * 1024 : patch ? limit : remaining;
            const child = process.Spawn(spec);
            dispatch({ kind: "spawn", child });
            const stdout = [], stderr = [];
            const output = child.Output.Connect((stream, chunk) => {
                if (budget < 0) return;
                budget -= chunk.length;
                if (budget < 0) child.Kill();
                else (stream === "stderr" ? stderr : stdout).push(chunk);
            });
            const exit = await child.WaitAsync();
            output.Disconnect();
            if (!current(job)) throw new Error("Review closed.");
            dispatch({ kind: "exit" });
            if (budget < 0) throw new Error("Request data exceeds the review limit.");
            if (!patch && !identity) remaining = budget;
            return { ...exit, ok: exit.code === 0, stdout: stdout.join(""), stderr: stderr.join("") };
        }
        // Public discussions remain readable if the CLI cannot identify the viewer.
        const identify = () => require("./drafts").account({ RunAsync }, job.directory, job.request).catch(() => null);
        const account = phase === "continue" ? verified.account : await identify();
        if (!current(job)) return;
        let result, pending;
        try {
            // A staged review may have been submitted outside Zerune. Only a
            // newly verified receipt invalidates the fresh discussion cache.
            const recovery = account && phase !== "continue" ?
                await reconcile(job, account).catch(() => null) : null;
            if (!current(job)) return;
            pending = phase === "continue" ? verified.pending : recovery?.pending;
            if (phase === "identify") {
                if (!recovery) return dispatch({ kind: "finish", result: { kind: "identified", account, pending } });
                result = { kind: "identified", account, pending, posted: recovery.posted };
            } else {
                const data = await load({ RunAsync }, job.directory, job.request, account);
                result = { kind: "visible", data: { ...data, pending } };
            }
        } catch (error) {
            result = { kind: "failed", account, pending, message: String(error.message || error).slice(0, 1200) };
        }
        // Each page launches a new CLI process. A switch also invalidates the
        // last good data that Review normally keeps on a failed refresh.
        if (!current(job)) return;
        const after = await identify();
        if (after?.host !== account?.host || after?.id !== account?.id) result = { kind: "accountChanged" };
        if (current(job)) dispatch({ kind: "finish", result });
    }
    async function reconcile(job, account) {
        const owner = {...job, active: () => current(job) && reviewingGit(job.sid),
            tr: key => ctx.GetService("I18n").T("publish." + key)};
        const view = {request: job.request, account};
        const outstanding = row => row.kind === "staged" || row.kind === "uncertain";
        const saved = await require("./branch_batch").status(ctx, owner, view);
        if (!owner.active() || !saved.length) return null;
        const waiting = new Set(saved.filter(outstanding).map(row => row.id));
        const after = job.reconciled || !waiting.size ? saved :
            await require("./branch_delivery").recover(ctx, owner, view).catch(() => saved);
        return {posted: saved.some(row => row.restored) ||
                after.some(row => row.kind === "posted" && waiting.has(row.id)),
            pending: after.filter(row => (outstanding(row) || row.kind === "busy") &&
                !/^forge-(new|reply)-/.test(row.sourceId)).map(row => [row.sourceId, row.kind])};
    }
    const reset = () => dispatch({ kind: "release" });
    const post = require("./publish_comment").attach(ctx);
    const {dropPost, preparedPost, ...publication} = require("./branch_publication").attach(ctx, publish, reviewingGit);
    const {dropChecklist, ...checklist} = require("./branch_checklist").attach(ctx, publish, reviewingGit, preparedPost);
    sessions.RoutedChanged.Connect(reset);
    ctx.Disposing.Connect(reset);
    return {
        ...publication,
        ...checklist,
        dropSession(sid) {
            dropPost(sid);
            dropChecklist(sid);
            if (state.job?.sid === sid) reset();
        },
        previewOverlay(sid, origin, request, snapshot, parent) {
            const session = sessions.Routed();
            if (session?.id !== sid) return false;
            post(sid, { origin, parent, request, fixture: snapshot || { files: [] }, active: () => sessions.Routed()?.id === sid });
            return true;
        },
        publishLocal(sid, origin, expected, preview) {
            const session = sessions.Routed();
            if (!server.IsLocal() || session?.id !== sid || origin.threadId || !expected.url?.startsWith("https://") ||
                !preview?.account || preview.request?.url !== expected.url)
                return false;
            const active = () => {
                const now = sessions.Routed();
                return now?.id === sid && now.serverId === session.serverId && now.directory === session.directory &&
                    server.IsLocal() && reviewingGit(sid);
            };
            if (!active()) return false;
            post(sid, { origin, expected, active, request: preview.request, account: preview.account,
                posted() {
                    if (active() && state.kind === "visible" && state.job.sid === sid && state.request.url === expected.url)
                        dispatch({ kind: "posted" });
                },
            });
            return true;
        },
        publishOverlay(sid, ticket, origin, parent) {
            const { job, request } = state;
            if (state.kind !== "visible" || job.sid !== sid || job.ticket !== ticket || !current(job)) return false;
            const active = () => state.kind === "visible" && current(job) && reviewingGit(sid);
            post(sid, { origin, parent, request, expected: job.request, active,
                posted() { if (active()) dispatch({ kind: "posted" }); },
            });
            return true;
        },
        readOverlay(sid, request, ticket, identify, reconciled) {
            const session = sessions.Routed();
            if (!server.IsLocal() || session?.id !== sid || !request.url?.startsWith("https://")) return false;
            dispatch({ kind: "begin", identify, job: { sid, request, ticket, reconciled,
                serverId: session.serverId, directory: session.directory } });
            return true;
        },
        resumeOverlay(ticket, request) {
            const { job, result } = state;
            if (state.kind !== "complete" || result.kind !== "identified" ||
                job.ticket !== ticket || !current(job)) return false;
            if (!request) dispatch({ kind: "continue" });
            else {
                if (!result.account || request.url !== job.request.url) return false;
                // Pin the displayed revision only. publish_comment.load rechecks
                // the live request and its source before a write, including replies.
                const { url, head, base, source } = request;
                dispatch({ kind: "display", request: { url, head, base, source } });
            }
            return true;
        },
        overlayResult(ticket) {
            if (state.job?.ticket !== ticket || !current(state.job)) return null;
            if (state.kind === "posted") return { kind: "posted" };
            if (state.kind !== "complete") return { kind: "loading" };
            const result = state.result;
            if (result.kind === "visible") dispatch({ kind: "display", request: result.data.request });
            else if (result.kind !== "identified") reset();
            return result;
        },
        releaseOverlay(ticket) {
            if (state.job?.ticket === ticket) reset();
        },
    };
}
module.exports = { attach };
