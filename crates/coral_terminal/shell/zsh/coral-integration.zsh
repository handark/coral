# Coral shell integration for zsh.
#
# Marks prompts and commands so Coral can show each command as a block with
# its exit code and duration:
#   OSC 133 A     prompt start (precmd)
#   OSC 133 C     command submitted (preexec)
#   OSC 133 D;n   command finished with exit code n (precmd)
#   OSC 7         current folder
#   OSC 7777      Coral's own key=value channel: cmd, dur_ms, path and
#                 names (aliases, functions, builtins) when they change, so
#                 the editor can underline commands that do not exist, and
#                 remote (user@host) in shells reached over ssh
#
# It never edits your dotfiles. Opt out with `shell_integration = false` in
# Coral's config.
#
# `ssh host` is wrapped so the shell on the other side loads this too (or
# the bash version): it goes over in the ssh command itself, into a
# temporary folder that is removed as soon as the shell has read it.

[[ -o interactive ]] || builtin return 0
(( ${+_coral_loaded} )) && builtin return 0
builtin typeset -g _coral_loaded=1
builtin unset CORAL_INTEGRATION
# The folder this file lives in, for the ssh bootstrap next to it.
builtin typeset -g _coral_dir=${${(%):-%x}:A:h}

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
  # Empty locally, so Coral knows when an ssh session has ended.
  _coral_meta remote "${CORAL_REMOTE:+${USER:-$(id -un)}@${HOST%%.*}}"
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

# ---- ssh ----------------------------------------------------------------

# True when the arguments are a plain interactive login: one destination,
# no remote command, nothing that makes ssh skip the shell (-N, -T, -W...).
_coral_ssh_plain() {
  builtin local -a v; v=("$@")
  builtin local -i i=1 j n=$#
  builtin local a c
  while (( i <= n )); do
    a=$v[i]
    [[ $a == -- ]] && { (( i++ )); break; }
    [[ $a == -?* ]] || break
    for (( j = 2; j <= $#a; j++ )); do
      c=$a[j]
      case $c in
        [NTfGVsWOQ]) builtin return 1 ;;
        [BbcDEeFIiJLlmopPRSw])
          (( j == $#a )) && (( i++ ))
          break ;;
      esac
    done
    (( i++ ))
  done
  (( i == n ))
}

if [[ -z ${CORAL_REMOTE-} && ${CORAL_SSH-1} != 0 ]]; then
  ssh() {
    builtin local boot=$_coral_dir/ssh-bootstrap.sh
    # A RemoteCommand in ~/.ssh/config cannot be combined with ours.
    if [[ -r $boot ]] && _coral_ssh_plain "$@" &&
      ! command ssh -G "$@" 2>/dev/null | command grep -qi '^remotecommand '; then
      command ssh -t "$@" "$(<$boot)"
    else
      command ssh "$@"
    fi
  }
fi

# Shells started over ssh load this from a temporary folder: remove it.
if [[ -n ${CORAL_REMOTE_DIR-} && $CORAL_REMOTE_DIR == */coral.* ]]; then
  command rm -rf -- "$CORAL_REMOTE_DIR"
fi
builtin unset CORAL_REMOTE_DIR
