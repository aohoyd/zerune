// Files and Review share the native tree handle limit. Keep the workspace
// handle for the current session across renders and filter submissions.
// As in packages/desktop/plugins/file/panel.js, Version() tracks row changes.
function attach(ctx, workspace) {
    let current;
    ctx.Disposing.Connect(() => current?.tree.Close());
    return (sid, directory) => {
        if (current && current.sid === sid && current.tree.Root === directory) return current.tree;
        const tree = workspace.OpenTree(directory);
        current?.tree.Close();
        current = { sid, tree };
        return tree;
    };
}

module.exports = { attach };
