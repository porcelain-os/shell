# `help` in a Terminal knows our commands too. Scripts have bash's own.
if [ -n "${BASH_VERSION-}" ] && [ "${-#*i}" != "$-" ]; then
    help() {
        if [ $# = 0 ]; then
            # Ours last: bash's list is longer than the window, and what comes first scrolls away.
            builtin help && echo
            /usr/libexec/porcelain-commands help
        else
            /usr/libexec/porcelain-commands help "$@" || builtin help "$@"
        fi
    }
fi
