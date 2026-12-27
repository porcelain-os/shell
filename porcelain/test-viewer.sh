#!/bin/bash
# Uses the Viewer in a real niri, without a screen: niri runs in a headless sway, both drawn in
# software. The pictures are read by the real glycin. Checks that a picture opens in its shape, that
# its colors arrive on the screen, that the arrows, the zoom, full screen, turning and the trash
# work, that a copy can be pasted, that a broken file says so, and that what reads a picture is locked in.
# Then the same for a PDF, whose reader has to be next to porcelain-files.
# With VIDEO_DECODER=folder, where FFmpeg from Flathub is, a video is played, too. Without it, only the window
# that asks for it is looked at. It is never a part of this repository.
#   test-viewer.sh path/to/porcelain-files [folder for the pictures]
# Needs niri, sway, wtype, wlrctl, grim, jq, wl-clipboard, python3, glycin with its loaders, bubblewrap, and
# Mesa's software renderer. In a container, bubblewrap needs CAP_SYS_ADMIN.
set -euo pipefail
files=$(realpath "$1")
clips=$(realpath "$(dirname "$0")/../crates/porcelain-video/tests/clips")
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
  for _ in $(seq 300); do "${@:2}" >/dev/null 2>&1 && return; sleep 0.1; done
  fail "no $1 after 30 s"
}

printf 'output HEADLESS-1 resolution 1600x900\ndefault_border none\n' > "$dir/sway.conf"
# A copy, without the file capability that containers refuse to run.
cp "$(command -v sway)" "$dir/sway"
"$dir/sway" -c "$dir/sway.conf" > "$dir/sway.log" 2>&1 &
wait_for sway test -S "$dir/wayland-1"
cat > "$dir/niri.kdl" <<'K'
hotkey-overlay { skip-at-startup; }
prefer-no-csd
gestures { hot-corners { off; }; }
window-rule { open-floating true; }
K
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$dir/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$dir/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

windows() { niri msg --json windows; }
titled() { windows | jq -e --arg title "$1" 'any(.title == $title and .app_id == "porcelain-viewer")'; }
sized() { [ "$(windows | jq -r '.[0].layout.window_size | join("x")')" = "$1" ]; }
gone() { [ ! -e "$1" ]; }
picture() { WAYLAND_DISPLAY=wayland-1 grim "$pictures/$1.png"; }
keys() { wtype -s 300 "$@" -s 100; }
at() { # x y, like a mouse, in several steps
  for step in "-9999 -9999" "$1 $2" "2 0" "-2 0"; do
    # shellcheck disable=SC2086
    wlrctl pointer move $step
  done
  sleep 0.2
}
# The color in the middle of the screen, about: "red", "green", "blue" or "other".
middle() {
  WAYLAND_DISPLAY=wayland-1 grim -t ppm -g '796,440 8x8' "$dir/spot.ppm"
  python3 - "$dir/spot.ppm" <<'P'
import sys
data = open(sys.argv[1], "rb").read()[-192:]
r, g, b = (sum(data[i::3]) / 64 for i in range(3))
high, low = max(r, g, b), min(r, g, b)
print("other" if high - low < 80 else "red" if high == r else "green" if high == g else "blue")
P
}
is() { [ "$(middle)" = "$1" ]; }

