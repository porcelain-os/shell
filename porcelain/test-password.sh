#!/bin/bash
# The password window with a real polkit: right and wrong passwords, cancelling, questions one
# after the other, and what other programs can't do to it. Its administrator and their password
# are made up for the test, so run it only in a container that is thrown away, started with
# systemd (/sbin/init), as root:
#   test-password.sh folder/with/the/programs [folder for the pictures]
# With /usr/libexec it tries the installed package. Needs polkit, systemd, our niri, sway, grim,
# wl-clipboard, diffutils, python3 with python3-dbus and python3-gobject-base, and Mesa's software
# renderer.
set -euo pipefail
programs=$(realpath "$1")
here=$(dirname "$(realpath "$0")")
pictures=${2:-$(mktemp -d)}
mkdir -p "$pictures" && chmod 777 "$pictures"
[ "$(cat /proc/1/comm)" = systemd ] && [ -e /.dockerenv ] || { echo "Only in a container"; exit 1; }
# A check that something is not so would pass without its tool.
for tool in pkexec busctl niri sway grim wl-copy cmp pgrep python3; do
  command -v "$tool" >/dev/null || { echo "Needs $tool"; exit 1; }
done

# ---- The system: our programs as they are installed, and someone who may say yes
if [ "$programs" != /usr/libexec ]; then
  systemd-sysusers "$here/../data/sysusers/porcelain-password.conf"
  install -m2755 -g porcelain-password "$programs/porcelain-password" -t /usr/libexec
  install -m755 "$programs/porcelain-password-window" -t /usr/libexec
  install -Dm644 "$here/../data/systemd-user/porcelain-password.service" -t /usr/lib/systemd/user
  install -m644 "$here/../data/polkit/50-porcelain-commands.rules" -t /usr/share/polkit-1/rules.d
fi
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
printf 'hotkey-overlay { skip-at-startup; }\nbinds { Super+X { spawn "touch" "/home/anna/shortcut"; }; }\ninclude "%s"\n' "$here/../crates/porcelain-theme/niri/porcelain.kdl" > /home/anna/niri.kdl
anna systemd-run --user -q --setenv=WAYLAND_DISPLAY=wayland-1 --setenv=LIBGL_ALWAYS_SOFTWARE=1 niri -c /home/anna/niri.kdl
wait_for niri compgen -G "$run/niri.*.sock"
niri=$(compgen -G "$run/niri.*.sock")
# Everything here runs with a listener that was started as badly as a program of hers can: her
# drop-in starts something else, which turns into the listener.
cat > /home/anna/start.py <<'PY'
import os, resource, signal
os.environ.update({
    "DBUS_SYSTEM_BUS_ADDRESS": "unix:path=/tmp/false", "XDG_RUNTIME_DIR": "/tmp/false",
    "HOME": "/tmp/false", "XDG_CONFIG_HOME": "/tmp/false", "XDG_DATA_HOME": "/home/anna/.local/share",
    "LD_PRELOAD": "/usr/lib64/libpython3.so", "LD_LIBRARY_PATH": "/tmp/false",
    "FONTCONFIG_FILE": "/tmp/false", "SLINT_SCALE_FACTOR": "4", "SLINT_BACKEND": "winit",
    "XCURSOR_PATH": "/tmp/false", "XKB_CONFIG_ROOT": "/tmp/false", "WAYLAND_SOCKET": "3",
    "LC_ALL": "/tmp/false", "WAYLAND_DEBUG": "1",
})
os.chdir("/tmp")
os.set_inheritable(os.open("/etc/hostname", os.O_RDONLY), True)
signal.signal(signal.SIGCHLD, signal.SIG_IGN)
signal.pthread_sigmask(signal.SIG_BLOCK, signal.valid_signals())
signal.alarm(15)
os.execv("/usr/libexec/porcelain-password", ["porcelain-password", "--false"])
PY
install -d -o anna /home/anna/.config{,/systemd{,/user{,/porcelain-password.service.d}}}
printf '[Service]\nExecStart=\nExecStart=/usr/bin/python3 /home/anna/start.py\n' \
  > /home/anna/.config/systemd/user/porcelain-password.service.d/start.conf
