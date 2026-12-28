#!/bin/bash
# Shows the files on the desktop in a real niri, without a screen: niri runs in a headless sway, both
# drawn in software. Checks at an uneven scale that they are drawn, that the menu opens above a
# window, that a double click opens a folder, that Delete and Undo work, and that all of it rests.
#   test-desktop.sh path/to/porcelain-files [folder for the pictures]
# Needs niri, sway, wlrctl, wtype, grim and Mesa's software renderer.
set -euo pipefail
files=$(realpath "$1")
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

printf 'output HEADLESS-1 resolution 1600x900\ndefault_border none\n' > "$dir/sway.conf"
# A copy, without the file capability that containers refuse to run.
cp "$(command -v sway)" "$dir/sway"
"$dir/sway" -c "$dir/sway.conf" > "$dir/sway.log" 2>&1 &
wait_for sway test -S "$dir/wayland-1"
# Windows open at a known place, right of the files.
cat > "$dir/niri.kdl" <<'K'
hotkey-overlay { skip-at-startup; }
gestures { hot-corners { off; }; }
layout { focus-ring { off; }; }
output "winit" { scale 1.25; }
window-rule { open-floating true; default-floating-position x=400 y=60 relative-to="top-left"; }
K
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$dir/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$dir/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

grab() { WAYLAND_DISPLAY=wayland-1 grim -t ppm "$1.ppm"; }
# How many colors there are where: "x,y widthxheight" in the screen's pixels.
colors() { WAYLAND_DISPLAY=wayland-1 grim -t ppm -g "$1" - | tail -c +16 | od -An -v -t x1 -w3 | sort -u | wc -l; }
part() { WAYLAND_DISPLAY=wayland-1 grim -t ppm -g "$1" - | sha256sum; }
titled() { niri msg windows | grep -q "Title: \"$1\""; }
at() { # x y in the desktop's own size, like a mouse, in several steps
  for step in "-9999 -9999" "$1 $2" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.2
}

mkdir -p "$dir/Desktop/Inside"
echo hello > "$dir/Desktop/a.txt"
"$files" --desktop > "$dir/desktop.log" 2>&1 &
pid=$!
wait_for "desktop" sh -c 'niri msg layers | grep -q porcelain-desktop'
sleep 1.5
grab "$pictures/desktop"
[ "$(colors '15,52 120x128')" -gt 20 ] || fail "the folder isn't drawn"
[ "$(colors '15,187 120x128')" -gt 20 ] || fail "the file isn't drawn"
[ "$(colors '700,300 400x300')" = 1 ] || fail "something is where nothing should be"
echo "draws: ok"

at 60 90
wlrctl pointer click left
wlrctl pointer click left
wait_for "the folder's window" titled Inside
sleep 1
echo "a double click opens a folder: ok"

# Left of the window, so that the menu lies over its edge.
before=$(part '520,300 60x60')
at 380 200
wlrctl pointer click right
sleep 0.6
grab "$pictures/menu"
[ "$before" != "$(part '520,300 60x60')" ] || fail "the menu isn't above the window"
wtype -k Escape
sleep 0.6
[ "$before" = "$(part '520,300 60x60')" ] || fail "the menu stays"
echo "the menu opens above windows: ok"

at 60 200
wlrctl pointer click left
sleep 0.2
wtype -k Delete
wait_for "the file in the trash" test -e "$dir/.local/share/Trash/files/a.txt"
sleep 0.6
grab "$pictures/undo"
wtype -M ctrl -s 50 -k z -s 50 -m ctrl
wait_for "the file back" test -e "$dir/Desktop/a.txt"
echo "the trash and back: ok"

# A larger or smaller screen, and another scale.
niri msg output winit scale 1.5
sleep 1
grab "$pictures/larger"
[ "$(colors '18,63 144x153')" -gt 20 ] || fail "nothing is drawn after a new scale"
niri msg output winit scale 1.25
echo "follows the scale: ok"

# The words about the trash are gone by then.
sleep 9
ticks() { awk '{ print $14 + $15 }' "/proc/$pid/stat"; }
before=$(ticks)
sleep 5
[ $(($(ticks) - before)) -le 1 ] || fail "the desktop is busy at rest: $(($(ticks) - before)) ticks in 5 s"
echo "rests: ok"

kill -0 "$pid" 2>/dev/null || fail "the desktop stopped"
awk '/^Pss:/ { print "its memory: " int($2 / 1000) " MB" }' "/proc/$pid/smaps_rollup"
