// Match the native branch provider when Rune inherits a Git hook's checkout environment.
const unsetEnv = ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR", "GIT_INDEX_FILE", "GIT_EXTERNAL_DIFF"];

module.exports = (process, cwd, args, timeout) =>
    process.RunAsync({ program: "git", cwd, args, timeout, unsetEnv });
