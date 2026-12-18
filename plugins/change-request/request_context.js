// Rune fills both sides of each unchanged gap from the published head. Verify
// the gap against the merge base before handing it to the native viewer.
const post = require("./post");

function lines(text) {
    if (text == null || /[\0\ufffd]/.test(text)) throw new Error("Missing file text");
    const rows = text.replace(/\r\n/g, "\n").split("\n");
    if (rows[rows.length - 1] === "") rows.pop();
    if (rows.length > 10000) throw new Error("Source exceeds the document limit");
    return rows;
}

function verify(before, after, patch) {
    const left = lines(before), right = lines(after);
    let old = 0, next = 0;
    function gap(a, b) {
        if (a > left.length || b > right.length || a < old || b < next || a - old !== b - next)
            throw new Error("Mismatched source lines");
        while (old < a) {
            if (left[old++] !== right[next++]) throw new Error("Mismatched unchanged lines");
        }
    }
    for (const row of patch.slice(patch.indexOf("\n@@ ") + 1).split("\n")) {
        const h = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(row);
        if (h) {
            gap(Number(h[1]) - (h[2] === "0" ? 0 : 1), Number(h[3]) - (h[4] === "0" ? 0 : 1));
        } else if (/^[ +-]/.test(row)) {
            const text = row.slice(1).replace(/\r$/, "");
            if (row[0] !== "+" && left[old++] !== text) throw new Error("Mismatched base");
            if (row[0] !== "-" && right[next++] !== text) throw new Error("Mismatched head");
        }
    }
    gap(left.length, right.length);
}

const idle = { kind: "idle" };
function step(state, event) {
    switch (event.kind) {
        case "begin": return [{ kind: "loading", job: event.job }, "read"];
        case "complete":
            if (state.kind === "loading" && state.job === event.job)
                return [{ kind: "complete", job: event.job, result: event.result }, "notify"];
            break;
        case "cancel": return [idle];
    }
    return [state];
}

function attach(process, entry, publish) {
    let state = idle;
    const { request } = entry.state;
    let base;
    function dispatch(event) {
        const [next, effect] = step(state, event);
        if (state.job && state.job !== next.job) state.job.reader.cancel();
        state = next;
        if (effect === "notify") publish();
        if (effect === "read") task.spawn(async () => {
            const { job } = next;
            const { reader, file } = job, cwd = entry.directory;
            let result;
            try {
                if (!base) base = await post.oldSource(reader, cwd, request);
                const before = await post.published(reader, cwd, request, { side: "old", path: file.oldPath }, base);
                const after = await post.published(reader, cwd, request, { side: "new", path: file.newPath });
                verify(before, after, request.patches[file.path]);
                result = { kind: "ready", text: after };
            } catch (_) {
                result = { kind: "unavailable" };
            }
            dispatch({ kind: "complete", job, result });
        });
    }
    return {
        read(ticket, path) {
            const file = request.inventory.find(f => f.path === path);
            if (!file || file.reason || !["renamed", "modified"].includes(file.status)) return false;
            const job = { ticket, file, reader: require("./detail").reader(process, () => state.job === job) };
            dispatch({ kind: "begin", job });
            return true;
        },
        result(ticket) {
            if (state.job?.ticket !== ticket) return { kind: "unavailable" };
            if (state.kind !== "complete") return { kind: "loading" };
            const { result } = state;
            dispatch({ kind: "cancel" });
            return result;
        },
        cancel(ticket) {
            if (!ticket || state.job?.ticket === ticket) dispatch({ kind: "cancel" });
        },
    };
}

module.exports = { attach };
