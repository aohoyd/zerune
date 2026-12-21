# Zsh has no --init-file. Bootstrap in a private directory on the PTY host, then restore
# the user's startup directory before loading their aliases, history and prompt.
dir=$(command mktemp -d "${TMPDIR:-/tmp}/zerune.XXXXXXXX") || exec "$0" -i
export __zerune_zdotdir=${ZDOTDIR-}
export ZDOTDIR=$dir
cat > "$dir/.zshrc" <<'ZERUNE_ZSH'
__zerune_init=${(%):-%x}
if [[ -n $__zerune_zdotdir ]]; then
    export ZDOTDIR=$__zerune_zdotdir
else
    unset ZDOTDIR
fi
unset __zerune_zdotdir
if [[ $__zerune_init == */zerune.????????/.zshrc ]]; then
    # macOS /etc/zshrc derives HISTFILE from ZDOTDIR before this file runs.
    if [[ ${HISTFILE-} == "${__zerune_init:h}/.zsh_history" ]]; then
        HISTFILE=${ZDOTDIR:-$HOME}/.zsh_history
    fi
    command rm -f -- "$__zerune_init"
    command rmdir -- "${__zerune_init:h}"
fi
unset __zerune_init
[[ -r ${ZDOTDIR:-$HOME}/.zshenv ]] && source "${ZDOTDIR:-$HOME}/.zshenv"
[[ -r ${ZDOTDIR:-$HOME}/.zshrc ]] && source "${ZDOTDIR:-$HOME}/.zshrc"

__zerune_prompt() {
    local code=$?
    printf '\e]133;D;%s;z\a\e]133;A;z\a' "$code"
}
__zerune_start() {
    local encoded=$(printf %s "$1" | command base64 | command tr -d '\r\n')
    printf '\e]133;C;z=%s\a' "$encoded"
}
# The partial-line indicator prints before precmd, including after printf without LF.
PROMPT_EOL_MARK=$'%{\e]133;E;z\a%}'"${PROMPT_EOL_MARK-%B%S%#%s%b}"
precmd_functions=(__zerune_prompt "${precmd_functions[@]}")
preexec_functions+=("__zerune_start")
ZERUNE_ZSH
exec "$0" -i
