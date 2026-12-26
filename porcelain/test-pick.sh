#!/bin/bash
# Opens and saves files like programs do: through the system's real portal, with niri's own list of
# who answers it, in a real niri. That one runs in a headless sway, both drawn in software. The Text
# Editor saves a new file and opens one. Then the portal is asked with every option, twice at once,
# and when things break: our window is killed, or never comes up and GTK's has to help out.
#   test-pick.sh path/to/porcelain-files [folder for the pictures]
# Needs niri, sway, wtype, wlrctl, grim, jq, Mesa's software renderer, dbus-daemon, python3-gobject-base
# and xdg-desktop-portal with its backends for GTK and GNOME, which are in the image, too.
set -euo pipefail
here=$(dirname "$(realpath "$0")")
files=$(realpath "$1")
dir=$(mktemp -d)
pictures=${2:-$dir}
home=$dir/home
export XDG_RUNTIME_DIR=$dir HOME=$home XDG_CONFIG_HOME=$home/.config XDG_DATA_HOME=$home/.local/share
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
export XDG_CURRENT_DESKTOP=niri GTK_A11Y=none
mkdir -p "$pictures" "$home/Documents/Trips" "$XDG_CONFIG_HOME/xdg-desktop-portal"
trap 'kill $(jobs -p) 2>/dev/null || true; pkill -f "$files --p" || true' EXIT
trap 'echo "FAILED at line $LINENO"' ERR

