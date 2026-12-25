# `help` in a Terminal knows our commands too. Scripts have bash's own.
if [ -n "${BASH_VERSION-}" ] && [ "${-#*i}" != "$-" ]; then
    help() {
        if [ $# = 0 ]; then
            /usr/libexec/porcelain-commands help && echo
            builtin help
        else
            /usr/libexec/porcelain-commands help "$@" || builtin help "$@"
        fi
    }
fi
