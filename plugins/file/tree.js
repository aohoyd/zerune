// ui.fileTree receives the filter as a prop, so no SetFilter state needs
// closing. Reuse the routed tree to avoid repeating Workspace.OpenTree.
function attach(workspace) {
    let current;
    return (sid, directory) => {
        if (current?.sid !== sid || current?.tree.Root !== directory) {
            current = { sid, tree: workspace.OpenTree(directory) };
        }
        return current.tree;
    };
}

module.exports = { attach };
