#!/bin/bash
# Shows the banner in a real niri, without a screen: niri runs in a headless sway, both drawn in
# software. A key that switches the language shows it, a change of the languages doesn't; it goes
# away by itself, clicks go through it, and it lives with the menus and the search. One key press
# on a still screen has to show it at once and for its full time, looking at the screen itself.
#   test-banner.sh path/to/porcelain-shell
# Needs niri, sway, wlrctl, jq, grim, python3 and Mesa's software renderer.
set -euo pipefail
shell=$(realpath "$1")
here=$(dirname "$(realpath "$0")")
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
config() { # languages
  cat > "$dir/niri.kdl" <<KDL
input { keyboard { xkb { layout "$1"; }; }; }
hotkey-overlay { skip-at-startup; }
gestures { hot-corners { off; }; }
KDL
}
config us,cz
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$dir/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$dir/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

language() { niri msg action switch-layout next; }
languages_change() { config us,de; sleep 1; }
# Moves like a mouse, in several steps: niri uses up the first one after a popup closes.
click() {
  local step
  for step in "-9999 -9999" "$1 $2" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.1
  wlrctl pointer click left
}
bell() { click 1574 15; sleep 0.4; }
# The mouse goes from the desktop onto the banner and clicks: the shell must not notice.
taken=
entered() { grep -ac 'wl_pointer.*enter' "$dir/shell.log" || true; }
through() {
  local before
  for _ in $(seq 5); do
    click 800 400
    language; sleep 0.4
    before=$(entered)
    wlrctl pointer move 0 383; wlrctl pointer move 2 0; wlrctl pointer click left
    [ "$(banner)" = 1 ] || continue # too slow: it was gone already
    sleep 0.2
    [ "$(entered)" = "$before" ] || taken=1
    return
  done
  taken=1
}
# The dock's search field.
search() { click 800 857; sleep 0.4; }
super_d() { "$shell" --search; sleep 0.4; }
moment() { sleep 0.4; }
gone() { sleep 1.8; }

banner() { niri msg -j layers | jq '[.[] | select(.namespace == "porcelain-banner")] | length'; }
keyboard() { niri msg -j layers | jq -r '[.[] | select(.namespace == "porcelain-banner")][0].keyboard_interactivity // "None"'; }

failed=0
check() { # banners at the end ("any": only that the shell lives), steps...
  local expected=$1 open state=ok
  shift; taken=
  WAYLAND_DEBUG=1 "$shell" > "$dir/shell.log" 2>&1 &
  local pid=$!
  wait_for "wallpaper, bar and dock" sh -c 'niri msg layers | grep -c porcelain- | grep -qx 3'
  sleep 0.5
  for step in "$@"; do "$step" || true; done
  open=$(banner)
  if ! kill -0 "$pid" 2>/dev/null; then
    state="FAILED: the shell stopped: $(grep -a 'Protocol error' "$dir/shell.log" | tail -n 1)"
  elif [ "$expected" != any ] && [ "$open" != "$expected" ]; then
    state="FAILED: banners: $open, expected $expected"
  elif [ "$(keyboard)" != None ]; then
    state="FAILED: the banner takes the keyboard"
  elif [ -n "$taken" ]; then
    state="FAILED: the banner took the mouse"
  fi
  [ "$state" = ok ] || failed=1
  echo "$*: $state"
  kill "$pid" 2>/dev/null || true
  wait "$pid" 2>/dev/null || true
}

check 1 language moment
check 0 language gone
check 1 language moment language moment language moment
check 0 language moment language gone
check 0 languages_change moment
config us,cz
check any through
check 1 bell language moment
# The menu can take longer to open than the banner stays.
check any language bell
check any language search
check 1 super_d language moment
check 1 language moment bell language super_d language moment
check 0 bell language super_d super_d gone

# On screen: one press, no mouse, nothing else moving.
"$shell" > "$dir/shell.log" 2>&1 &
wait_for "wallpaper, bar and dock" sh -c 'niri msg layers | grep -c porcelain- | grep -qx 3'
sleep 2
for press in first second third; do
  if WAYLAND_DISPLAY=wayland-1 "$here/on-screen.py" 740 770 120 50 niri msg action switch-layout next; then
    echo "on screen, $press press: ok"
  else
    echo "on screen, $press press: FAILED"; failed=1
  fi
  sleep 1
done
exit $failed
