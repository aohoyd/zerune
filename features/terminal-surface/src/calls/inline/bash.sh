# Inline terminals install their own OSC 133 hooks after the user profile.
if [ -n "$OC_LOGIN" ]; then
  unset OC_LOGIN
  [ -r /etc/profile ] && . /etc/profile
  for __oc_f in ~/.bash_profile ~/.bash_login ~/.profile; do
    [ -r "$__oc_f" ] && { . "$__oc_f"; break; }
  done
  unset __oc_f
else
  [ -r ~/.bashrc ] && . ~/.bashrc
fi
PROMPT_COMMAND="__oc_prompt${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
__oc_prompt() {
  local code=$?
  printf '\e]133;D;%s;z\a\e]133;A;z\a' "$code"
}
__zerune_input_mark() {
  case "$PS1" in *'133;B;z'*) ;; *) PS1="$PS1"'\[\e]133;B;z\a\]' ;; esac
}
PROMPT_COMMAND="$PROMPT_COMMAND"$'\n''__zerune_input_mark'
# macOS ships Bash 3.2, which predates PS0. Mark the first command after each prompt.
if (( BASH_VERSINFO[0] < 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] < 4) )); then
  __zerune_before() {
    if [ "$BASH_COMMAND" = __oc_prompt ]; then
      __zerune_phase=prompt
    elif [ "${__zerune_phase-}" = ready ]; then
      __zerune_phase=running
      printf '\e]133;C;z=\a'
    fi
  }
  PROMPT_COMMAND="$PROMPT_COMMAND;__zerune_phase=ready"
  trap '__zerune_before' DEBUG
else
  PS0="${PS0:-}"$'\e]133;C;z=\a'
fi
