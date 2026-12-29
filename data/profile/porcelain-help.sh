# `help` in a Terminal knows our commands too. Scripts have bash's own.
if [ -n "${BASH_VERSION-}" ] && [ "${-#*i}" != "$-" ]; then
    help() {
        if [ $# = 0 ]; then
            /usr/libexec/porcelain-commands help --list "${COLUMNS:-80}" \
                "$(builtin help)" "$(builtin help -s '*')" "$(enable -n)" || builtin help
        else
            /usr/libexec/porcelain-commands help "$@" || builtin help "$@"
        fi
    }
fi
