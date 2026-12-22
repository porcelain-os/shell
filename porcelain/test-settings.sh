#!/bin/bash
# Opens the Settings window in a real niri, without a screen: niri runs in a headless sway, both
# drawn in software. Checks that the window opens and draws, that a click on Dark changes the
# settings file and the picture, that the daemon applies it, and that the window follows a
# change made elsewhere.
#   test-settings.sh path/to/porcelain-settings [folder for the pictures]
# Needs niri, sway, wlrctl, grim and Mesa's software renderer.
set -euo pipefail
settings=$(realpath "$1")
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
# The window at a known place, at its own size.
cat > "$dir/niri.kdl" <<'K'
hotkey-overlay { skip-at-startup; }
gestures { hot-corners { off; }; }
window-rule { open-floating true; default-floating-position x=400 y=200 relative-to="top-left"; }
K
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$dir/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$dir/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

# The window's own pixels, as plain bytes: its page, a little inside its edges.
grab() { WAYLAND_DISPLAY=wayland-1 grim -t ppm -g '410,250 700x400' "$1.ppm"; }
colors() { tail -c +16 "$1.ppm" | od -An -v -t x1 -w3 | sort -u | wc -l; }
same() { [ "$(sha256sum < "$1.ppm")" = "$(sha256sum < "$2.ppm")" ]; }
in_file() { grep -q "$1" "$dir/porcelain/settings.json"; }

"$settings" --daemon > "$dir/daemon.log" 2>&1 &
daemon=$!
"$settings" > "$dir/settings.log" 2>&1 &
pid=$!
wait_for window sh -c 'niri msg windows | grep -q "App ID: \"porcelain-settings\""'
wait_for "settings file" in_file '"dark_mode": false'
sleep 1
grab "$pictures/light"
[ "$(colors "$pictures/light")" -gt 20 ] || fail "the window is empty"
echo "opens and draws: ok"

# The Dark picture. Moves like a mouse, in several steps.
for step in "-9999 -9999" "980 320" "2 0" "-2 0"; do
  # shellcheck disable=SC2086
  wlrctl pointer move $step
done
sleep 0.2
wlrctl pointer click left
wait_for "dark mode in the file" in_file '"dark_mode": true'
sleep 0.8
grab "$pictures/dark"
same "$pictures/light" "$pictures/dark" && fail "dark mode looks like light mode"
echo "dark mode: ok"
# The daemon writes the Terminal's colors.
wait_for "dark Terminal" grep -q "color-theme=dark" "$dir/porcelain/terminal.ini"
[[ $(readlink "/proc/$daemon/exe") == */porcelain-settings-daemon ]] || fail "--daemon didn't start the daemon"
echo "daemon: ok"

# A change made elsewhere shows up in the window.
sed -i 's/"dark_mode": true/"dark_mode": false/' "$dir/porcelain/settings.json"
sleep 0.8
grab "$pictures/again"
same "$pictures/dark" "$pictures/again" && fail "a change to the file didn't reach the window"
echo "follows the file: ok"

kill -0 "$pid" 2>/dev/null || fail "Settings stopped"