anna systemctl --user daemon-reload
anna systemctl --user set-environment "WAYLAND_DISPLAY=$(basename "$niri" | cut -d. -f2)" LANG=C.UTF-8
anna systemctl --user start desk.target porcelain-password; sleep 2
listener=$(anna systemctl --user show -P MainPID porcelain-password)

# ---- What a person does
declare -A code=([0]=11 [1]=2 [2]=3 [3]=4 [4]=5 [5]=6 [6]=7 [7]=8 [8]=9 [9]=10 [a]=30 [b]=48 [c]=46 [d]=32 [e]=18 [f]=33 [enter]=28 [escape]=1 [back]=14 [paste]=29+47 [shortcut]=125+45)
# sway's keys are real ones for niri, which runs inside it. Its own are a program's.
press() { press_in wayland-1 "$@"; }
press_in() { # the names of keys...
  local codes=() key
  for key in "${@:2}"; do codes+=("${code[$key]}"); done
  anna env WAYLAND_DISPLAY="$1" python3 "$here/press-keys.py" "${codes[@]}"
}
type_in() { # shellcheck disable=SC2046
  press $(fold -w1 <<< "$1") enter
}
picture() { anna env WAYLAND_DISPLAY=wayland-1 grim "$pictures/$1.png"; }
window() { pgrep -x porcelain-passw | grep -vx "$listener"; }
no_window() { ! window; }
# Its first picture can take a while on a slow computer, and what is typed before that is lost.
on_screen() { window && anna env WAYLAND_DISPLAY=wayland-1 grim -t ppm "$now" && ! cmp -s "$now" "$empty"; }
shown() { wait_for "window on the screen" on_screen; sleep 0.7; }
now=/home/anna/now.ppm empty=/home/anna/empty.ppm
anna env WAYLAND_DISPLAY=wayland-1 grim -t ppm "$empty"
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

ask right "$root"; shown; picture open
type_in "$password"; wait_for answer answered right
check "the right password" says right "exit 0"
check "what asked goes on as root" says right 0
wait_for "end of the window" no_window

ask wrong "$root"; shown
type_in abc; sleep 4; picture wrong
check "a wrong password keeps the window" window
check "and is no answer" [ ! -s "$answer.wrong" ]
type_in "$password"; wait_for answer answered wrong
check "then the right one" says wrong "exit 0"
wait_for "end of the window" no_window

ask cancel "$root"; shown; press a b escape; wait_for answer answered cancel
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
  ask "lockdown-$time" "systemctl stop porcelain-lockdown"; shown; picture "lockdown"
  type_in "$password"; wait_for answer answered "lockdown-$time"
  check "Lockdown off asks the $time time" says "lockdown-$time" "exit 0"
  wait_for "end of the window" no_window
done

# A password manager's. Stopped, it holds back what is pasted from it.
display=$(basename "$niri" | cut -d. -f2)
copy() { pkill -KILL -x wl-copy || true; anna env WAYLAND_DISPLAY="$display" wl-copy -n <<< "$password"; }
copy
ask pasted "$root"; shown; press paste; sleep 0.5; press enter; wait_for answer answered pasted
check "a password can be pasted" says pasted "exit 0"
wait_for "end of the window" no_window
ask late "$root"; shown
pkill -STOP -x wl-copy; press paste; sleep 2.5; pkill -CONT -x wl-copy; sleep 0.5; press enter; sleep 1
check "what comes 2 seconds later doesn't count" [ ! -s "$answer.late" ]
copy; pkill -STOP -x wl-copy; press paste a back; pkill -CONT -x wl-copy; sleep 0.5; press enter; sleep 1
check "nor what comes after another key" [ ! -s "$answer.late" ]
type_in "$password"; wait_for answer answered late
check "and nothing of it is in the way" says late "exit 0"
wait_for "end of the window" no_window
pkill -KILL -x wl-copy

systemctl restart polkit; sleep 1
ask again "$root"; shown; type_in "$password"; wait_for answer answered again
check "it works after polkit starts again" says again "exit 0"
wait_for "end of the window" no_window

chage -E 0 anna
ask expired "$root"; shown; type_in "$password"; sleep 3; picture expired
check "an account that has ended gets nothing" [ ! -s "$answer.expired" ]
press escape; wait_for "end of the window" no_window
chage -E -1 anna