fail() {
  echo "FAILED: $1"
  WAYLAND_DISPLAY=wayland-1 grim "$pictures/failed.png" || true
  niri msg --json windows || true
  tail -n 25 "$dir"/*.log
  exit 1
}
wait_for() { # what, command...
  for _ in $(seq 150); do "${@:2}" >/dev/null 2>&1 && return; sleep 0.1; done
  fail "no $1 after 15 s"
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
of() { windows | jq -e --arg app "$1" 'map(select(.app_id == $app))'; }
count() { [ "$(of "$1" | jq length)" = "$2" ]; }
titled() { windows | jq -e --arg title "$1" 'any(.title == $title and .app_id == "porcelain-text-editor")'; }
front() { windows | jq -e --arg app "$1" 'any(.is_focused and .app_id == $app)'; }
picture() { WAYLAND_DISPLAY=wayland-1 grim "$pictures/$1.png"; }
# A new keyboard comes with every call. The window needs a moment to notice it. Two with the same
# keys are the same for niri, and a window that came between them never hears what the keys are. So
# they take turns with a key of their own, which does nothing.
own=Shift_L
keys() {
  if [ $own = Shift_L ]; then own=Shift_R; else own=Shift_L; fi
  wtype -s 400 -P $own -s 20 -p $own -s 20 "$@" -s 100
}
at() { # "x y", like a mouse, in several steps
  for step in "-9999 -9999" "$1" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.3
}
with_ctrl() { keys -P Control_L -s 50 -k "$1" -s 50 -p Control_L; }
ours=porcelain-file-window
gtk=xdg-desktop-portal-gtk
opens() { wait_for "window for files" front $ours; sleep 0.7; }
closes() { wait_for "end of the window for files" count $ours 0; }
ask() { "$here/ask-portal.py" "$@"; }
answers() { wait_for "answer" test -s "$dir/answer"; jq -e "$1" "$dir/answer" > /dev/null || fail "$(cat "$dir/answer") isn't $1"; }

# As the package installs it.
mkdir -p "$XDG_DATA_HOME"/{dbus-1/services,xdg-desktop-portal/portals}
cp "$here/../data/portal/porcelain.portal" "$XDG_DATA_HOME/xdg-desktop-portal/portals"
service=org.freedesktop.impl.portal.desktop.porcelain.service
installed() { # what to start it with
  sed "s|^Exec=/usr/bin/porcelain-files|Exec=$*|" "$here/../data/dbus/$service" > "$dir/new-service"
  mv "$dir/new-service" "$XDG_DATA_HOME/dbus-1/services/$service"
}
installed "$files"
bus() {
  dbus-daemon --session --nofork --nopidfile --address="unix:path=$dir/bus$1" > "$dir/bus$1.log" 2>&1 &
  bus=$!
  wait_for "session bus" test -S "$dir/bus$1"
  export DBUS_SESSION_BUS_ADDRESS="unix:path=$dir/bus$1"
}

# ---- niri's list as it comes: GNOME's window needs Files from GNOME, which isn't there

list=$(find /usr/share/xdg-desktop-portal /etc/xdg/xdg-desktop-portal -name niri-portals.conf 2>/dev/null | tail -1) || true
[ -n "$list" ] || fail "niri has no list"
if ! grep -q "FileChooser=porcelain" "$list"; then
  bus 0
  "$files" --text > "$dir/lost.log" 2>&1 &
  lost=$!
  wait_for "the Text Editor" front porcelain-text-editor
  sleep 1
  with_ctrl s
  wait_for "a reason in the log" grep -q "no window for files" "$dir/lost.log"
  sleep 0.7
  picture nobody-answers
  kill $lost $bus
  wait_for "end of the Text Editor" count porcelain-text-editor 0
  echo "nobody answers, and the Text Editor says so: ok"
  # What the image adds.
  cp "$list" "$XDG_CONFIG_HOME/xdg-desktop-portal/niri-portals.conf"
  echo "org.freedesktop.impl.portal.FileChooser=porcelain;gtk;" >> "$XDG_CONFIG_HOME/xdg-desktop-portal/niri-portals.conf"
fi
rm -rf "$home/.local/state"
bus 1

# ---- The Text Editor

"$files" --text > "$dir/text.log" 2>&1 &
wait_for "the Text Editor" front porcelain-text-editor
sleep 1
keys 'Dear Anna'
with_ctrl s
opens
picture save
niri msg --json windows | jq -e --arg ours $ours '
  def middle: .layout | [.tile_pos_in_workspace_view[0] + .tile_size[0] / 2, .tile_pos_in_workspace_view[1] + .tile_size[1] / 2];
  (map(select(.app_id == $ours))[0]) as $child | (map(select(.app_id != $ours))[0]) as $parent |
  $child.is_floating and ([$child | middle, ($parent | middle)] | transpose | all((.[0] - .[1]) | fabs < 3))
' > /dev/null || fail "it isn't in the middle of the window that asks"
# The part before the ending is chosen.
keys 'Letter' -k Return
closes
wait_for "the saved file" test -s "$home/Documents/Letter.txt"
[ "$(cat "$home/Documents/Letter.txt")" = "Dear Anna" ] || fail "something else was saved"
wait_for "its name in the title" titled Letter
echo "a new text is saved: ok"

echo other > "$home/Documents/Notes.txt"
with_ctrl o
opens
picture open
keys n
keys -k Return
closes
wait_for "the other file" titled Notes
echo "a text is opened: ok"
with_ctrl o
opens
keys -k Escape
closes
grep -q "no window for files" "$dir/text.log" && fail "Cancel counts as broken"
echo "Escape: ok"

# ---- Every option

printf x > "$home/Documents/a.png"
printf x > "$home/Documents/b.png"
ask OpenFile '{
  "multiple": GLib.Variant("b", True),
  "accept_label": GLib.Variant("s", "_Upload"),
  "filters": GLib.Variant("a(sa(us))", [("Text", [(0, "*.txt")]), ("Pictures", [(1, "image/png")])]),
  "current_filter": GLib.Variant("(sa(us))", ("Pictures", [(1, "image/png")])),
  "choices": GLib.Variant("a(ssa(ss)s)", [("small", "Smaller", [], "true"), ("as", "As", [("j", "JPEG"), ("p", "PNG")], "p")]),
  "current_folder": GLib.Variant("ay", b"'"$home"'/Documents\0"),
}' > "$dir/answer" &
opens
with_ctrl a
sleep 0.4
picture options
keys -k Return
closes
answers '.[0] == 0 and (.[1].uris | map(split("/")[-1]) == ["a.png", "b.png"])
  and .[1].choices == [["small", "true"], ["as", "p"]] and .[1].current_filter[0] == "Pictures"'
echo "several files, types and choices: ok"

ask SaveFiles '{"files": GLib.Variant("aay", [b"a.png\0", b"c d.png\0"])}' > "$dir/answer" &
opens
picture save-several
keys -k Return
sleep 0.8
picture taken
# Keep both: only the one that is there already gets a number.
keys -k Tab -k Tab -k Return
closes
answers '.[0] == 0 and (.[1].uris | map(split("/")[-1]) == ["a%20%282%29.png", "c%20d.png"])'
echo "several to save, and both are kept: ok"

ask OpenFile '{"directory": GLib.Variant("b", True)}' > "$dir/answer" &
opens
keys -P Alt_L -s 50 -k Up -s 50 -p Alt_L
sleep 0.5
picture folder
wlrctl pointer move -9999 -9999
niri msg action focus-window --id "$(of $ours | jq '.[0].id')"
keys -k Return
sleep 0.5
niri msg action close-window
closes
answers '.[0] == 1'
echo "closed with the x: ok"

# ---- When something breaks

ask OpenFile '{}' 4 > "$dir/answer" &
opens
closes
wait_for "answer" test -s "$dir/answer"
[ "$(cat "$dir/answer")" = "taken back" ] || fail "it wasn't taken back"
echo "a program takes its question back: ok"

ask OpenFile > "$dir/first" &
wait_for "the first window" count $ours 1
sleep 0.7
one=$(pgrep -f "$files --pick")
ask OpenFile > "$dir/answer" &
wait_for "the second window" count $ours 2
sleep 0.7
kill -9 "$one"
wait_for "answer" test -s "$dir/first"
jq -e '.[0] == 2' "$dir/first" > /dev/null || fail "$(cat "$dir/first") for a window that was killed"
count $ours 1 || fail "both windows are gone"
keys -k Escape
answers '.[0] == 1'
echo "one of two windows breaks: ok"

pkill -f "$files --portal"
installed /usr/bin/env WAYLAND_DISPLAY=nowhere "$files"
sleep 0.5
ask SaveFile '{"current_name": GLib.Variant("s", "gtk.txt"), "current_folder": GLib.Variant("ay", b"'"$home"'/Documents\0")}' > "$dir/answer" &
wait_for "GTK's window" front $gtk
sleep 1
picture gtk
# Its button "Save" is in its top right corner.
at "$(of $gtk | jq -r '.[0].layout | "\(.tile_pos_in_workspace_view[0] + .tile_size[0] - 46) \(.tile_pos_in_workspace_view[1] + 23)"')"
wlrctl pointer click left
answers '.[0] == 0 and (.[1].uris[0] | endswith("/gtk.txt"))'
echo "GTK's window helps out: ok"

# It isn't there for nothing.
pss() { awk '/^Pss:/ { print int($2 / 1000) " MB" }' "/proc/$1/smaps_rollup"; }
echo "Memory while nobody asks: $(pss "$(pgrep -f "$files --portal")")"
for _ in $(seq 400); do pgrep -f "$files --portal" > /dev/null || { echo "ends by itself: ok"; exit; }; sleep 0.1; done
fail "it never ends"
