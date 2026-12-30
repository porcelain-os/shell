#!/bin/bash
# Clicks through the bar's menus and the dock's search in a real niri, without a screen:
# niri runs in a headless sway, both drawn in software. Two popups may never be open at once:
# niri answers that with a protocol error, which ends the shell.
#   test-popups.sh path/to/porcelain-shell
# Needs niri, sway, wlrctl and Mesa's software renderer.
set -euo pipefail
shell=$(realpath "$1")
dir=$(mktemp -d)
export XDG_RUNTIME_DIR=$dir HOME=$dir XDG_CONFIG_HOME=$dir
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
trap 'kill $(jobs -p) 2>/dev/null || true' EXIT

wait_for() { # what, command...
  for _ in $(seq 100); do "${@:2}" >/dev/null 2>&1 && return; sleep 0.1; done
  echo "No $1 after 10 s"; tail -n 20 "$dir"/*.log; exit 1
}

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

# The dock is as wide as the apps in it: always these two, whatever is installed here.
apps=$dir/.local/share/applications
mkdir -p "$apps" "$dir/porcelain"
for app in one two; do
  printf '[Desktop Entry]\nType=Application\nName=%s\nExec=true\n' "$app" > "$apps/$app.desktop"
done
echo '{ "dock": { "pinned": ["one", "two"] } }' > "$dir/porcelain/settings.json"

# Moves like a mouse, in several steps: niri uses up the first one after a popup closes.
click() { # x y [button]
  local step
  for step in "-9999 -9999" "$1 $2" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.2
  wlrctl pointer click "${3:-left}"
  sleep 0.8
}
bell() { click 1574 15; }
control() { click 1546 15; }
sound() { click 1518 15; }
empty_bar() { click 400 15; }
search() { click 800 857; }
logo() { click 628 857; }
app() { click 921 857 right; }
super_d() { "$shell" --search; sleep 0.8; }

# The popups open at the end, from the shell's own protocol log. Fails if two ever were.
open_popups() {
  awk 'match($0, /xdg_popup[#@][0-9]+\.(grab|destroy)/) {
    split(substr($0, RSTART, RLENGTH), call, ".")
    if (call[2] == "destroy") { delete open[call[1]]; next }
    for (other in open) { print "two at once"; exit }
    open[call[1]]
  }
  END { n = 0; for (popup in open) n++; print n }' "$dir/shell.log" | head -n 1
}

failed=0
check() { # popups open at the end, steps...
  local expected=$1 open state=ok
  shift
  WAYLAND_DEBUG=1 "$shell" > "$dir/shell.log" 2>&1 &
  local pid=$!
  wait_for "wallpaper, bar and dock" sh -c 'niri msg layers | grep -c porcelain- | grep -qx 3'
  sleep 0.5
  for step in "$@"; do "$step" || true; done
  open=$(open_popups)
  if ! kill -0 "$pid" 2>/dev/null; then
    state="FAILED: the shell stopped: $(grep -a 'Protocol error' "$dir/shell.log" | tail -n 1)"
  elif [ "$open" != "$expected" ]; then
    state="FAILED: popups open: $open, expected $expected"
  fi
  [ "$state" = ok ] || failed=1
  echo "$*: $state"
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}

check 1 bell
check 1 search
check 1 bell sound
check 1 control
check 1 sound control
check 0 control empty_bar
check 1 search control
check 1 bell search
check 1 search bell
check 1 bell super_d
check 0 bell super_d super_d
check 1 super_d bell
check 1 bell super_d bell search
check 0 search empty_bar
check 1 logo
check 1 app
check 1 logo app
check 1 logo bell
check 1 app control
check 1 bell logo
check 1 search app
check 1 logo search
check 1 app super_d
check 0 app empty_bar
exit $failed
