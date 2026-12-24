#!/bin/bash
# Checks what the settings daemon does with the power settings, in a real niri without a screen
# and with the real lock screen: niri runs in a headless sway, both drawn in software.
# fake-system.py stands in for logind and UPower, so nothing here can put the computer to sleep.
#   test-daemon.sh path/to/porcelain-settings-daemon [folder for the pictures]
# Needs niri, sway, swaylock, wlrctl, grim, dbus-daemon, python3-dbus, python3-gobject and Mesa's
# software renderer. (Night light has its own test, tests/night_light.rs: niri only offers it on
# real displays.)
set -euo pipefail
daemon=$(realpath "$1")
here=$(dirname "$(realpath "$0")")
dir=$(mktemp -d)
pictures=${2:-$dir}
mkdir -p "$pictures" "$dir/porcelain"
export XDG_RUNTIME_DIR=$dir/run HOME=$dir XDG_CONFIG_HOME=$dir
mkdir -m 700 "$XDG_RUNTIME_DIR"
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
trap 'kill $(jobs -p) 2>/dev/null || true; pkill -KILL -x swaylock || true' EXIT

fail() {
  echo "FAILED: $1"
  tail -n 20 "$dir"/*.log
  exit 1
}
wait_for() { # what, command...
  for _ in $(seq 100); do "${@:2}" >/dev/null 2>&1 && return; sleep 0.1; done
  fail "no $1 after 10 s"
}

# The system: a bus with the stand-ins.
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=$dir/bus
dbus-daemon --session --nofork --nopidfile --address="$DBUS_SYSTEM_BUS_ADDRESS" > "$dir/bus.log" 2>&1 &
wait_for bus test -S "$dir/bus"
system=$dir/system.log
python3 "$here/fake-system.py" "$system" > "$dir/fake.log" 2>&1 &
wait_for "stand-ins for the system" grep -q ready "$system"
tell() { dbus-send --bus="$DBUS_SYSTEM_BUS_ADDRESS" --print-reply --dest=org.porcelain.Test / "org.porcelain.Test.$1" "${@:2}" > /dev/null; }
# Lines written since the last `mark`.
mark() { seen=$(wc -l < "$system"); }
news() { tail -n +"$((seen + 1))" "$system" | grep -q "$1"; }
locked() { pgrep -x swaylock > /dev/null; }
unlocked() { ! locked; }
# The main one of swaylock's two processes. The signal is its own way to unlock without a password.
lock_screen() { pgrep -o -x swaylock; }
unlock() {
  kill -USR1 "$(lock_screen)"
  wait_for "unlocked screen" unlocked
}

printf 'output HEADLESS-1 resolution 1280x720\ndefault_border none\n' > "$dir/sway.conf"
# A copy, without the file capability that containers refuse to run.
cp "$(command -v sway)" "$dir/sway"
"$dir/sway" -c "$dir/sway.conf" > "$dir/sway.log" 2>&1 &
wait_for sway test -S "$XDG_RUNTIME_DIR/wayland-1"
cat > "$dir/niri.kdl" <<'K'
hotkey-overlay { skip-at-startup; }
gestures { hot-corners { off; }; }
layout { background-color "#ff0000"; }
overview { backdrop-color "#0000ff"; }
animations { off; }
K
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$XDG_RUNTIME_DIR/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$XDG_RUNTIME_DIR/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

grab() { WAYLAND_DISPLAY=wayland-1 grim -t ppm "$1.ppm"; }
same() { [ "$(sha256sum < "$1.ppm")" = "$(sha256sum < "$2.ppm")" ]; }
# The color in the screen's corner.
corner() { grab "$pictures/corner"; tail -c +17 "$pictures/corner.ppm" | head -c 3 | od -An -t x1 | tr -d ' \n'; }
# A screen that is off keeps its last picture: niri draws nothing new, not even the overview.
is_off() {
  local off=true
  grab "$pictures/before"
  niri msg action toggle-overview
  for _ in $(seq 20); do
    sleep 0.1
    grab "$pictures/after"
    same "$pictures/before" "$pictures/after" || { off=false; break; }
  done
  niri msg action toggle-overview
  sleep 0.3
  $off
}
# Each wlrctl plugs a mouse in, moves it and unplugs it again, sometimes too fast for niri to
# see: so more than once.
wake_with_mouse() {
  for _ in $(seq 10); do
    for step in 5 -5 5 -5; do
      WAYLAND_DISPLAY=wayland-1 wlrctl pointer move $step $step
      sleep 0.05
    done
    is_off || return 0
  done
  fail "the mouse didn't bring the screen back"
}
power() { # battery: screen_off sleep, charger: screen_off sleep; in minutes
  printf '{"appearance":{"dark_mode":%s},"power":{"battery":{"screen_off":%s,"sleep":%s},"charger":{"screen_off":%s,"sleep":%s}}}' \
    "${dark:-false}" "$@" > "$dir/porcelain/.new"
  mv "$dir/porcelain/.new" "$dir/porcelain/settings.json"
}
never='"never"'
# Three seconds, in minutes.
short=0.05

input() { # the "input" section
  printf '{"input":%s,"power":{"charger":{"screen_off":"never","sleep":"never"}}}' "$1" > "$dir/porcelain/.new"
  mv "$dir/porcelain/.new" "$dir/porcelain/settings.json"
}

power "$never" "$never" "$never" "$never"
"$daemon" > "$dir/daemon.log" 2>&1 &
pid=$!
wait_for "status" grep -q '"battery": true' "$XDG_RUNTIME_DIR/porcelain/status.json"
wait_for "delay before sleep" grep -q "inhibit sleep delay" "$system"
sleep 4
is_off && fail "never turned the screen off"
echo "never: ok"

# The screen goes off, and the mouse brings it back.
power "$never" "$never" "$short" "$never"
sleep 4.5
is_off || fail "the screen stayed on"
wake_with_mouse
echo "screen off: ok"

# An app that keeps the screen on, through logind. Letting go turns it off.
tell Inhibit string:handle-power-key:idle
sleep 4.5
is_off && fail "the screen went off although an app keeps it on"
tell Inhibit string:handle-power-key
sleep 0.5
is_off || fail "the screen stayed on after the app let go"
wake_with_mouse
echo "apps that keep it on: ok"

# Battery and charger each have their own times.
power "$never" "$short" "$never" "$never"
mark
sleep 4.5
news "suspend asked" && fail "slept on the charger"
tell Battery boolean:true
wait_for "sleep on battery" news "suspend asked"
wait_for "sleep" news "slept locked=True late=False"
wait_for "lock hint" news "locked hint True"
wait_for "delay before the next sleep" news "inhibit sleep delay"
echo "sleeps on battery, locked first: ok"
[ "$(corner)" = eef2f8 ] || fail "the lock screen's color is $(corner)"
# Left alone, it goes to sleep again.
mark
wait_for "another sleep" news "slept locked=True"
tell Battery boolean:false
unlock
wait_for "lock hint" news "locked hint False"
echo "wakes up to the lock screen, and unlocks: ok"

# A sleep that something else started, such as a closed lid, in dark mode.
dark=true power "$never" "$never" "$never" "$never"
sleep 0.5
mark
tell Sleep
wait_for "sleep" news "slept locked=True late=False"
[ "$(corner)" = 08080a ] || fail "the dark lock screen's color is $(corner)"
grab "$pictures/lock"
echo "locks before any sleep: ok"

# A lock screen that crashes leaves the screen locked, with a new one to unlock it.
old=$(lock_screen)
kill -KILL "$old"
another() { [ "$(lock_screen)" != "$old" ] && [ "$(pgrep -c -x swaylock)" = 2 ]; }
wait_for "new lock screen" another
sleep 0.5
[ "$(corner)" = 08080a ] || fail "no lock screen after a crash"
unlock
echo "crash of the lock screen: ok"

# Locking by hand (loginctl lock-session).
tell Lock
wait_for "lock screen" locked
sleep 0.5
unlock
echo "locks when asked: ok"

# The keyboard, as far as a niri without one goes. The mouse and the touchpad need real ones:
# tests/input.rs checks that niri is told.
if grep -q '"input": true' "$XDG_RUNTIME_DIR/porcelain/status.json"; then
  names() { niri msg --json keyboard-layouts; }
  before=$(names)
  input '{"keyboard":{"layouts":[{"layout":"us"},{"layout":"cz","variant":"qwerty"}],"repeat_delay":300,"repeat_rate":40}}'
  wait_for "new layouts" sh -c 'niri msg --json keyboard-layouts | grep -q "English (US)\",\"Czech (QWERTY"'
  niri msg action switch-layout next
  names | grep -q '"current_idx":1' || fail "the second layout isn't in use: $(names)"
  # The lock screen has a keyboard, so it's told how keys repeat.
  WAYLAND_DEBUG=1 swaylock > "$dir/keys.log" 2>&1 &
  wait_for "key repeat" grep -Eq 'repeat_info\(40, 300\)' "$dir/keys.log"
  unlock
  # Without layouts, the one before is back.
  input '{}'
  wait_for "first layout" sh -c '[ "$(niri msg --json keyboard-layouts)" = "$1" ]' sh "$before"
  echo "keyboard layouts and repeat: ok"
else
  echo "keyboard layouts and repeat: SKIPPED, this niri has no SetInput"
fi

kill -0 "$pid" 2>/dev/null || fail "the daemon stopped"