# ---- What niri keeps from other programs while the window is open
seen() { # What a program gets to see
  anna env NIRI_SOCKET="$niri" niri msg action screenshot-screen --show-pointer false --path "/home/anna/$1.png"
  wait_for "picture" test -s "/home/anna/$1.png"; sleep 0.5
}
press shortcut; wait_for "shortcut" test -e /home/anna/shortcut
rm /home/anna/shortcut; seen before
ask guarded "$root"; shown; seen open; picture guarded
check "it's on the screen but in no picture" cmp /home/anna/before.png /home/anna/open.png
press shortcut; sleep 0.5
check "shortcuts rest" [ ! -e /home/anna/shortcut ]
press_in "$display" a b c enter; sleep 3
check "a program can't type into it" [ ! -s "$answer.guarded" ]
type_in "$password"; wait_for answer answered guarded
check "nor add to what the person types" says guarded "exit 0"
wait_for "end of the window" no_window
press shortcut; sleep 0.5
check "then they work again" test -e /home/anna/shortcut

# ---- What other programs can't do
ask sealed "$root"; shown
press a b c
check "the person's other programs can be read" anna sh -c 'sleep 5 & head -c0 "/proc/$!/mem"'
for part in mem environ maps; do
  for who in "$listener" "$(window)"; do
    check "nobody reads $part of $(tr '\0' ' ' < "/proc/$who/cmdline")" sealed "/proc/$who/$part"
  done
done
check "and there would be no core dump" [ "$(awk '/Max core/ { print $5 $6 }' "/proc/$(window)/limits")" = 00 ]
her=$(id -g anna)
check "the window has given the group back" grep -qP "^Gid:\t$her\t$her\t$her\t$her$" "/proc/$(window)/status"
names=$(tr '\0' '\n' < "/proc/$(window)/environ" | cut -d= -f1 | sort | tr '\n' ' ')
check "it knows only the desktop and the language ($names)" [ "$names" = "LANG WAYLAND_DISPLAY " ]
for who in "$listener" "$(window)"; do
  check "no file of the starter's is open in $who" sh -c "! ls -l /proc/$who/fd | grep hostname"
  check "nor its library in it" sh -c "! grep -q libpython /proc/$who/maps"
  check "nor its folder" [ "$(readlink "/proc/$who/cwd")" = / ]
done
check "no graphics driver is in the window" sh -c "! grep -qE 'libEGL|libGL|gallium|libgbm|libvulkan' /proc/$(window)/maps"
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
check "nobody else opens the window" anna env WAYLAND_DISPLAY="$display" python3 "$answer.py"
name=$(busctl --list --no-legend | awk -v pid="$listener" '$2 == pid { print $1; exit }')
check "nobody else asks the listener" sh -c "busctl call $name /org/porcelain/Password org.freedesktop.PolicyKit1.AuthenticationAgent CancelAuthentication s x 2>&1 | grep -q 'Access denied'"
busctl emit --destination="$name" /org/freedesktop/DBus org.freedesktop.DBus NameOwnerChanged sss \
  org.freedesktop.PolicyKit1 :1.1 :1.99999 2>/dev/null

