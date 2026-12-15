# Coral: bash started over ssh reads this instead of ~/.bashrc. Load what a
# login shell would, then Coral's integration.
[ -r /etc/profile ] && . /etc/profile
if [ -r ~/.bash_profile ]; then . ~/.bash_profile
elif [ -r ~/.bash_login ]; then . ~/.bash_login
elif [ -r ~/.profile ]; then . ~/.profile
fi
[ -r "${CORAL_REMOTE_DIR-}/coral.bash" ] && . "$CORAL_REMOTE_DIR/coral.bash"
