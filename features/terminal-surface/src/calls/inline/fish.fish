# Installed after config.fish. The event argument is the accepted command after editing.
function __zerune_prompt --on-event fish_prompt
    printf '\e]133;A;z\a'
end
function __zerune_start --on-event fish_preexec
    set -l command (printf %s "$argv[1]" | command base64 | string join '')
    printf '\e]133;C;z=%s\a' "$command"
end
function __zerune_done --on-event fish_postexec
    printf '\e]133;D;%s;z\a' $status
end