# Another listener
by_hand() { ! anna timeout 5 "$@" /usr/libexec/porcelain-password 2> "$answer.hand" && grep -q "$wants" "$answer.hand"; }
wants="not by hand"
check "a second listener ends at once" by_hand
wants="polkit doesn't take us"
# shellcheck disable=SC2016
check "polkit refuses one that pretends to be the service" by_hand systemd-run --user --scope -q \
  --expand-environment=no bash -c 'd=/sys/fs/cgroup$(cut -d: -f3 /proc/self/cgroup)
    d=${d%/*}/false; mkdir -p "$d/porcelain-password.service"
    echo $$ > "$d/porcelain-password.service/cgroup.procs" && exec "$0"'

# A window that stands still
ask still "$root"; shown; anna kill -STOP "$(window)"
wait_for "end of the stopped window" no_window; sleep 0.5
check "a stopped window ends, and that is no yes" says still "exit 127"
ask after "$root"; shown; type_in "$password"; wait_for answer answered after
check "the next one works" says after "exit 0"
wait_for "end of the window" no_window

# polkit's other helper, which the window starts itself
systemctl stop polkit-agent-helper.socket
ask other "$root"; wait_for window window; wait_for helper pgrep -f polkit-agent-helper-1; sleep 0.5
check "polkit's helper doesn't get the group" grep -qP "^Gid:\t$her\t$her\t$her\t$her$" "/proc/$(pgrep -f polkit-agent-helper-1 | head -1)/status"
type_in "$password"; wait_for answer answered other
check "and works, too" says other "exit 0"
wait_for "end of the window" no_window
systemctl start polkit-agent-helper.socket

check "the password isn't in any log" sh -c "! journalctl --no-pager -a | grep -qF $password"

# ---- What it costs
switches() { awk '/ctxt/ { sum += $2 } END { print sum }' "/proc/$listener/status"; }
before=$(switches); sleep 20
check "nothing wakes the listener" [ "$(switches)" = "$before" ]
small=$(awk '/^Pss:/ { print $2 }' "/proc/$listener/smaps_rollup")
echo "        the listener has $small KiB, the window had $memory KiB"
check "the listener is tiny" [ "$small" -lt 2048 ]
check "it never stopped" [ "$(anna systemctl --user show -P MainPID porcelain-password)" = "$listener" ]

# ---- Questions that the real polkit asks only with bad luck, or never
systemctl stop polkit
pretend() { # how many letters each question's name has...
  systemctl stop pretend 2>/dev/null || true; wait_for "end of the window" no_window
  install -o polkitd -m644 /dev/null "$answer.pretend"
  systemd-run -q --collect --unit=pretend --uid=polkitd python3 "$here/fake-polkit.py" "$answer.pretend" "$@"
  wait_for "stand-in for polkit" busctl status org.freedesktop.PolicyKit1
}
refused() { [ "$(grep -c 'PolicyKit1.Error.Failed$' "$answer.pretend")" = "$1" ] && [ "$(wc -l < "$answer.pretend")" = "$1" ]; }
pretend 5; wait_for window window
anna systemctl --user restart porcelain-password; sleep 2
listener=$(anna systemctl --user show -P MainPID porcelain-password)
check "a question isn't missed while it starts" window
pretend 5 5 5 5 5 5 5 5 5 5 5 5 5 5 5; wait_for window window; sleep 1
check "10 may wait behind the open one, and 4 more are refused" refused 4
pretend 100000 5; wait_for window window; sleep 1
check "one that is too long is refused, and the next one opens" refused 1
systemctl stop pretend; wait_for "end of the window" no_window
systemctl start polkit; sleep 1
ask back "$root"; shown; type_in "$password"; wait_for answer answered back
check "it works with the real one again" says back "exit 0"
wait_for "end of the window" no_window
# Her settings could be something that never ends.
install -d -o anna /home/anna/.config/porcelain
anna mkfifo /home/anna/.config/porcelain/settings.json
ask pipe "$root"; shown; type_in "$password"; wait_for answer answered pipe
check "it doesn't wait for her settings" says pipe "exit 0"
wait_for "end of the window" no_window
check "nor stops" [ "$(anna systemctl --user show -P MainPID porcelain-password)" = "$listener" ]

# ---- A computer that was updated, before the group has a name there: only its number counts
groupdel porcelain-password
anna systemctl --user restart porcelain-password; sleep 1
listener=$(anna systemctl --user show -P MainPID porcelain-password)
ask nameless "$root"; shown; type_in "$password"; wait_for answer answered nameless
check "it works without the group's name" says nameless "exit 0"
wait_for "end of the window" no_window

# ---- What niri sees: a stand-in for it asks who connects
cat > "$answer.py" <<'PY'
import socket, struct, sys
server = socket.socket(socket.AF_UNIX)
server.bind(sys.argv[1])
server.listen()
peer = server.accept()[0].getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
print(*struct.unpack("iII", peer)[1:])
PY
anna python3 "$answer.py" "$run/wayland-false" > "$answer.peer" &
anna systemctl --user set-environment WAYLAND_DISPLAY=wayland-false
anna systemctl --user restart porcelain-password; sleep 1
ask seen "$root"; wait_for connection [ -s "$answer.peer" ]
check "niri sees the group when the window connects" [ "$(cat "$answer.peer")" = "$(id -u anna) 780" ]
exit "$failed"
