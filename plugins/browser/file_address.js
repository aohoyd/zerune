// packages/desktop/features/browser/src/preview.rs checks file URLs against the
// owning workspace and issues isolated preview grants. Keep that check in the host.
// Searching an explicit path (packages/gui-plugins/src/browser/address.ts) would
// disclose a local filename to the search provider.
const absolute = /^(?:[\\/]|[A-Za-z]:[\\/])/;
const relative = /^\.{1,2}[\\/]/;

function isFileAddress(text) {
    return absolute.test(text) || relative.test(text) || /^file:/i.test(text);
}

function resolve(input, sessions, sid) {
    let path = input.trim();
    if (relative.test(path)) {
        const session = sid != null ? sessions.Get(sid) : sessions.Routed();
        // Fail through the usual workspace refusal if the session has no local root.
        if (!session || !absolute.test(session.directory)) return "file:///";
        path = session.directory.replace(/[\\/]+$/, "") + "/" + path;
    }
    if (!absolute.test(path)) return input;

    // Raw paths contain literal %, # and ?. Only explicit file URLs have URL suffixes.
    path = path.replace(/\\/g, "/");
    const drive = /^[A-Za-z]:\//.test(path);
    const prefix = drive ? "file:///" + path.slice(0, 2) : "file://";
    const rest = drive ? path.slice(2) : path;
    return prefix + rest.split("/").map(encodeURIComponent).join("/");
}

module.exports = { isFileAddress, resolve };
