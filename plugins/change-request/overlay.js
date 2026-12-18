// Contract calls pass plain values across plugin VMs. Keep a single cancellable read per
// window and notify Review through the existing contract when its ticket has a result.
const provider = require("./provider");
const idle = { kind: "idle" };

function step(state, event) {
    switch (event.kind) {
        case "begin": return [{ kind: "loading", job: event.job }, "start"];
        case "release": return [idle];
        case "spawn": return [{ kind: "running", job: state.job, child: event.child }];
        case "exit": return [{ kind: "loading", job: state.job }];
        case "finish": return [{ kind: "complete", job: state.job, result: event.result }, "publish"];
        case "display": return [{ kind: "visible", job: state.job, request: event.request }];
        case "posted": return [{ kind: "posted", job: state.job }, "publish"];
    }
    return [state];
}

async function load(process, directory, expected) {
    const request = await provider.load(process, directory, expected.url, { optionalPatch: true });
    await provider.verify(process, directory, request, expected);
    const snapshot = provider.snapshot(request);
    const records = await require("./discussions").load(process, directory, request, snapshot, "overlay");
    // Keep source evidence in the records. The board owns its own patches and inventory.
    const { patches, inventory, ...metadata } = request;
    return { request: metadata, records };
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
        if (effect === "start") task.spawn(() => read(event.job));
        if (effect === "publish") publish();
    }
    async function read(job) {
        // Process.RunAsync cannot be cancelled. Expose the same interface to the providers
        // using a supervised process, and stop pagination even if cancellation races exit.
        const limit = 4 * 1024 * 1024;
        let remaining = limit;
        async function RunAsync(spec) {
            if (!current(job)) throw new Error("Review closed.");
            // A large optional patch cannot consume the budget for metadata and comments.
            const patch = spec.args[1] === "diff";
            let budget = patch ? limit : remaining;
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
            if (!patch) remaining = budget;
            return { ...exit, ok: exit.code === 0, stdout: stdout.join(""), stderr: stderr.join("") };
        }
        let result;
        try {
            result = { kind: "visible", data: await load({ RunAsync }, job.directory, job.request) };
        } catch (error) {
            result = { kind: "failed", message: String(error.message || error).slice(0, 1200) };
        }
        if (current(job)) dispatch({ kind: "finish", result });
    }
    const reset = () => dispatch({ kind: "release" });
    const post = require("./publish_comment").attach(ctx);
    sessions.RoutedChanged.Connect(reset);
    ctx.Disposing.Connect(reset);
    return {
        dropSession(sid) {
            if (state.job?.sid === sid) reset();
        },
        previewOverlay(sid, origin, request, snapshot, parent) {
            const session = sessions.Routed();
            if (session?.id !== sid) return false;
            post(sid, { origin, parent, request, fixture: snapshot || { files: [] }, active: () => sessions.Routed()?.id === sid });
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
        readOverlay(sid, request, ticket) {
            const session = sessions.Routed();
            if (!server.IsLocal() || session?.id !== sid || !request.url?.startsWith("https://")) return false;
            dispatch({ kind: "begin", job: { sid, request, ticket, serverId: session.serverId, directory: session.directory } });
            return true;
        },
        overlayResult(ticket) {
            if (state.job?.ticket !== ticket || !current(state.job)) return null;
            if (state.kind === "posted") return { kind: "posted" };
            if (state.kind !== "complete") return { kind: "loading" };
            const result = state.result;
            if (result.kind === "visible") dispatch({ kind: "display", request: result.data.request });
            else reset();
            return result;
        },
        releaseOverlay(ticket) {
            if (state.job?.ticket === ticket) reset();
        },
    };
}
module.exports = { attach };
