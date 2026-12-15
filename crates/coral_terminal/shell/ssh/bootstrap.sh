d=$(mktemp -d "${TMPDIR:-/tmp}/coral.XXXXXX") || exec "${SHELL:-sh}" -l
printf %s @ZSHENV@ | base64 -d > "$d/.zshenv" 2>/dev/null
printf %s @ZSH@ | base64 -d > "$d/coral.zsh" 2>/dev/null
printf %s @BASH@ | base64 -d > "$d/coral.bash" 2>/dev/null
printf %s @RC@ | base64 -d > "$d/rc.bash" 2>/dev/null
if [ ! -s "$d/rc.bash" ]; then rm -rf "$d"; exec "${SHELL:-sh}" -l; fi
export COLORTERM=truecolor TERM_PROGRAM=Coral CORAL_REMOTE=1 CORAL_REMOTE_DIR="$d"
case "${SHELL##*/}" in
zsh)
  if [ -n "${ZDOTDIR+x}" ]; then export CORAL_USER_ZDOTDIR="$ZDOTDIR"; fi
  export ZDOTDIR="$d" CORAL_INTEGRATION="$d/coral.zsh"
  exec "$SHELL" -l ;;
bash) exec "$SHELL" --rcfile "$d/rc.bash" -i ;;
*) rm -rf "$d"; exec "${SHELL:-sh}" -l ;;
esac
