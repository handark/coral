# Coral shell integration for zsh.
#
# Marks prompts and commands so Coral can show each command as a block with
# its exit code and duration:
#   OSC 133 A     prompt start (precmd)
#   OSC 133 C     command submitted (preexec)
#   OSC 133 D;n   command finished with exit code n (precmd)
#   OSC 7         current folder
#   OSC 7777      Coral's own key=value channel: cmd, dur_ms, and path and
#                 names (aliases, functions, builtins) when they change, so
#                 the editor can underline commands that do not exist
#
# It never edits your dotfiles. Opt out with `shell_integration = false` in
# Coral's config, or source this file by hand (e.g. over SSH).

[[ -o interactive ]] || builtin return 0
(( ${+_coral_loaded} )) && builtin return 0
builtin typeset -g _coral_loaded=1
builtin unset CORAL_INTEGRATION

builtin zmodload zsh/datetime 2>/dev/null
builtin autoload -Uz add-zsh-hook

# 0: nothing yet, 1: at the prompt, 2: a command is running.
builtin typeset -gi _coral_state=0
builtin typeset -gF _coral_start=0

# Sends OSC 7777;key=value with \ and newlines escaped and other control
# characters removed, so a command can never break out of the sequence.
_coral_meta() {
  builtin local v="$2"
  v=${v//\\/\\\\}
  v=${v//$'\n'/\\n}
  v=${v//[[:cntrl:]]/}
  builtin print -rn -- $'\e]7777;'"$1=$v"$'\a'
}

_coral_report_cwd() {
  # Percent-encode what a file:// URL cannot hold as is.
  builtin local p="$PWD" out="" c i
  for (( i = 1; i <= ${#p}; i++ )); do
    c=${p[i]}
    case $c in
      [A-Za-z0-9/._~-]) out+=$c ;;
      *) out+=$(builtin printf '%%%02X' "'$c") ;;
    esac
  done
  builtin print -rn -- $'\e]7;file://'"${HOST}${out}"$'\a'
}

builtin typeset -g _coral_names_sig=""

# Tells Coral what can run here. Only sent when something changed.
_coral_report_names() {
  builtin local sig="$PATH|${#aliases}|${#functions}|${#builtins}"
  [[ $sig == $_coral_names_sig ]] && builtin return
  _coral_names_sig=$sig
  _coral_meta path "$PATH"
  builtin local -a names
  names=(${(k)aliases} ${(k)functions:#_*} ${(k)builtins} ${(k)reswords})
  _coral_meta names "${(j: :)names}"
}

_coral_precmd() {
  builtin local ret=$?
  if (( _coral_state == 2 )); then
    builtin local ms=$(( (EPOCHREALTIME - _coral_start) * 1000 ))
    _coral_meta dur_ms "${ms%.*}"
    builtin print -rn -- $'\e]133;D;'"$ret"$'\a'
  fi
  _coral_state=1
  _coral_report_cwd
  _coral_report_names
  # The prompt starts here. Printed now rather than put in PS1, so prompt
  # frameworks that rebuild PS1 on every prompt (powerlevel10k, starship)
  # cannot drop it.
  builtin print -rn -- $'\e]133;A\a'
}

_coral_preexec() {
  _coral_meta cmd "$1"
  builtin print -rn -- $'\e]133;C\a'
  _coral_start=$EPOCHREALTIME
  _coral_state=2
}

add-zsh-hook precmd _coral_precmd
add-zsh-hook preexec _coral_preexec
