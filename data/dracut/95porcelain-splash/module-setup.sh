#!/bin/bash
# The dots while the computer starts, from the first moment on.

check() {
    require_binaries /usr/libexec/porcelain-splash || return 1
}

depends() {
    echo systemd
}

install() {
    inst_multiple /usr/libexec/porcelain-splash "$systemdsystemunitdir/porcelain-splash.service"
    $SYSTEMCTL -q --root "$initdir" add-wants sysinit.target porcelain-splash.service
}
