#!/bin/bash
# Counts how often the shell wakes up while nothing happens on screen, in a real niri without a
# screen: niri runs in a headless sway, both drawn in software. fake-network.py stands in for
# NetworkManager and UPower, and talks as much as the real ones do.
#   test-wakeups.sh path/to/porcelain-shell
# Needs niri, sway, wlrctl, dbus-daemon, python3-dbus, python3-gobject, PipeWire with
# WirePlumber and its PulseAudio server, and Mesa's software renderer.
set -euo pipefail
shell=$(realpath "$1")
here=$(dirname "$(realpath "$0")")
dir=$(mktemp -d)
export XDG_RUNTIME_DIR=$dir HOME=$dir XDG_CONFIG_HOME=$dir
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
trap 'kill $(jobs -p) 2>/dev/null || true' EXIT
# The most the whole shell may wake up in a minute: 0.2 times a second.
limit=12

wait_for() { # what, command...
  for _ in $(seq 100); do "${@:2}" >/dev/null 2>&1 && return; sleep 0.1; done
  echo "No $1 after 10 s"; tail -n 20 "$dir"/*.log; exit 1
}

export DBUS_SYSTEM_BUS_ADDRESS=unix:path=$dir/bus
dbus-daemon --session --nofork --nopidfile --address="$DBUS_SYSTEM_BUS_ADDRESS" > "$dir/bus.log" 2>&1 &
wait_for bus test -S "$dir/bus"
network=$dir/network.txt
python3 "$here/fake-network.py" "$network" > "$dir/fake.log" 2>&1 &
wait_for "stand-in for the network" grep -q ready "$network"
tell() { dbus-send --bus="$DBUS_SYSTEM_BUS_ADDRESS" --print-reply --dest=org.porcelain.Test / "org.porcelain.Test.$1" "${@:2}" > /dev/null; }

# Sound: without it the shell would keep trying to connect.
for server in pipewire wireplumber pipewire-pulse; do
  dbus-run-session "$server" > "$dir/$server.log" 2>&1 &
  sleep 1
done
wait_for "sound server" test -S "$dir/pulse/native"

printf 'output HEADLESS-1 resolution 1600x900\ndefault_border none\n' > "$dir/sway.conf"
# A copy, without the file capability that containers refuse to run.
cp "$(command -v sway)" "$dir/sway"
"$dir/sway" -c "$dir/sway.conf" > "$dir/sway.log" 2>&1 &
wait_for sway test -S "$dir/wayland-1"
echo 'hotkey-overlay { skip-at-startup; }; gestures { hot-corners { off; }; }' > "$dir/niri.kdl"
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$dir/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$dir/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

"$shell" > "$dir/shell.log" 2>&1 &
pid=$!
wait_for "wallpaper, bar and dock" sh -c 'niri msg layers | grep -c porcelain- | grep -qx 3'
sleep 3

# Moves like a mouse, in several steps: niri uses up the first one after a popup closes.
click() {
  local step
  for step in "-9999 -9999" "$1 $2" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.2
  wlrctl pointer click left
  sleep 0.8
}
questions() { grep -c asked "$network" || true; }
threads() { cat /proc/$pid/task/*/comm; }
# Every thread's wakeups so far, without the software renderer's own threads: a real graphics
# chip has none.
wakeups() {
  local task name
  for task in /proc/$pid/task/*; do
    name=$(cat "$task/comm" 2>/dev/null) || continue
    [[ $name == llvmpipe* ]] || echo "${task##*/} $(awk '/^voluntary/ {print $2}' "$task/status") $name"
  done
}
failed=0
check() { # what, condition...
  if "${@:2}"; then echo "$1: ok"; else echo "$1: FAILED"; failed=1; fi
}

# At rest, for a minute (600 signals from the network, 2 from the battery).
asked=$(questions)
wakeups > "$dir/before"
sleep 20
tell Battery double:79.8 int64:7500
sleep 20
tell Battery double:79.6 int64:7200
sleep 20
wakeups > "$dir/after"
awk 'NR == FNR { before[$1] = $2; next } { n = $2 - before[$1]; if (n) print "  " n, $3 }' "$dir/before" "$dir/after"
total=$(awk 'NR == FNR { before[$1] = $2; next } { sum += $2 - before[$1] } END { print sum + 0 }' "$dir/before" "$dir/after")
check "$total wakeups in a minute, at most $limit" [ "$total" -le "$limit" ]
check "asks the network nothing at rest" [ "$(questions)" = "$asked" ]

# What the bar shows still follows.
tell Connected boolean:false
sleep 0.5
check "reads a lost connection" [ "$(questions)" -gt "$asked" ]
asked=$(questions)
tell Battery double:50 int64:5000
sleep 0.5
check "takes the battery from its signal" [ "$(questions)" = "$asked" ]

# The Wi-Fi list is followed only while a menu shows it.
control() { click 1546 15; }
control
asked=$(questions)
sleep 1
check "reads the Wi-Fi list while the control center is open" [ "$(questions)" -gt "$asked" ]
click 400 15
sleep 0.5
asked=$(questions)
sleep 1
check "stops when it closes" [ "$(questions)" = "$asked" ]
check "leaves no thread behind" [ "$(threads | grep -c network)" = 1 ]
check "still runs" kill -0 $pid
exit $failed