cd "$dir"
mkdir trip
# 1.ppm is red with a green left third, 2.svg is blue, and 10.ppm is no picture.
python3 - <<'P'
wide, high = 3000, 2000
row = bytes([20, 180, 60]) * (wide // 3) + bytes([200, 30, 40]) * (wide - wide // 3)
open("trip/1.ppm", "wb").write(b"P6 %d %d 255\n" % (wide, high) + row * high)
P
echo '<svg xmlns="http://www.w3.org/2000/svg" width="30" height="20"><rect width="30" height="20" fill="#2040d0"/></svg>' > trip/2.svg
echo "not a picture" > trip/10.ppm
# A window opens in the shape of its picture, if that is there soon. On a busy computer, only a small one is.
mkdir small
python3 -c 'open("small/1.ppm", "wb").write(b"P6 1200 800 255\n" + bytes([200, 30, 40]) * 960000)'
for try in 1 2 3; do
  "$files" --view small/1.ppm > "$dir/viewer.log" 2>&1 &
  viewer=$!
  wait_for "window for a picture" titled 1.ppm
  sleep 1
  shaped=$(windows | jq -r '.[0].layout.window_size | join("x")')
  kill "$viewer"
  wait "$viewer" || true
  [ "$shaped" != 1080x720 ] || break
  [ "$try" -lt 3 ] || fail "window in the picture's shape: it is $shaped"
done
wait_for "end of the first window" bash -c '[ "$(niri msg --json windows | jq length)" = 0 ]'
"$files" --view trip/1.ppm > "$dir/viewer.log" 2>&1 &
viewer=$!
wait_for "window for a large picture" titled 1.ppm
wait_for "red in the middle" is red
at 700 500
picture buttons

# What reads it has no network, and sees nothing of the person's files.
reader=$(pgrep -f 'glycin-loaders.*glycin-' | tail -n 1)
[ -n "$reader" ] || fail "no loader is running"
[ "$(readlink "/proc/$reader/ns/net")" != "$(readlink "/proc/$viewer/ns/net")" ] || fail "the loader has the network"
[ ! -e "/proc/$reader/root$dir/trip" ] || fail "the loader sees the files"

# Copied, it is there as a picture and as a file.
keys -P Control_L -s 50 -k c -s 50 -p Control_L
wait_for "the file in the clipboard" bash -c "wl-paste -n -t text/uri-list | grep -q '^file://$dir/trip/1.ppm'"
wl-paste -n -t image/png > "$dir/copied.png"
python3 - "$dir/copied.png" <<'P' || fail "the copied picture isn't one"
import struct, sys
data = open(sys.argv[1], "rb").read()
assert data[:8] == b"\x89PNG\r\n\x1a\n" and struct.unpack(">II", data[16:24]) == (3000, 2000)
P

keys -k Right
wait_for "second picture" titled 2.svg
wait_for "blue in the middle" is blue
keys -k Right
wait_for "one that is no picture" titled 10.ppm
sleep 0.5
picture broken
keys -k Home
wait_for "red again" is red
# The left third is in the middle after moving there.
keys 1 -s 300 -k Left -k Left -k Left -k Left -k Left -k Left -k Left -k Left
wait_for "green in the middle" is green
picture large
keys 0 -s 300 r
sleep 0.6
picture turned
keys f
wait_for "full screen" sized 1600x900
sleep 0.6
picture full-screen
keys -k Escape
sleep 0.3
keys -k Delete
wait_for "the next one" titled 2.svg
wait_for "the file in the trash" gone trip/1.ppm
sleep 0.5
picture trashed
keys -P Control_L -s 50 -k z -s 50 -p Control_L
wait_for "the picture again" test -e trip/1.ppm
wait_for "its window" titled 1.ppm
wlrctl pointer move -9999 -9999
at 800 450
wlrctl pointer click right
sleep 0.6
picture menu
keys -k Escape
sleep 0.3
keys -k Escape
wait_for "end" bash -c "! kill -0 $viewer"
# What was copied outlives the window, until something else is copied.
[ "$(wl-paste -n -t text/uri-list | tr -d '\r')" = "file://$dir/trip/1.ppm" ] || fail "the copy is gone"
wl-copy other
wait_for "end of what handed it over" bash -c "! pgrep -f -- [-]-copied"
! grep -q CRITICAL "$dir/viewer.log" || fail "clean log"

# A PDF: its first page is red, the second green, and the third blue with a word on it.
python3 - <<'P'
words = b"BT /F 40 Tf 1 g 100 700 Td (Harbour) Tj ET"
pages = [b"0.8 0.1 0.1 rg 0 0 595 842 re f", b"0.1 0.7 0.2 rg 0 0 595 842 re f",
         b"0.1 0.2 0.8 rg 0 0 595 842 re f " + words]
parts = [b"<< /Type /Catalog /Pages 2 0 R >>",
         b"<< /Type /Pages /Kids [4 0 R 6 0 R 8 0 R] /Count 3 >>",
         b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>"]
for i, page in enumerate(pages):
    parts.append(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents %d 0 R"
                 b" /Resources << /Font << /F 3 0 R >> >> >>" % (5 + 2 * i))
    parts.append(b"<< /Length %d >>\nstream\n%s\nendstream" % (len(page), page))
out, places = b"%PDF-1.7\n", []
for i, part in enumerate(parts):
    places.append(len(out))
    out += b"%d 0 obj\n%s\nendobj\n" % (i + 1, part)
table = len(out)
out += b"xref\n0 %d\n0000000000 65535 f \n" % (len(parts) + 1)
out += b"".join(b"%010d 00000 n \n" % place for place in places)
out += b"trailer\n<< /Size %d /Root 1 0 R >>\nstartxref\n%d\n%%%%EOF\n" % (len(parts) + 1, table)
open("trip/trip.pdf", "wb").write(out)
P
"$files" --view trip/trip.pdf > "$dir/paper.log" 2>&1 &
viewer=$!
wait_for "window for a PDF" titled trip.pdf
wait_for "its red page" is red
at 700 500
picture pdf
reader=$(pgrep -f '^/reader' | tail -n 1)
[ -n "$reader" ] || fail "no reader is running"
[ "$(readlink "/proc/$reader/ns/net")" != "$(readlink "/proc/$viewer/ns/net")" ] || fail "the reader has the network"
[ ! -e "/proc/$reader/root$dir/trip" ] || fail "the reader sees the files"
[ "$(awk '/^Seccomp:/{print $2}' "/proc/$reader/status")" = 2 ] || fail "the reader may do anything"
keys -k Next
wait_for "its green page" is green
# From a red page to the only word there is.
keys -k Home -s 300 -P Control_L -k f -p Control_L -s 300 harbour
wait_for "its blue page" is blue
sleep 0.5
picture pdf-found
keys -k Escape -s 100 -P Control_L -k a -k c -p Control_L
wait_for "its words in the clipboard" bash -c "wl-paste -n | grep -q '^Harbour$'"
# When the reader is killed, another one goes on.
kill -9 "$reader"
keys -k Home
wait_for "the red page again" is red
keys f
wait_for "full screen" sized 1600x900
# The words let go of, then the full screen, then the window.
keys -k Escape -s 300 -k Escape -s 300 -k Escape
wait_for "end" bash -c "! kill -0 $viewer"
sleep 0.3
! pgrep -f '^/reader' || fail "end of the reader"
! grep -q 'CRITICAL\|panicked' "$dir/paper.log" || fail "clean log"

# A video: each second has another color. Without the decoder, there is a window that asks for it.
cp "$clips/h264.mp4" "$clips/hlg.mov" trip/
"$files" --view trip/h264.mp4 > "$dir/film.log" 2>&1 &
viewer=$!
wait_for "window for a video" titled h264.mp4
sleep 1
picture video-decoder-needed
keys -k Escape
wait_for "end" bash -c "! kill -0 $viewer"
if [ -n "${VIDEO_DECODER:-}" ]; then
  mkdir -p "$dir/.local/share/porcelain"
  cp -r "$VIDEO_DECODER" "$dir/.local/share/porcelain/video-decoder"
  for clip in hlg.mov h264.mp4; do
    "$files" --view "trip/$clip" > "$dir/film.log" 2>&1 &
    viewer=$!
    wait_for "window for a video" titled "$clip"
    wait_for "its red second" is red
    wait_for "its green second" is green
    wait_for "its blue second" is blue
    at 700 500
    picture "video-${clip%.*}"
    [ "$clip" = h264.mp4 ] || { keys -k Escape; wait_for "end" bash -c "! kill -0 $viewer"; }
  done
  reader=$(pgrep -f '^/reader' | tail -n 1)
  [ -n "$reader" ] || fail "no decoder is running"
  [ "$(readlink "/proc/$reader/ns/net")" != "$(readlink "/proc/$viewer/ns/net")" ] || fail "the decoder has the network"
  [ ! -e "/proc/$reader/root$dir/trip" ] || fail "the decoder sees the files"
  [ "$(awk '/^Seccomp:/{print $2}' "/proc/$reader/status")" = 2 ] || fail "the decoder may do anything"
  # Over, it goes on from the start, and stands still when it is told to.
  sleep 3
  keys -k space
  wait_for "red again" is red
  keys -k space
  sleep 1.5
  picture video-stopped
  is red || fail "it doesn't stand still"
  keys f
  wait_for "full screen" sized 1600x900
  sleep 0.6
  picture video-full-screen
  keys -k Escape -s 300 -k Escape
  wait_for "end" bash -c "! kill -0 $viewer"
  sleep 0.3
  ! pgrep -f '^/reader' || fail "end of the decoder"
fi
! grep -q 'CRITICAL\|panicked\|the processor draws' "$dir/film.log" || fail "clean log"
echo "The Viewer works."
