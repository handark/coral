# Coral shell integration for bash, the same marks as the zsh one:
#   OSC 133 A / C / D;n, OSC 7 for the folder, and OSC 7777 key=value for
#   cmd, dur_ms, path, names and remote.
# Coral loads it in shells it starts over `ssh`; it never edits your
# dotfiles. bash has no preexec hook, so a DEBUG trap marks the start of
# each command typed at the prompt.

[[ $- == *i* ]] || return 0
[[ -n ${_coral_loaded-} ]] && return 0
_coral_loaded=1

# 0: nothing yet, 1: at the prompt, 2: a command is running, 3: inside
# PROMPT_COMMAND.
_coral_state=0
_coral_start=0
_coral_names_sig=""

_coral_meta() {
  local v=$2
  v=${v//\\/\\\\}
  v=${v//$'\n'/\\n}
  v=${v//[[:cntrl:]]/}
  builtin printf '\e]7777;%s=%s\a' "$1" "$v"
}

_coral_now_ms() {
  if [[ -n ${EPOCHREALTIME-} ]]; then
    local t=${EPOCHREALTIME/,/.}
    builtin printf '%s' "$(( ${t%.*} * 1000 + 10#${t#*.} / 1000 ))"
  else
    builtin printf '%s' "$(( SECONDS * 1000 ))"
  fi
}

_coral_report_cwd() {
  local p=$PWD out="" c i
  for (( i = 0; i < ${#p}; i++ )); do
    c=${p:i:1}
    case $c in
      [A-Za-z0-9/._~-]) out+=$c ;;
      *) out+=$(builtin printf '%%%02X' "'$c") ;;
    esac
  done
  builtin printf '\e]7;file://%s%s\a' "${HOSTNAME-}" "$out"
}

_coral_report_names() {
  local sig="$PATH|$(builtin alias | wc -l)|$(builtin declare -F | wc -l)"
  [[ $sig == "$_coral_names_sig" ]] && return
  _coral_names_sig=$sig
  _coral_meta path "$PATH"
  local names
  names=$(builtin compgen -A alias -A function -A builtin -A keyword | grep -v '^_' | tr '\n' ' ')
  _coral_meta names "$names"
}

_coral_precmd() {
  local ret=$?
  if (( _coral_state == 2 )); then
    _coral_meta dur_ms "$(( $(_coral_now_ms) - _coral_start ))"
    builtin printf '\e]133;D;%s\a' "$ret"
  fi
  _coral_state=3
  return $ret
}

_coral_ready() {
  _coral_report_cwd
  _coral_report_names
  [[ -n ${CORAL_REMOTE-} ]] && _coral_meta remote "${USER:-$(id -un)}@${HOSTNAME%%.*}"
  builtin printf '\e]133;A\a'
  _coral_state=1
}

_coral_preexec() {
  (( _coral_state == 1 )) || return 0
  case $BASH_COMMAND in _coral_*) return 0 ;; esac
  _coral_state=2
  local cmd
  cmd=$(HISTTIMEFORMAT= builtin history 1)
  cmd=${cmd#*[0-9]  }
  _coral_meta cmd "$cmd"
  builtin printf '\e]133;C\a'
  _coral_start=$(_coral_now_ms)
}

# Ours first (it needs $?), the user's PROMPT_COMMAND, then the prompt mark.
PROMPT_COMMAND="_coral_precmd${PROMPT_COMMAND:+; $PROMPT_COMMAND}; _coral_ready"
trap '_coral_preexec' DEBUG

# Shells started over ssh load this from a temporary folder: remove it.
if [[ -n ${CORAL_REMOTE_DIR-} && ${CORAL_REMOTE_DIR} == */coral.* ]]; then
  command rm -rf -- "$CORAL_REMOTE_DIR"
fi
unset CORAL_REMOTE_DIR
