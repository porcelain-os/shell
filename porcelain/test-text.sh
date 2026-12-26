#!/bin/bash
# Uses the Text Editor in a real niri, without a screen: niri runs in a headless sway, both drawn
# in software. Checks that it opens a file, that what is typed can be saved, that the menu opens,
# that a file that is open already comes to the front instead of opening twice, that unsaved text
# is there again after a crash, and that with tabs turned on a second file goes into the same
# window.
#   test-text.sh path/to/porcelain-files [folder for the pictures]
# Needs niri, sway, wtype, wlrctl, grim, jq and Mesa's software renderer.
set -euo pipefail
files=$(realpath "$1")
dir=$(mktemp -d)
pictures=${2:-$dir}
mkdir -p "$pictures" "$dir/porcelain"
export XDG_RUNTIME_DIR=$dir HOME=$dir XDG_CONFIG_HOME=$dir
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
trap 'kill $(jobs -p) 2>/dev/null || true' EXIT

fail() {
  echo "FAILED: $1"
  WAYLAND_DISPLAY=wayland-1 grim "$pictures/failed.png" || true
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
cat > "$dir/niri.kdl" <<'K'
hotkey-overlay { skip-at-startup; }
gestures { hot-corners { off; }; }
window-rule { open-floating true; }
K
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$dir/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$dir/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

windows() { niri msg --json windows; }
count() { [ "$(windows | jq length)" = "$1" ]; }
titled() { windows | jq -e --arg title "$1" 'any(.title == $title and .app_id == "porcelain-text-editor")'; }
front() { windows | jq -e --arg title "$1" 'any(.is_focused and .title == $title)'; }
says() { [ "$(cat "$1")" = "$2" ]; }
picture() { WAYLAND_DISPLAY=wayland-1 grim "$pictures/$1.png"; }
# A new keyboard comes with every call. The window needs a moment to notice it.
keys() { wtype -s 300 "$@" -s 100; }
at() { # x y, like a mouse, in several steps
  for step in "-9999 -9999" "$1 $2" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.2
}
# Under the menu's button, where the text doesn't reach.
under() { WAYLAND_DISPLAY=wayland-1 grim -g '1000,230 240x200' "$pictures/$1.png"; }
save=(-P Control_L -s 50 -k s -s 50 -p Control_L)

cd "$dir"
printf 'one\ntwo\n' > a.txt
echo other > b.txt
"$files" --text a.txt > "$dir/a.log" 2>&1 &
a=$!
wait_for "window for a file" titled a
sleep 1
picture text
keys 'Hi ' "${save[@]}"
wait_for "saved text" says a.txt $'Hi one\ntwo'
echo "opens, types and saves: ok"

under no-menu
at 1220 192
wlrctl pointer click left
sleep 0.6
under menu
picture text-menu
cmp -s "$pictures/no-menu.png" "$pictures/menu.png" && fail "the menu doesn't open"
keys -k Escape
sleep 0.4
under menu-closed
cmp -s "$pictures/no-menu.png" "$pictures/menu-closed.png" || fail "the menu doesn't close"
echo "the menu opens and closes: ok"

"$files" --text b.txt > "$dir/b.log" 2>&1 &
b=$!
wait_for "second window" titled b
wait_for "second window in front" front b
"$files" --text a.txt > "$dir/again.log" 2>&1
wait_for "first window in front again" front a
count 2 || fail "a file opened twice"
echo "an open file comes to the front: ok"
kill "$b"
wait_for "one window" count 1

sleep 0.3
keys 'never saved '
wait_for "mark for unsaved text" titled "a •"
sleep 3
kill -9 "$a"
wait_for "no window" count 0
"$files" --text > "$dir/after.log" 2>&1 &
a=$!
wait_for "unsaved text after a crash" titled "a •"
says a.txt $'Hi one\ntwo' || fail "it was saved without being asked"
sleep 1
keys "${save[@]}"
wait_for "the unsaved text" grep -q 'never saved' a.txt
echo "unsaved text comes back after a crash: ok"

echo '{"text_editor": {"tabs": true}}' > porcelain/settings.json
sleep 0.5
"$files" --text b.txt > "$dir/tab.log" 2>&1
wait_for "second file in the same window" titled b
count 1 || fail "it opened a window and not a tab"
sleep 0.5
picture tabs
echo "tabs, turned on while it runs: ok"

kill -0 "$a" 2>/dev/null || fail "the Text Editor stopped"
awk '/^Pss:/ { print "Memory: " int($2 / 1000) " MB" }' "/proc/$a/smaps_rollup"
