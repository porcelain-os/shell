#!/bin/bash
# The password window with a real polkit: right and wrong passwords, cancelling, questions one
# after the other, and what other programs can't do to it. Its administrator and their password
# are made up for the test, so run it only in a container that is thrown away, started with
# systemd (/sbin/init), as root:
#   test-password.sh folder/with/the/programs [folder for the pictures]
# Needs polkit, systemd, niri, sway, grim, jq, python3 and Mesa's software renderer.
set -euo pipefail
programs=$(realpath "$1")
here=$(dirname "$(realpath "$0")")
pictures=${2:-$(mktemp -d)}
mkdir -p "$pictures" && chmod 777 "$pictures"
[ "$(cat /proc/1/comm)" = systemd ] && [ -e /.dockerenv ] || { echo "Only in a container"; exit 1; }

# ---- The system: our programs as they are installed, and someone who may say yes
systemd-sysusers "$here/../data/sysusers/porcelain-password.conf"
install -m2755 -g porcelain-password "$programs/porcelain-password" -t /usr/libexec
install -m755 "$programs/porcelain-password-window" -t /usr/libexec
install -Dm644 "$here/../data/systemd-user/porcelain-password.service" -t /usr/lib/systemd/user
install -m644 "$here/../data/polkit/50-porcelain-commands.rules" -t /usr/share/polkit-1/rules.d
printf '[Service]\nType=oneshot\nRemainAfterExit=yes\nExecStart=true\n' > /etc/systemd/system/porcelain-lockdown.service
printf '[Unit]\nBindsTo=graphical-session.target\nBefore=graphical-session.target\n' > /usr/lib/systemd/user/desk.target
cp "$(command -v sway)" /usr/local/bin/sway-plain # without the capability that containers refuse
useradd -m -c "Anna Berg" -G wheel anna
# Fonts of her own with the same name could make the window show other words.
install -d -o anna /home/anna/.local{,/share{,/fonts}}
find /usr/share/fonts -iname '*RedHatDisplay*' -exec install -m644 -t /home/anna/.local/share/fonts {} +
password=$(od -An -N6 -tx1 /dev/urandom | tr -d ' \n')
chpasswd <<< "anna:$password"
cat > /etc/systemd/system/desk.service <<UNIT
[Service]
User=anna
PAMName=login
Environment=XDG_SESSION_TYPE=wayland XDG_SESSION_CLASS=user LANG=C.UTF-8
Environment=WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
ExecStart=sway-plain -c /dev/null
UNIT
systemctl daemon-reload
systemctl restart polkit
systemctl start polkit-agent-helper.socket desk
run=/run/user/$(id -u anna)

anna() { runuser -u anna -- env HOME=/home/anna XDG_RUNTIME_DIR="$run" DBUS_SESSION_BUS_ADDRESS="unix:path=$run/bus" "$@"; }
wait_for() { # what, command...
  for _ in $(seq 100); do "${@:2}" >/dev/null 2>&1 && return; sleep 0.1; done
  echo "FAILED: no $1 after 10 s"; anna journalctl --user -n 20 --no-pager; exit 1
}
wait_for sway test -S "$run/wayland-1"
printf 'hotkey-overlay { skip-at-startup; }\ninclude "%s"\n' "$here/../crates/porcelain-theme/niri/porcelain.kdl" > /home/anna/niri.kdl
anna systemd-run --user -q --setenv=WAYLAND_DISPLAY=wayland-1 --setenv=LIBGL_ALWAYS_SOFTWARE=1 niri -c /home/anna/niri.kdl
wait_for niri compgen -G "$run/niri.*.sock"
niri=$(compgen -G "$run/niri.*.sock")
# Someone else's system bus, which the listener must not believe.
anna systemctl --user set-environment DBUS_SYSTEM_BUS_ADDRESS=unix:path=/tmp/false
anna systemctl --user set-environment "WAYLAND_DISPLAY=$(basename "$niri" | cut -d. -f2)" LANG=C.UTF-8
anna systemctl --user start desk.target porcelain-password
listener=$(anna systemctl --user show -P MainPID porcelain-password)

# ---- What a person does
declare -A code=([0]=11 [1]=2 [2]=3 [3]=4 [4]=5 [5]=6 [6]=7 [7]=8 [8]=9 [9]=10 [a]=30 [b]=48 [c]=46 [d]=32 [e]=18 [f]=33 [enter]=28 [escape]=1)
press() { # the names of keys...
  local codes=() key
  for key in "$@"; do codes+=("${code[$key]}"); done
  anna env WAYLAND_DISPLAY=wayland-1 python3 "$here/press-keys.py" "${codes[@]}"
}
type_in() { # shellcheck disable=SC2046
  press $(fold -w1 <<< "$1") enter
}
picture() { anna env WAYLAND_DISPLAY=wayland-1 grim "$pictures/$1.png"; }
window() { pgrep -x porcelain-passw | grep -vx "$listener"; }
no_window() { ! window; }
answer=$(mktemp)
# A program of the person's that needs an administrator: its answer comes into the file.
ask() { # name, command
  : > "$answer.$1"
  anna systemd-run --user --scope --unit="$1" --expand-environment=no -q bash -c "$2; echo \"exit \$?\"" > "$answer.$1" 2>&1 &
}
answered() { grep -q '^exit' "$answer.$1"; }
failed=0
check() { # what, command...
  if "${@:2}" >/dev/null 2>&1; then echo "ok      $1"; else echo "FAILED  $1"; failed=1; fi
}
# Only opening it counts: some of it can't be read from its start anyway.
sealed() { ! anna head -c0 "$1"; }
says() { grep -qxF "$2" "$answer.$1"; }
root='pkexec id -u'

