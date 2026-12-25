#!/bin/bash
# Opens the Files window in a real niri, without a screen: niri runs in a headless sway, both
# drawn in software. Checks that the window opens and draws, that a double click opens a folder,
# that Delete and Ctrl+Z move a file to the trash and back, that it shows what others do, and that
# the windows of Disks and Properties open.
#   test-files.sh path/to/porcelain-files [folder for the pictures]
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
grab() { WAYLAND_DISPLAY=wayland-1 grim -t ppm -g '410,250 800x500' "$1.ppm"; }
colors() { tail -c +16 "$1.ppm" | od -An -v -t x1 -w3 | sort -u | wc -l; }
same() { [ "$(sha256sum < "$1.ppm")" = "$(sha256sum < "$2.ppm")" ]; }
memory() { awk -v who="$2" '/^Pss:/ { print who " memory: " int($2 / 1000) " MB" }' "/proc/$1/smaps_rollup"; }
titled() { niri msg windows | grep -q "Title: \"$1\""; }
at() { # x y, like a mouse, in several steps
  for step in "-9999 -9999" "$1 $2" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.2
}

mkdir -p "$dir/Things/Inside" "$dir/.local/state/porcelain" "$dir/porcelain"
echo hello > "$dir/Things/Inside/a.txt"
echo '{"view": 1}' > "$dir/.local/state/porcelain/files.json"
"$files" "$dir/Things" > "$dir/files.log" 2>&1 &
pid=$!
wait_for window sh -c 'niri msg windows | grep -q "App ID: \"porcelain-files\""'
wait_for "the folder's name in the title" titled Things
sleep 1
grab "$pictures/files"
[ "$(colors "$pictures/files")" -gt 20 ] || fail "the window is empty"
echo "opens and draws: ok"

# The first row of the list.
at 760 335
wlrctl pointer click left
wlrctl pointer click left
wait_for "the folder inside" titled Inside
echo "a double click opens a folder: ok"

sleep 0.5
wlrctl pointer click left
sleep 0.2
wtype -k Delete
wait_for "the file in the trash" test -e "$dir/.local/share/Trash/files/a.txt"
[ ! -e "$dir/Things/Inside/a.txt" ] || fail "the file is still there"
# With the key itself: Slint goes by it.
wtype -P Control_L -s 50 -k z -s 50 -p Control_L
wait_for "the file back" test -e "$dir/Things/Inside/a.txt"
echo "the trash and back: ok"

sleep 1
grab "$pictures/before"
echo new > "$dir/Things/Inside/b.txt"
sleep 0.8
grab "$pictures/after"
same "$pictures/before" "$pictures/after" && fail "a new file doesn't show"
echo "follows the folder: ok"

# As another window turns it on and off. Nothing here may do anything as root.
touch "$dir/porcelain-files/sudo"
sleep 0.8
grab "$pictures/sudo"
same "$pictures/after" "$pictures/sudo" && fail "sudo mode doesn't show"
rm "$dir/porcelain-files/sudo"
sleep 0.8
grab "$pictures/no-sudo"
same "$pictures/after" "$pictures/no-sudo" || fail "sudo mode still shows"
echo "follows sudo mode: ok"

"$files" --disks > "$dir/disks.log" 2>&1 &
disks=$!
wait_for "Disks window" sh -c 'niri msg windows | grep -q "App ID: \"porcelain-disks\""'
wait_for "its title" titled Disks
sleep 1
grab "$pictures/disks"
same "$pictures/after" "$pictures/disks" && fail "the Disks window draws nothing"
kill -0 "$disks" 2>/dev/null || fail "Disks stopped"
echo "Disks opens and draws: ok"
memory "$disks" "Disks'"
kill "$disks"

echo x > "$dir/about me.txt"
printf '%s\0' "$dir/about me.txt" | "$files" --properties > "$dir/properties.log" 2>&1 &
properties=$!
wait_for "Properties window" titled "about me.txt"
sleep 1
grab "$pictures/properties"
same "$pictures/after" "$pictures/properties" && fail "the Properties window draws nothing"
kill -0 "$properties" 2>/dev/null || fail "Properties stopped"
echo "Properties opens and draws: ok"
memory "$properties" "Properties'"
rm "$dir/about me.txt"
for _ in $(seq 50); do kill -0 "$properties" 2>/dev/null || break; sleep 0.1; done
kill -0 "$properties" 2>/dev/null && fail "Properties stays when its file is gone"
echo "it closes when the file is gone: ok"

kill -0 "$pid" 2>/dev/null || fail "Files stopped"
memory "$pid" "Files'"
