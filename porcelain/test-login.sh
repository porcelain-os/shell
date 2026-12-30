#!/bin/bash
# Logs in on the login screen in a real niri, without a screen: niri runs in a headless sway, both
# drawn in software, and fake-greetd.py checks the password. Checks that the window opens and draws,
# a wrong password, the language, sleep, another person with their own look, a login, that the next
# start remembers who that was, a second question, and that no password is in what it says.
#   test-login.sh path/to/porcelain-login [folder for the pictures]
# Needs niri, sway, wlrctl, wtype, grim, python3 and Mesa's software renderer.
# It makes two people and writes to /var, /run and /usr/share: only for a container.
set -euo pipefail
[ -e /.dockerenv ] || [ -e /run/.containerenv ] || { echo "only in a container"; exit 1; }
login=$(realpath "$1")
here=$(dirname "$(realpath "$0")")
dir=$(mktemp -d)
pictures=${2:-$dir}
mkdir -p "$pictures"
export XDG_RUNTIME_DIR=$dir HOME=$dir XDG_CONFIG_HOME=$dir
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
trap 'kill $(jobs -p) 2>/dev/null || true' EXIT

fail() {
  echo "FAILED: $1"
  tail -n 20 "$dir"/*.log
  exit 1
}
wait_for() { # what, command...
  for _ in $(seq 100); do "${@:2}" >/dev/null 2>&1 && return; sleep 0.1; done
  fail "no $1 after 10 s"
}

# ---- Two people, one of them in dark mode with a color
id anna >/dev/null 2>&1 || useradd -u 1000 -c Anna -s /bin/bash anna
id jan >/dev/null 2>&1 || useradd -u 1001 -c Jan -s /bin/bash jan
mkdir -p /var/lib/porcelain-login/looks /run/porcelain-login
rm -f /var/lib/porcelain-login/last /run/porcelain-login/shown
echo '{"appearance": {"dark_mode": true, "accent": "#A3485E"}}' > /var/lib/porcelain-login/looks/1001.json
chown jan /var/lib/porcelain-login/looks/1001.json
papers=/usr/share/backgrounds/porcelain
if ! [ -e $papers ]; then
  mkdir -p $papers
  python3 - $papers <<'P'
import struct, sys, zlib
def part(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
for name, color in ("light", b"\xe0\xe8\xf0"), ("dark", b"\x20\x22\x28"):
    lines = zlib.compress((b"\0" + color * 192) * 108)
    size = part(b"IHDR", struct.pack(">IIBBBBB", 192, 108, 8, 2, 0, 0, 0))
    with open(f"{sys.argv[1]}/porcelain-{name}.png", "wb") as file:
        file.write(b"\x89PNG\r\n\x1a\n" + size + part(b"IDAT", lines) + part(b"IEND", b""))
P
fi
# What the buttons would do.
mkdir "$dir/bin"
printf '#!/bin/sh\necho "$@" >> "%s/systemctl.txt"\n' "$dir" > "$dir/bin/systemctl"
chmod +x "$dir/bin/systemctl"
export PATH=$dir/bin:$PATH

# ---- A screen
printf 'output HEADLESS-1 resolution 1920x1080\ndefault_border none\n' > "$dir/sway.conf"
# A copy, without the file capability that containers refuse to run.
cp "$(command -v sway)" "$dir/sway"
"$dir/sway" -c "$dir/sway.conf" > "$dir/sway.log" 2>&1 &
wait_for sway test -S "$dir/wayland-1"
cat > "$dir/niri.kdl" <<'K'
hotkey-overlay { skip-at-startup; }
gestures { hot-corners { off; }; }
output "winit" { scale 1.25; }
input { keyboard { xkb { layout "us,cz"; }; }; }
animations { off; }
K
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$dir/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$dir/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

password=only-for-this-test
export GREETD_SOCK=$dir/greetd.sock
python3 "$here/fake-greetd.py" "$GREETD_SOCK" "$dir/logins.txt" "$password" &
wait_for greetd test -S "$GREETD_SOCK"

# Everything is where it is on a screen of 1536 x 864 at 125%; grim and wlrctl count 1920 x 1080.
grab() { WAYLAND_DISPLAY=wayland-1 grim "$pictures/$1.png"; }
# The card without its field, where the caret blinks.
card() { WAYLAND_DISPLAY=wayland-1 grim -t ppm -g '663,353 594x250' - | sha256sum; }
reds() { # pixels in the field that are red
  WAYLAND_DISPLAY=wayland-1 grim -t ppm -g '700,610 520x80' - | python3 -c '
import sys
data = sys.stdin.buffer.read()[-520 * 80 * 3:]
print(sum(r > g + 60 and r > b + 50 for r, g, b in zip(data[::3], data[1::3], data[2::3])))'
}
red() { [ "$(reds)" -gt 100 ]; }
click() { # x, y
  local step
  for step in "-9999 -9999" "$1 $2" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.2
  wlrctl pointer click left
}
open() {
  rm -f /run/porcelain-login/shown "$dir/porcelain-login.done"
  "$login" --window >> "$dir/login.log" 2>&1 &
  pid=$!
  wait_for "login screen" test -e /run/porcelain-login/shown
  sleep 1.5
  # wtype brings its own keyboard layout. If it is the same as last time, this new window never hears of it.
  wtype -k Shift_L
}

open
grab light
anna=$(card)
[ "$(WAYLAND_DISPLAY=wayland-1 grim -t ppm - | tail -c +18 | od -An -v -t x1 -w3 | sort -u | wc -l)" -gt 100 ] ||
  fail "the window is empty"
red && fail "something is red from the start"
echo "opens and draws: ok"

wtype wrong-one
sleep 0.4
grab light-typed
wtype -k Return
sleep 0.4
grab light-checking
wait_for "red words" red
wait_for "wrong login" grep -qx "anna wrong" "$dir/logins.txt"
sleep 0.4
grab light-wrong
wtype a
sleep 0.5
red && fail "still wrong after the next letter"
wtype -k BackSpace
echo "wrong password: ok"

current() { niri msg -j keyboard-layouts | grep -o '"current_idx":[0-9]*'; }
before=$(current)
click 1330 819
changed() { [ "$(current)" != "$before" ]; }
wait_for "other language" changed
click 1330 819
echo "language: ok"
click 1415 819
wait_for sleep grep -qx suspend "$dir/systemctl.txt"
echo "sleep: ok"

click 768 627
sleep 1
grab dark
[ "$(card)" != "$anna" ] || fail "the other person looks the same"
jan=$(card)
wtype wrong-one -k Return
wait_for "wrong login of the other person" grep -qx "jan wrong" "$dir/logins.txt"
sleep 0.6
grab dark-wrong
echo "another person: ok"

wtype "$password" -k Return
wait_for login grep -qx "jan in" "$dir/logins.txt"
wait "$pid" || fail "it ended badly"
[ -e "$dir/porcelain-login.done" ] || fail "it didn't say that someone is logged in"
[ "$(cat /var/lib/porcelain-login/last)" = jan ] || fail "it doesn't remember who was last"
echo "logs in: ok"

open
[ "$(card)" = "$jan" ] || fail "it doesn't start with who was last"
echo "remembers: ok"
kill -0 "$pid" 2>/dev/null || fail "it stopped"
kill "$pid"; wait "$pid" || true

# A third person, whose second password is asked for in the same words.
id eva >/dev/null 2>&1 || useradd -u 1002 -c Eva -s /bin/bash eva
echo eva > /var/lib/porcelain-login/last
open
rm -f "$dir/logins.txt"
wtype "$password" -k Return
wait_for "second question" grep -qx "eva asked again" "$dir/logins.txt"
sleep 1
grab second-question
red && fail "the second question is taken for a wrong password"
# Someone else instead: nobody is wrong, and the next password is theirs.
click 725 627
sleep 1
grab left-the-question
red && fail "it says that the other person was wrong"
wait_for "canceled login" grep -qx "eva canceled" "$dir/logins.txt"
wtype "$password" -k Return
wait_for "login of the other person" grep -qx "anna in" "$dir/logins.txt"
wait "$pid" || fail "it ended badly after another person"
echo eva > /var/lib/porcelain-login/last
open
rm -f "$dir/logins.txt"
wtype "$password" -k Return
wait_for "second question" grep -qx "eva asked again" "$dir/logins.txt"
sleep 1
wtype "${password}2" -k Return
wait_for "login with two passwords" grep -qx "eva in" "$dir/logins.txt"
wait "$pid" || fail "it ended badly with two passwords"
echo "a second question: ok"
grep -q -e "$password" -e wrong-one "$dir"/*.log && fail "a password is in the log"
echo "says no password: ok"