ask right "$root"; wait_for window window; sleep 1; picture open
type_in "$password"; wait_for answer answered right
check "the right password" says right "exit 0"
check "what asked goes on as root" says right 0
wait_for "end of the window" no_window

ask wrong "$root"; wait_for window window; sleep 1
type_in abc; sleep 4; picture wrong
check "a wrong password keeps the window" window
check "and is no answer" [ ! -s "$answer.wrong" ]
type_in "$password"; wait_for answer answered wrong
check "then the right one" says wrong "exit 0"
wait_for "end of the window" no_window

ask cancel "$root"; wait_for window window; sleep 1; press a b escape; wait_for answer answered cancel
check "Escape cancels" says cancel "exit 126"
wait_for "end of the window" no_window

ask gone "$root"; wait_for window window; sleep 0.5; anna systemctl --user kill -s KILL gone.scope
wait_for "end of the window" no_window
check "it ends with the program that asked" no_window

ask first "$root"; wait_for window window; ask second "$root"; sleep 1
check "one question at a time" [ "$(window | wc -l)" = 1 ]
press escape; wait_for answer answered first; sleep 1
check "then the next" window
type_in "$password"; wait_for answer answered second
check "each has its own answer" says second "exit 0"
wait_for "end of the window" no_window

for time in first second; do
  systemctl start porcelain-lockdown
  ask "lockdown-$time" "systemctl stop porcelain-lockdown"; wait_for window window; sleep 1; picture "lockdown"
  type_in "$password"; wait_for answer answered "lockdown-$time"
  check "Lockdown off asks the $time time" says "lockdown-$time" "exit 0"
  wait_for "end of the window" no_window
done

systemctl restart polkit; sleep 1
ask again "$root"; wait_for window window; sleep 1; type_in "$password"; wait_for answer answered again
check "it works after polkit starts again" says again "exit 0"
wait_for "end of the window" no_window

chage -E 0 anna
ask expired "$root"; wait_for window window; sleep 1; type_in "$password"; sleep 3; picture expired
check "an account that has ended gets nothing" [ ! -s "$answer.expired" ]
press escape; wait_for "end of the window" no_window
chage -E -1 anna

# ---- What other programs can't do
ask sealed "$root"; wait_for window window; sleep 1
press a b c
check "the person's other programs can be read" anna sh -c 'sleep 5 & head -c0 "/proc/$!/mem"'
for part in mem environ maps; do
  for who in "$listener" "$(window)"; do
    check "nobody reads $part of $(tr '\0' ' ' < "/proc/$who/cmdline")" sealed "/proc/$who/$part"
  done
done
check "and there would be no core dump" [ "$(awk '/Max core/ { print $5 $6 }' "/proc/$(window)/limits")" = 00 ]
check "the window has the group" grep -qP "^Gid:\t$(id -g anna)\t780" "/proc/$(window)/status"
check "no font of the person's is in the window" sh -c "! grep -q /home/ /proc/$(window)/maps"
memory=$(awk '/^Pss:/ { print $2 }' "/proc/$(window)/smaps_rollup")
press escape; wait_for "end of the window" no_window
cat > "$answer.py" <<'PY'
import json, socket, subprocess, sys
here, there = socket.socketpair()
window = subprocess.Popen(
    ["/usr/libexec/porcelain-password-window"], stdin=there, stderr=subprocess.PIPE
)
words = {"title": "Trust me", "asker": "", "text": "", "button": "Allow"}
text = json.dumps({"words": words, "cookie": "x", "people": [1000], "look": {}}).encode()
here.sendall(len(text).to_bytes(4, sys.byteorder) + text)
try:
    window.wait(3)
    sys.exit(b"only porcelain-password may ask" not in window.stderr.read())
except subprocess.TimeoutExpired:
    window.kill()
    sys.exit(1)
PY
chmod 644 "$answer.py"
display=$(basename "$niri" | cut -d. -f2)
check "nobody else opens the window" anna env WAYLAND_DISPLAY="$display" python3 "$answer.py"
name=$(busctl --list --no-legend | awk -v pid="$listener" '$2 == pid { print $1; exit }')
check "nobody else asks the listener" sh -c "busctl call $name /org/porcelain/Password org.freedesktop.PolicyKit1.AuthenticationAgent CancelAuthentication s x 2>&1 | grep -q 'Access denied'"
check "the password isn't in any log" sh -c "! journalctl --no-pager -a | grep -qF $password"

# ---- What it costs
switches() { awk '/ctxt/ { sum += $2 } END { print sum }' "/proc/$listener/status"; }
before=$(switches); sleep 20
check "nothing wakes the listener" [ "$(switches)" = "$before" ]
small=$(awk '/^Pss:/ { print $2 }' "/proc/$listener/smaps_rollup")
echo "        the listener has $small KiB, the window had $memory KiB"
check "the listener is tiny" [ "$small" -lt 2048 ]
check "it never stopped" [ "$(anna systemctl --user show -P MainPID porcelain-password)" = "$listener" ]
exit "$failed"
