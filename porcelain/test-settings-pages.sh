#!/bin/bash
# Uses every control of the Night light, Mouse, Touchpad, Keyboard, Power and Files pages with the
# keyboard, in a real niri without a screen, and checks what the settings file says after each.
# The settings daemon runs too. With a niri that has SetInput, niri must follow the languages.
#   test-settings-pages.sh path/to/porcelain-settings [folder for the pictures]
# Needs niri, sway, wtype, grim, jq, dbus-daemon, python3-dbus, python3-gobject, xkeyboard-config
# and Mesa's software renderer.
set -euo pipefail
settings=$(realpath "$1")
here=$(dirname "$(realpath "$0")")
dir=$(mktemp -d)
pictures=${2:-$dir}
mkdir -p "$pictures" "$dir/porcelain"
export XDG_RUNTIME_DIR=$dir/run HOME=$dir XDG_CONFIG_HOME=$dir XDG_STATE_HOME=$dir/.local/state
mkdir -m 700 "$XDG_RUNTIME_DIR"
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman LIBGL_ALWAYS_SOFTWARE=1
trap 'kill $(jobs -p) 2>/dev/null || true' EXIT
file=$dir/porcelain/settings.json
status=$XDG_RUNTIME_DIR/porcelain/status.json

fail() {
  echo "FAILED: $1"
  [ -f "$file" ] && jq -c '{input, night_light, power}' "$file"
  WAYLAND_DISPLAY=wayland-1 grim "$pictures/failed.png" || true
  tail -n 20 "$dir"/*.log
  exit 1
}
wait_for() { # what, command...
  for _ in $(seq 100); do "${@:2}" >/dev/null 2>&1 && return; sleep 0.1; done
  fail "no $1 after 10 s"
}

# The system: a bus with a battery, and a computer that can sleep.
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=$dir/bus
dbus-daemon --session --nofork --nopidfile --address="$DBUS_SYSTEM_BUS_ADDRESS" > "$dir/bus.log" 2>&1 &
wait_for bus test -S "$dir/bus"
python3 "$here/fake-system.py" "$dir/system.log" > "$dir/fake.log" 2>&1 &
wait_for "stand-ins for the system" grep -q ready "$dir/system.log"

printf 'output HEADLESS-1 resolution 1600x900\ndefault_border none\n' > "$dir/sway.conf"
# A copy, without the file capability that containers refuse to run.
cp "$(command -v sway)" "$dir/sway"
"$dir/sway" -c "$dir/sway.conf" > "$dir/sway.log" 2>&1 &
wait_for sway test -S "$XDG_RUNTIME_DIR/wayland-1"
cat > "$dir/niri.kdl" <<'K'
input { keyboard { xkb { layout "us"; }; }; }
hotkey-overlay { skip-at-startup; }
gestures { hot-corners { off; }; }
window-rule { open-floating true; default-floating-position x=400 y=200 relative-to="top-left"; }
K
WAYLAND_DISPLAY=wayland-1 niri -c "$dir/niri.kdl" > "$dir/niri.log" 2>&1 &
wait_for niri compgen -G "$XDG_RUNTIME_DIR/niri.*.sock"
NIRI_SOCKET=$(compgen -G "$XDG_RUNTIME_DIR/niri.*.sock")
WAYLAND_DISPLAY=$(basename "$NIRI_SOCKET" | cut -d. -f2)
export NIRI_SOCKET WAYLAND_DISPLAY

"$settings" --daemon > "$dir/daemon.log" 2>&1 &
wait_for "status" grep -q '"battery": true' "$status"
sleep 0.5
real=$(cat "$status")
echo "what the daemon found: $(jq -c . <<< "$real")"
display=$(jq -r '.night_light | keys[0]' <<< "$real")

# Everything the pages can ask for, whatever this niri can do: they only write the file.
can() { # jq changes
  jq "$1" <<< "$real" > "$status.new"
  mv "$status.new" "$status"
}
all=".night_light[\"$display\"] = true | .input = true | .touchpad = true | .right_click = true | .touchpad_buttons = false"
can "$all"

pid=
windows() { niri msg --json windows | jq length; }
none() { [ "$(windows)" = 0 ]; }
some() { [ "$(windows)" != 0 ]; }
# The pages from the top, as far as the daemon can do them. The names of the groups can't be chosen.
pages() {
  jq -r '(.night_light | any) as $night
    | ["Appearance", "Dock", "Control Center", "Notifications", "Wi-Fi", "Bluetooth", "VPN", "Displays",
      (select($night) | "Night light"), "Sound", (select(.input) | "Keyboard", "Mouse"),
      (select(.input and .touchpad) | "Touchpad"), "Shortcuts", "Printers", "Files", "Default apps",
      "Startup apps", "Users", "Lock screen", "Privacy", "Accessibility", "Storage", "Power", "Update",
      "Date and time", "Language", "About"][]' "$status"
}
page() { # which one
  local before
  before=$(pages | grep -nx "$1") || fail "no page called $1"
  if [ -n "$pid" ]; then
    kill "$pid"
    wait "$pid" 2>/dev/null || true
    wait_for "closed window" none
  fi
  "$settings" > "$dir/settings.log" 2>&1 &
  pid=$!
  wait_for window some
  sleep 1
  # wtype brings a keymap of its own for each key. A new window only learns of it when it changes,
  # and would take the same key as the last one for another.
  press Shift_L
  for _ in $(seq $((${before%%:*} - 1))); do press Down; done
}
press() { # keys
  local key
  for key in "$@"; do wtype -k "$key"; sleep 0.15; done
}
say() { # name, jq expression, what it must be
  local got
  for _ in $(seq 30); do
    got=$(jq -c "$2" "$file")
    if [ "$got" = "$3" ]; then echo "$1: ok"; return; fi
    sleep 0.1
  done
  fail "$1: $2 is $got, not $3"
}
same() { cmp -s "$pictures/$1.png" "$pictures/$2.png"; }
picture() { sleep 0.4; WAYLAND_DISPLAY=wayland-1 grim -g '400,200 720x480' "$pictures/$1.png"; }

page "Night light"
press Tab space
say "night light on" .night_light.enabled true
press Tab; wtype 21; sleep 0.3; wtype 30
say "night light from" .night_light.start '"21:30"'
press Tab; wtype 06; sleep 0.3; wtype 15
say "night light to" .night_light.end '"06:15"'
press Tab End
say "strongest" .night_light.strength 100
press Home
say "weakest" .night_light.strength 10
picture night-light
press Right Right
say "in between" '.night_light.strength > 10 and .night_light.strength < 40' true

pointer() { # mouse or touchpad, whether usual scrolling is "natural"
  press Tab End
  say "$1: fastest pointer" ".input.$1.speed" "$(jq -n 1.0)"
  press Home
  say "$1: slowest pointer" ".input.$1.speed" "$(jq -n -- -1.0)"
  press Tab End
  say "$1: fastest scrolling" ".input.$1.scroll_speed" "$(jq -n 4.0)"
  press Home
  say "$1: slowest scrolling" ".input.$1.scroll_speed" 0.25
  press Tab Right
  say "$1: scrolls the other way" ".input.$1.natural_scroll" "$([ "$2" = true ] && echo false || echo true)"
  press Left
  say "$1: scrolls the usual way" ".input.$1.natural_scroll" "$2"
}
page "Mouse"
pointer mouse false
press Tab space
say "mouse: left-handed" .input.mouse.left_handed true
picture mouse

page "Touchpad"
pointer touchpad true
press Tab space
say "touchpad: no tapping" .input.touchpad.tap_to_click false
press Tab Right
say "touchpad: right click with two fingers" .input.touchpad.right_click '"two_fingers"'
# Two fingers have no left and right to swap, so the last row is gone: the keyboard goes round to
# the list of pages.
picture touchpad-two-fingers
press Tab space
say "touchpad: also while typing" .input.touchpad.ignore_while_typing false
press Tab space
sleep 0.3
say "two fingers: nothing is left-handed" .input.touchpad.left_handed false
# Unless another touchpad has real buttons.
can "$all | .touchpad_buttons = true"
sleep 0.6
page "Touchpad"
press Tab Tab Tab Tab Tab Tab Tab space
say "touchpad: left-handed" .input.touchpad.left_handed true
can "$all"
page "Touchpad"
press Tab Tab Tab Tab Tab Left
say "touchpad: right click in the corner" .input.touchpad.right_click '"corner"'
say "the mouse stays as it was" .input.mouse.speed "$(jq -n -- -1.0)"
picture touchpad

# The languages. "Add a language" opens a list with a search.
names() { niri msg --json keyboard-layouts | jq -c .names; }
follows() { # what niri must say, if it can
  jq -e .input <<< "$real" > /dev/null || return 0
  for _ in $(seq 30); do [ "$(names)" = "$1" ] && return; sleep 0.1; done
  fail "niri has $(names), not $1"
}
page "Keyboard"
say "the installer's language stays" .input.keyboard.layouts null
press Tab Return
wtype "czech qw"
sleep 0.3
picture add-a-language
press Return
say "added a language" .input.keyboard.layouts '[{"layout":"us","variant":""},{"layout":"cz","variant":"qwerty"}]'
follows '["English (US)","Czech (QWERTY)"]'
picture keyboard
# The Engine key is explained by the first three windows that show it. Both languages come first,
# then the row that adds one, the explanation, and the shortcut.
seen=$HOME/.local/state/porcelain/engine-key-seen
explained() { # how many times
  for _ in $(seq 30); do [ "$(cat "$seen")" = "$1" ] && break; sleep 0.1; done
  [ "$(cat "$seen")" = "$1" ] || fail "the Engine key was explained $(cat "$seen") times, not $1"
  echo "explained $1 of 3 times: ok"
}
explained 1
page "Keyboard"
explained 2
press Tab Tab Tab Tab
picture engine-key-icon
press Return
picture engine-key
cmp -s "$pictures/engine-key-icon.png" "$pictures/engine-key.png" && fail "nothing explains the Engine key"
press Escape
page "Keyboard"
explained 3
page "Keyboard"
explained 3
press Tab Tab Tab Tab Return Down Return
say "Alt + Shift" .input.keyboard.switch_shortcut '"alt_shift"'
press Return Down Return
say "Caps Lock" .input.keyboard.switch_shortcut '"caps_lock"'
press Return Down Return
say "no shortcut" .input.keyboard.switch_shortcut '"none"'
press Return Up Up Up Return
say "Engine key + Space" .input.keyboard.switch_shortcut '"super_space"'
press Tab End
say "longest wait" .input.keyboard.repeat_delay 1000
press Home
say "shortest wait" .input.keyboard.repeat_delay 200
press Tab End
say "fastest repeat" .input.keyboard.repeat_rate 45
press Home
say "slowest repeat" .input.keyboard.repeat_rate 5
page "Keyboard"
press Tab Delete
# (Moving one needs a held key or button, which no virtual device here can do.)
say "removed a language" .input.keyboard.layouts '[{"layout":"cz","variant":"qwerty"}]'
follows '["Czech (QWERTY)"]'
picture keyboard-one

page "Power"
press Tab Return Down Down Down Return
say "screen on battery" .power.battery.screen_off 30
say "sleep moves along" .power.battery.sleep 30
press Tab Return Down Return
say "sleep on battery" .power.battery.sleep 60
press Tab Return Up Return
say "screen on the charger" .power.charger.screen_off 5
press Tab Return Up Return
say "sleep on the charger" .power.charger.sleep 120
say "the battery's times stay" .power.battery '{"screen_off":30,"sleep":60}'
picture power

# The credits come from a file of the system. Without one there is nothing to open.
credits=/usr/share/porcelain/credits
if [ ! -e "$credits" ] && [ "$(id -u)" = 0 ]; then
  page "About"
  picture about-without-credits
  mkdir -p "${credits%/*}"
  printf '// A note\n# Built on\nniri: The window system\n\n# People\nAnna: Logo\nBen\n' > "$credits"
  page "About"
  picture about
  cmp -s "$pictures/about.png" "$pictures/about-without-credits.png" && fail "About: no Credits"
  press Tab Return
  picture credits
  cmp -s "$pictures/about.png" "$pictures/credits.png" && fail "Credits didn't open"
  rm "$credits"
  echo "Credits: ok"
fi

# Pages that would do nothing aren't there. The open one goes when its touchpad does, and the
# mouse's opens.
page "Touchpad"
can "$all | .right_click = false"
sleep 0.6
press Tab Tab Tab Tab Tab space
say "real buttons: no right click to choose" .input.touchpad.ignore_while_typing true
page "Touchpad"
can "$all | .touchpad = false"
sleep 0.6
press Tab Tab Tab Tab space
say "unplugged: the mouse's page opened" .input.mouse.left_handed false
say "unplugged: the touchpad's settings stay" .input.touchpad.left_handed true
can '.input = false'
page "Power"
press Tab Return Up Return
say "older niri: Power is still there" '.power.battery.screen_off' 15

page "Files"
press Tab space
say "Text Editor: tabs" .text_editor.tabs true
press space
say "Text Editor: a window for each file" .text_editor.tabs false
press Tab Return Down Return
say "Text Editor: saves every minute" .text_editor.save_after 1
press Return Down Down Return
say "Text Editor: never saves by itself" .text_editor.save_after '"never"'
press Return Up Up Up Return
say "Text Editor: saves after half a minute" .text_editor.save_after 0.5

# A color, and one of the user's own.
page "Appearance"
press Tab Tab Tab Tab space
say "a color" .appearance.accent '"#A3485E"'
press Tab Tab Tab Tab Tab space
say "an own color" .appearance.accent '"#A3485E"'
press Tab Tab Home
say "as gray as it goes" .appearance.accent '"#A3A3A3"'

page "Appearance"
press Tab Tab Tab space
say "Porcelain's color again" .appearance.accent null

# The control center: what it has, and in which order.
page "Control Center"
press Tab Delete
say "a control less" .control_center.items '["dark_mode","brightness","volume","battery"]'

# The wallpaper: Porcelain's own, one of the user's, and back.
page "Appearance"
picture wallpaper-ours
own=$dir/.local/share/porcelain/wallpaper-1.png
mkdir -p "${own%/*}"
WAYLAND_DISPLAY=wayland-1 grim "$own"
jq --arg own "$own" '.wallpaper = $own' "$file" > "$file.new"
mv "$file.new" "$file"
sleep 1.5
picture wallpaper-own
same wallpaper-ours wallpaper-own && fail "the own wallpaper doesn't show"
# Past the picture of the mode and the seven colors.
press Tab Tab Tab Tab Tab Tab Tab Tab Tab Tab Return
say "the wallpaper is ours again" .wallpaper null
[ ! -e "$own" ] || fail "the old wallpaper stays forever"
picture wallpaper-back

# Sudo mode in Files: only where its helper is, and for an administrator.
export PORCELAIN_FILES_HELPER=$dir/helper
"$here/fake-files-helper.py" "$PORCELAIN_FILES_HELPER" > "$dir/helper.log" 2>&1 &
wait_for helper test -S "$PORCELAIN_FILES_HELPER"
cat > "$dir/administrator" <<A
#!/usr/bin/python3
import grp, os
os.setgroups([grp.getgrnam("wheel").gr_gid])
os.execv("$settings", ["$settings"])
A
chmod +x "$dir/administrator"
settings=$dir/administrator
can '.input = false'
page "Files"
sleep 0.5
picture files
# Nothing can always be on before it is allowed: Tab goes past that one.
press Tab space
sleep 1.6
picture files-no-password
press space
sleep 1.6
picture files-allowed
press Tab space
say "Files: always in sudo mode" .files.always_sudo true
picture files-always
press Shift_L Tab Tab Tab space
sleep 0.8
picture files-taken-back
same files-no-password files-allowed && fail "Files: the password didn't turn it on"
same files-allowed files-always && fail "Files: always doesn't show"
same files-taken-back files-always && fail "Files: it can't be taken back"
echo "Files: allowed and taken back: ok"

kill -0 "$pid" 2>/dev/null || fail "Settings stopped"
