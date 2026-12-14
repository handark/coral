# Coral: zsh starts here because Coral points ZDOTDIR at this folder.
# Put ZDOTDIR back the way it was, load the user's own .zshenv, then
# Coral's integration. The user's .zprofile/.zshrc load normally afterwards.
if [[ -n "${CORAL_USER_ZDOTDIR+X}" ]]; then
  builtin export ZDOTDIR="$CORAL_USER_ZDOTDIR"
  builtin unset CORAL_USER_ZDOTDIR
else
  builtin unset ZDOTDIR
fi

{
  builtin typeset _coral_file="${ZDOTDIR-$HOME}/.zshenv"
  [[ ! -r "$_coral_file" ]] || builtin source -- "$_coral_file"
} always {
  if [[ -o interactive && -n "$CORAL_INTEGRATION" ]]; then
    builtin source -- "$CORAL_INTEGRATION"
  fi
  builtin unset _coral_file
}
