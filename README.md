# Porcelain shell

The desktop of [Porcelain OS](https://github.com/porcelain-os/porcelain-os): the wallpaper, the top bar and
the dock; Settings, Files, Disks, Text Editor and Viewer; the login screen, the password window and the
Terminal commands. The widget column comes later. It is written in Rust on the Wayland layer-shell protocol, so it runs on niri (Porcelain's compositor,
[porcelain-os/niri](https://github.com/porcelain-os/niri)) and on other wlroots or Smithay
compositors.

## porcelain-shell

One program draws the wallpaper, the top bar and the dock. They share one Wayland connection, one GPU
context, one niri event stream and one settings watcher, so together they cost one process's
memory. Each is still its own set of layer surfaces with its own namespace
(`porcelain-wallpaper`, `porcelain-bar`, `porcelain-dock`, `porcelain-banner`, `porcelain-notice`), so niri styles them
apart.

```kdl
spawn-at-startup "porcelain-shell"
```

## The wallpaper

Porcelain's light or dark wallpaper (`/usr/share/backgrounds/porcelain/porcelain-light.png` and
`porcelain-dark.png`), filling every output behind everything else. Switching dark mode
crossfades from one to the other in 250 ms, together with the bar and the dock. The compositor
scales the picture and keeps it on the GPU: the shell draws nothing between switches and holds
no copy. The two files must be the same size, or they switch without the fade.

## The top bar

The top bar, 30 px tall, on every output:

- Left: one dot per desktop in use on that output (one with windows, or the one you're on);
  the active one is a pill. Click a dot to switch. The dots are liquid (the deck's
  "Motion · Gooey" slide, drawn by a small GLES shader): switching desktops moves the pill as
  one drop that stretches and gathers again, and a desktop you leave empty melts away. Resting
  on the dots grows a faint pill out of the last one that pinches off like a drop; clicking it
  goes to a new desktop. Reduce motion turns all of this into short fades.
- Center: the date and time ("Tue 8 Dec  13:41").
- Right: the network (Wi-Fi, Ethernet, or Wi-Fi off when not connected), sound (muted when
  there is no output), the battery with its percentage, the control center and notifications.
  Only the battery hides, on machines that have none.

Clicking a status icon opens its menu under it (click again, Esc or a click elsewhere closes it):

- Network: turn Wi-Fi on or off, see nearby networks, join one (a password field opens for a
  new secured network), and the Ethernet state.
- Sound: a volume slider (click the speaker in it to mute) and the output to play on. HDMI and
  DisplayPort outputs are listed while a screen is plugged in, by the screen's name.
  Scrolling on the sound icon changes the volume too.
- Battery: the percentage and the time left or until full.
- Control center: separate pieces of clear glass. Wi-Fi and dark mode (click to turn on or off),
  the screen's brightness, the volume (click the speaker to mute), the battery's time left, and
  a way to Settings. What the machine doesn't have is left out: no brightness without a
  built-in screen, and the Ethernet state instead of Wi-Fi without a Wi-Fi card.
- Notifications: the newest ones with how long ago they came; a click opens one, the × removes it
  and "Clear" all of them. A dot on the bell says that there is something new.

Menus are popups of the bar (xdg_popup), so the compositor closes them on an outside click and
gives them the keyboard while open. Joining networks goes through NetworkManager, which asks
polkit; an active local session is allowed by default. The brightness is set through logind,
which allows the active session, and followed (inotify) only while the control center is open.
The control center tells niri where its pieces are (ext_background_effect_v1), so only they
blur, not the gaps between them.

Looks follow the Porcelain design deck: Red Hat Display, thin 1 px Feather icons, the glass
material (white 55% light, 8% dark, over niri's blur) and a solid color with Reduce
transparency. Hovering a dot, an icon or a menu row fades in a soft glow (150 ms in, 220 ms
out).

It is event-driven and never polls: it wakes for Wayland input, a real-time timer at the start
of each minute, D-Bus signals (NetworkManager, UPower), PipeWire events (through its
PulseAudio interface), niri's IPC event stream, and inotify on the settings. Frames are drawn
with OpenGL ES through EGL, and only the parts that changed are sent to the compositor.

### Appearance

Dark mode, Reduce transparency and Reduce motion are in the settings file (see
porcelain-settings below), under `appearance`. The bar and the dock apply a change as soon as
the file is saved, and the settings daemon passes it on: to niri for its title bars, and dark
mode to the Terminal and GTK apps.

### Design tokens

Every color, size, font size and timing comes from Porcelain's design tokens:
`crates/porcelain-theme` is generated from them and copied in, and `porcelain_ui::theme` gives
the values the shell's names. Don't edit `crates/porcelain-theme` (a test checks it against its
`MANIFEST`), and don't write a design value into the shell's code (`tests/design_values.rs`
fails on hex colors, literal durations and size or time constants set to numbers). A number
that isn't design, such as a D-Bus timeout, says so with `// not a design value`.

### Motion

Timings follow the design deck's Motion slides, on one curve (the "calm glide",
cubic-bezier(0.22, 1, 0.36, 1)), and every animation picks up from where it is when it is
interrupted. Switches slide in 220 ms, their knob stretching while pressed and settling a little;
a click or scroll on a slider eases in 120 ms while dragging follows the pointer; rows that
appear or go fade in 150 ms while the menu's height eases in 200 ms; dark mode crossfades in
250 ms and Reduce transparency in 150 ms. With Reduce motion, anything that slides, stretches or
settles becomes a plain 120 ms fade; hover glows and slider feedback stay. Menus fading and
growing in, and fading out, is drawn by the compositor.

### niri

The bar's layer-shell namespace is `porcelain-bar`. Porcelain OS's niri config blurs it:

```kdl
layer-rule {
    match namespace="^porcelain-bar$"
    background-effect {
        blur true
        xray false
    }
    popups {
        geometry-corner-radius 12
        background-effect {
            blur true
        }
    }
}
```

### Preview (bar)

`porcelain-shell --preview bar.png [--dark] [--reduce-transparency] [--scale 2] [--hover]
[--menu network|sound|battery|control|notifications]` draws the bar, and a menu open under its icon,
with sample content into a PNG, without a compositor. Previews are a development feature,
left out of the RPM: run them with
`cargo run -p porcelain-shell --features preview -- --preview bar.png`. The package's
`porcelain-shell --preview` draws a small check image of the bar's pieces instead.

## The banner

A small pill at the bottom of the screen that shows for a moment what a key changed: the volume,
the sound off, the microphone off or on, the screen's brightness, or the keyboard language with
all of them side by side and the new one filled.

<img src="docs/banner-light.png" width="49%" alt="Keyboard language, light"> <img src="docs/banner-dark.png" width="49%" alt="Volume, dark">

- Every press shows it, also when nothing changes, as at full volume: otherwise it isn't clear
  whether the key works.
- It shows for keys only. A change in a menu, in Settings or by an app doesn't show it.
- Pressing again changes the banner that is there, and it stays 1.2 s from the last press's
  picture.
- It sits 96 px above the screen's edge, whether the dock is there or not, and 24 px over a
  full-screen window. Clicks go through it and it never takes the keyboard.
- It exists only while it shows: at rest there is no surface and no timer.

The volume, microphone and brightness keys come from niri (`shell-key`, a Porcelain addition),
over a connection of their own. The shell makes the change itself, so a held key loses no steps
and the shell knows of every press. Each bind has a command too, which niri runs
while no shell is listening, so the keys work without it:

```kdl
XF86AudioRaiseVolume allow-when-locked=true { shell-key "volume-up" "wpctl" "set-volume" "@DEFAULT_AUDIO_SINK@" "0.1+" "-l" "1.0"; }
```

The names are `volume-up`, `volume-down`, `mute`, `microphone-mute`, `brightness-up` and
`brightness-down`. The language needs no bind of its own: niri reports it when a key switches it.

It is a popup of an invisible surface on the overlay layer, so niri draws its glass and its motion
as for menus. `banner::Panel::show` takes what to show. With `RUST_LOG=debug`, the shell logs how long
after the key each banner was drawn and shown. niri logs when it got on the screen, and for how long:
`popup of porcelain-banner on screen ...` and `... gone after ...`.

## Notifications

Apps send them over D-Bus (`org.freedesktop.Notifications`, the same as on other Linux desktops). Each
is a card at the top right, in a layer-shell surface of its own (`porcelain-notice`). niri slides it
in and fades it out, and the shell moves the others.

- A card stays 6 s, longer while the pointer is on it, and until it is answered if the app asks for
  that or calls it urgent. At most three are there at once.
- It has the app's icon, the app's own words (no markup) and up to two of its buttons. A click on the
  card tells the app, or brings its window to the front.
- Nothing pops up while a menu of the top bar is open or a window fills the whole screen; it goes
  straight into the list behind the bell. Urgent ones always show.
- The shell's own: the battery is low (10% and 5%).

To try one: `notify-send -A reply=Reply "Title" "Text"`.

## The dock

The dock at the bottom of every output: a compact glass bar 12 px above the bottom edge,
60 px tall, centered and as wide as what it holds. Each app's icon stands on a small tile of
glass; new ones grow in and closed ones narrow away (220 ms), and the dock widens and narrows with
them.

- Left: the launcher button (the Porcelain logo, no box) and the search field.
- Search: Windows 10's behavior with Porcelain's look. Clicking the field or the logo, or
  Super+D (`porcelain-shell --search`, which tells the running shell over
  `$XDG_RUNTIME_DIR/porcelain-shell.sock`), puts the caret in the field and opens a glass panel
  above it listing the apps. Typing shows the best match and the other apps that match (by
  name, then the desktop entry's Keywords and GenericName). Up and Down move the glowing
  selection, Enter opens it (or focuses it, if it's open), Esc or a click elsewhere closes
  search.
- Then a thin line and the pinned apps (Terminal and Settings by default; see Settings below),
  then every other open app, each with its own icon and a dot under it while it has a window.
  Clicking an
  app focuses its window (cycling through its windows, and restoring a minimized one), or
  starts it; starting pulses its glow. Apps come from their `.desktop` files; icons from the
  hicolor theme (SVG or PNG), and Porcelain's own apps are drawn as 1 px Feather glyphs.
- The tiles (`dock/tile.rs`, the search results have them too): another app's icon stands on the
  same tile as ours. One that fills its square becomes the tile: the empty edge around it and its
  corners are cut. One with little color that would vanish, pale in light mode or dark in dark mode,
  gets the opposite tile. The limits are design tokens (`app-tile`).
  This is found out the first time an icon is shown, and again when the apps are read again.
- No trash until there is a file manager.

It never magnifies. Its namespace is `porcelain-dock`; niri blurs it with a 16 px corner radius.

`porcelain-shell --preview-dock dock.png [--dark] [--scale 1.5] [--hover] [--grow 0..1]
[--search QUERY] [--icon FILE]...` draws it with sample apps, with `--search` the results panel
above it, and with `--icon` how an app's icon sits on its tile
(also a development feature: `cargo run -p porcelain-shell --features preview -- --preview-dock …`).

## porcelain-settings

![Settings in light mode](docs/settings-light.png)
![Settings in dark mode](docs/settings-dark.png)

The Settings app, a window drawn with [Slint](https://slint.dev) (its app id is
`porcelain-settings`):

- Appearance: light or dark, Reduce transparency, Reduce motion.
- Displays: each connected display's resolution, refresh rate, and text and app size. Sizes that
  would leave no room for this window aren't offered. A new resolution or refresh rate goes back
  after 15 seconds unless somebody can see to keep it.
- Night light: on or off, from when to when, and how strong. It says when it comes on or goes off
  next, and which displays can't do it.
- Dock: the pinned apps. Drag them into order (or Alt with the arrow keys), remove them (the x,
  or Delete), and add others.
- Mouse and Touchpad, a page each: speed, scrolling, left-handed, and for a touchpad tapping, a
  right click in the corner or with two fingers, and a rest while typing.
- Keyboard: up to four languages, in order, from a list with a search; the shortcut that switches
  between them; how long a key is held before it repeats, and how fast then. People see the Super
  key as the Engine key; an info icon explains it the first three times (counted in
  `~/.local/state/porcelain/engine-key-seen`).
- Power: when the screen turns off and the computer sleeps, on battery and plugged in. Sleep never
  comes before the screen's time, so neither setting is without effect.
- About: the version, the computer (its name, device, processor, graphics, memory, storage, and
  the day the system is from), and Credits. What isn't known is left out.
  The credits are the file `CREDITS` in the porcelain-os repository, which the system has as
  `/usr/share/porcelain/credits`.

Nothing is there only for show. A page or a row that would do nothing on this computer isn't
there (`src/pages.rs`), going by the daemon's status below: no Touchpad page without a touchpad,
no "Right click" on one with real buttons, no battery times without a battery.

No text explains what a setting does: its name does. Small text only says how things are now, why
something doesn't work, or what went wrong.

There is no Save button: every change is written at once to
`~/.config/porcelain/settings.json`, which the settings daemon, the bar and the dock follow. The
window follows the file too, so it can also be edited by hand; a file that can't be read is kept
as `settings.broken.json` when Settings writes a new one. Settings also lists the connected
displays in it, with the resolutions they offer.

```json
{
  "appearance": { "dark_mode": false, "reduce_transparency": false, "reduce_motion": false },
  "displays": {
    "Virtual-1": {
      "resolution": "1920x1080",
      "scale": 1.25,
      "available": ["1920x1080@60", "1280x800@59.81"]
    }
  },
  "dock": { "pinned": ["foot", "porcelain-settings"] },
  "input": {
    "mouse": { "natural_scroll": false, "speed": 0.0, "scroll_speed": 1.0, "left_handed": false },
    "touchpad": {
      "natural_scroll": true, "speed": 0.0, "scroll_speed": 1.0, "left_handed": false,
      "tap_to_click": true, "right_click": "corner", "ignore_while_typing": true
    },
    "keyboard": {
      "layouts": [{ "layout": "us", "variant": "" }, { "layout": "cz", "variant": "qwerty" }],
      "switch_shortcut": "super_space", "repeat_delay": 600, "repeat_rate": 25
    }
  },
  "night_light": { "enabled": false, "start": "20:00", "end": "07:00", "strength": 50 },
  "power": {
    "battery": { "screen_off": 5, "sleep": 15 },
    "charger": { "screen_off": 10, "sleep": "never" }
  },
  "text_editor": { "tabs": false, "save_after": 0.5 },
  "wallpaper": "/home/anna/.local/share/porcelain/wallpaper-1798480000.png"
}
```

Every field can be left out; except for `layouts` and `switch_shortcut`, these are the defaults,
and without `wallpaper` it is Porcelain's own, light or dark.

`porcelain-settings --daemon` runs with the session (as `porcelain-settings-daemon`, a small
program without the window) and applies the file at login and each time
it is saved: the appearance and the displays through niri's IPC (`scale` makes everything
bigger: 1.25 is 125%), and dark mode to the apps that don't read this file:

- The Terminal (foot): `~/.config/porcelain/terminal.ini`, which the OS's `foot.ini` includes,
  says which colors new ones start with; open ones get foot's signal to switch.
- GTK apps: `color-scheme` in `org.gnome.desktop.interface` (Flatpaks get it through the settings
  portal), and for GTK 3 apps the `Adwaita-dark` theme, unless another theme was picked.

A resolution the display doesn't offer, or a scale outside 0.5 to 4, is skipped, so a typo
never leaves the screen black. The dock follows `pinned` as soon as the file is saved.

The window is in `crates/porcelain-settings/ui`, made of the parts in
[`crates/porcelain-kit`](crates/porcelain-kit/README.md): no control is drawn here, and no color,
size or time is a value of its own (`tests/design_values.rs` checks that). Everything can be done
with the keyboard, and screen readers get every control. A new page is a file with a `Page` in
it, plus its name and icon in `src/pages.rs` and one line that shows it in `settings.slint`; what
it reads and changes goes in `state.slint`.

Behind the window, niri blurs what the glass shows:

```kdl
window-rule {
    match app-id="^porcelain-settings$"
    background-effect {
        blur true
        xray false
    }
}
```

## Text Editor

`porcelain-files --text [files...]`, a part of the program of Files so that it costs little room. Its
app id is `porcelain-text-editor`. Every window is a process of its own; they find each other over
sockets in `$XDG_RUNTIME_DIR/porcelain/text-editor`, so a file that is open already comes to the front.

- The text is a rope and only the lines in sight are laid out, so typing costs the same in a file of
  any size. The part without a window is `crates/porcelain-text`.
- A file is saved next to the old one, made safe on the disk, and then takes its place: after a power
  cut there is the old one or the new one. Where that can't be, it is written in place.
- What isn't saved is kept in `~/.local/state/porcelain/text-editor`, readable only by its owner, 2
  seconds after a change (bigger files less often), and is there again after a crash.
- UTF-8, UTF-16, Windows-1250, 1251 and 1252, ISO 8859-2, and both kinds of line endings are recognized
  and kept.
- It never writes as root. A file that only the system can change is read only, with "Save a copy".
- Tabs are off; `text_editor.tabs` in the settings turns them on.
- A file is saved by itself half a minute after a change (`text_editor.save_after`: minutes, or
  "never"). Not one that has no name yet, or that another program changed meanwhile.

## Viewer

`porcelain-files --view files...`, a part of the program of Files, too. Its app id is
`porcelain-viewer`. With one file, the arrows go through the pictures beside it.

- Pictures are read by [glycin](https://gitlab.gnome.org/GNOME/glycin): a small program for each kind,
  in a bubblewrap without the network and without the person's files. Glycin's way without one is never
  used. What comes back is checked before anything is drawn, and nothing takes more than 500 MB.
- The library is only opened with the first picture. Files itself starts without it.
- The next and the previous picture are read ahead, as large as the window needs them.
- Turning a JPEG changes only the note which side is up, so nothing is lost. Other kinds are turned
  while they are open.
- The glass under the buttons is worked out from the picture for every step, since the window can't
  see through itself.

PDFs open in a window of their own.

- `porcelain-pdf-reader` reads them, with [hayro](https://github.com/LaurenzV/hayro). It runs in a
  bubblewrap without the network and with no file but the PDF, and gives up all but a few system calls
  before it looks at it. It only draws parts of pages and lists their letters; a page's scripts and
  forms don't run. What it says is checked, too.
- A page that takes longer than 5 s or too much memory stays empty, and the others go on.
- Only what is seen is drawn, and the page before and after. Of a page that is very large on the
  screen, the part in the window is.
- Finding ignores accents and joined letters, and finds words that go on in the next line.
- It opens a PDF where it was left (`~/.local/state/porcelain/viewer.json`), and shows it again
  when another program saves it.

Videos do, too.

- There is no decoder in here, and there never may be one: some of what videos use is patented. The
  first video asks for it, and `flatpak` downloads FFmpeg from Flathub (`codecs-extra`), only for
  this person, to `~/.local/share/porcelain/video-decoder`. It stays as it is; nothing updates it.
- `porcelain-files --get-video-decoder` does the same for another program, without a window. It writes `size`
  in bytes, `at` from 0 to 1, and `done` or `failed` with the reason, each in a line; SIGTERM stops it.
- `/usr/share/porcelain/video-decoder`, which the image brings, says which version was tried. When
  Flathub no longer has that one, it is the newest of the same series.
- `porcelain-video-decoder` uses it, in a bubblewrap without the network and with no file but the
  video, and gives up all but a few system calls before it looks at it. What it says is checked, too.
- That FFmpeg was built with 29 libraries that no video needs. `libporcelain_video_nothing.so` stands
  in for all of them; `porcelain/video-names.sh` lists them.
- The graphics chip turns the pictures into colors, HDR included, and the sound is the clock. While
  a video is paused, nothing runs.
- `porcelain-video-decoder --try folder videos...` plays videos as fast as it can, to try a decoder.

## The settings daemon

Besides passing settings on, it does what needs someone there all the time. It sleeps until
something happens; nothing polls.

- Mouse, touchpad and keyboard: `input` goes to niri (`SetInput`; a niri without it only costs a
  line in the log). Without `layouts`, the keyboard layout chosen in the installer stays. There
  can be four, which `switch_shortcut` goes through: `super_space`, `alt_shift`, `caps_lock` or
  `none`. Until one is picked, the installer's shortcut stays too, or it's Super+Space for layouts
  set here. `right_click` is `corner` or `two_fingers`, for a touchpad that is one big button.
- Night light: the displays get warmer between `start` and `end` (the same time is all day), up
  to 2500 K at strength 100. It fades in and out over five minutes, and within a second when it's
  changed by hand. It follows the clock and the time zone, and a display that is plugged in
  later. By day, a newly chosen strength shows for two seconds. It uses niri's gamma control,
  which only real displays have.
- Screen and sleep: after this many minutes without anyone using the computer (or `"never"`), the
  screen turns off and the computer goes to sleep, with separate times on battery and on the
  charger. Apps that keep the screen on, such as video players, are respected, through Wayland,
  `org.freedesktop.ScreenSaver` or logind. After every sleep, whatever caused it (a closed lid,
  the power button, the time above), the screen comes back on by itself. There is no lock screen
  yet: the computer wakes up to the desktop.

What the settings can't do on this computer is in `$XDG_RUNTIME_DIR/porcelain/status.json`
(`porcelain_settings::status`): `night_light` tells for each display whether it can be tinted,
`input` whether niri takes the settings, `battery` whether there is one, `touchpad` whether there
is one now, `right_click` whether one can do both right clicks (niri's `Touchpads` request says so;
an older niri doesn't), `touchpad_buttons` whether one has real buttons, and `sleep` whether the
computer can. `porcelain_settings::layouts` lists the keyboard layouts with their names.

## Apps from the internet
A double click on a `.deb` or `.rpm` file opens `porcelain-files --install file`. The work is done by
[`crates/porcelain-apps`](crates/porcelain-apps/README.md): a small Debian and a small Fedora in the person's own
folder, each downloaded when it is first needed. `data/apps` is what we know about some apps.

## The password window

It asks for the password when a program needs an administrator. `crates/porcelain-password` has two
programs:

- `porcelain-password` is the session's polkit agent, a small user service. It waits for polkit's
  questions, asks one after the other, and never sees a password.
- `porcelain-password-window` exists only while a question is open. It gives the password to
  polkit's own helper and to nobody else. The letters stay in a piece of memory that never goes to
  the disk and is wiped; Slint gets the dots, or the text while the eye is on.

Neither can be read by the person's other programs, and neither leaves a core dump. A question ends
when it's answered or cancelled, or when the program that asked is gone.

What Porcelain itself asks for has our own words (`src/words.rs`). Everything else has polkit's, and
under them the program that asks. Its name counts only if it comes from `/usr`; others show their
path.

The listener is setgid `porcelain-password`, a group nobody is in, and the window inherits it. A
program can't give itself that group, so the window knows the listener by it, and a compositor can
know the window. That's why the user service must not have `NoNewPrivileges`, or a sandbox setting
that turns it on. The window gives the group back as soon as it's connected. A window that anyone
else starts has no group and ends at once, and so does a listener that isn't the service.

A setgid program can be started by anyone, so both first throw away what they inherit: the
environment (all but the desktop's name and the language), open files, the folder, signals. The
system bus's address is fixed in the code. A window that hangs for ten seconds ends itself, and the
listener ends one that was stopped. That counts as no answer.

## The Terminal commands

`crates/porcelain-commands` is one small program, `/usr/libexec/porcelain-commands`, installed
under each command's name. Nothing of it runs when no command does. The commands say little: the
result, the state or what is wrong.

What they do is in their help: `help` lists them after bash's own commands, and `help stimulant`
and `stimulant --help` show the same text, which is in `HELP` in each command's file. bash's `help`
only knows its own commands, so `data/profile/porcelain-help.sh` puts a function in front of it,
only in a Terminal. Everything that isn't ours goes on to bash's.

| Command | What it does |
| --- | --- |
| `about` | Porcelain's version and the computer, the same as Settings' About |
| `stimulant` | Keeps the computer awake |
| `ereset` | Restarts the bar, the dock and the settings daemon. `ereset all` restarts niri, and so closes every app |
| `speed` | Download and upload speed |
| `lockdown` | No network, camera, microphone or location, until `lockdown off` |
| `packets` | Which app talks to which address, live |
| `update`, `unupdate` | bootc's upgrade and rollback |
| `open` | Opens files, folders and links in the right app |
| `brew` | Homebrew, installed the first time |

`stimulant` has the flags of macOS's caffeinate, and times in words (`2h`, `until 18:00`). It holds
logind's locks, which the settings daemon follows. What differs: `-s` also holds with the lid
closed, and only while charging; `-m` has no effect, because Porcelain never turns disks off, and
says so.

`lockdown` is `porcelain-lockdown.service`: starting it turns lockdown on, which everyone at the
computer may do, and stopping it turns it off, which needs an administrator. It survives a restart.
Other programs use `porcelain_ui::lockdown`: `load()` says whether it's on and what is really off
(checked after switching, not assumed), and `watcher()` wakes when it changes. Bluetooth keyboards
and mice stop working, so the command asks first. Programs that already run as root could undo it.

`packets` sees the first bytes of each packet, finds the owner in `/proc`, and takes names from
systemd-resolved. An app that looks up names by itself shows with plain addresses.

`update` starts `porcelain-update.service`, whose progress is in `/run/porcelain/update.json`.
`unupdate` leaves `/var/lib/porcelain/updates-held`, which keeps the system from updating by
itself until the next `update`.

`speed` moves at most 100 MB each way, to and from speed.cloudflare.com.

`tests/commands/check.py` checks what each command really does, in a running Porcelain OS.
CI runs it in a virtual machine (`tests/commands/vm.py`).

## Building

Needs Rust and the development files for cairo, pango, EGL, Wayland, xkbcommon, libpulse and
D-Bus
(see `porcelain/porcelain-shell.spec`).

```bash
cargo build --release
cargo test
```

`porcelain/test-wakeups.sh target/release/porcelain-shell` counts the shell's wakeups in a minute at
rest, next to a network that never stops talking: at most 12.
`porcelain/test-popups.sh target/release/porcelain-shell` clicks through the menus and search in
a real niri without a screen (it needs niri, sway and wlrctl), and
`porcelain/test-settings.sh target/release/porcelain-settings` opens Settings there, clicks, and
checks the picture and the settings file (it needs grim too).
`porcelain/test-settings-pages.sh target/release/porcelain-settings` uses every control of the
Night light, Mouse, Touchpad, Keyboard, Power and Files pages with the keyboard, and checks what the
settings file says after each.
`porcelain/test-login.sh target/release/porcelain-login` logs two made-up people in on the login screen,
with a stand-in for greetd. It writes to system folders, so it only runs in a container.
`porcelain/test-text.sh target/release/porcelain-files` writes in the Text Editor, saves, opens its
menu, and ends it in the middle of a sentence to see that the text comes back.
`porcelain/test-apps.sh target/release` installs small apps in both ways, with everything that can go wrong. It needs a
computer of its own, like a container.
`porcelain/test-viewer.sh target/release/porcelain-files` opens pictures and PDFs in the Viewer with
the real loaders, looks at the colors on the screen, and checks that what reads them has no network.
For PDFs, `porcelain-pdf-reader` has to be next to it. With `VIDEO_DECODER=folder` it plays videos, too;
`porcelain/get-video-decoder.sh folder` downloads one from Flathub. The tests of the video crates want it in
`PORCELAIN_VIDEO_DECODER`, and skip what needs it without.
`porcelain/test-daemon.sh target/release/porcelain-settings-daemon` lets the screen turn off and the
computer "sleep", with stand-ins for logind and UPower (see the script for what it needs). CI runs
all of them.

`porcelain/test-password.sh target/release` answers, cancels and attacks the password window with a
real polkit and a made-up person. It changes the system it runs on, so it needs a container with
systemd that is thrown away. CI runs it with the package.

## Releases

CI builds x86_64 and aarch64 RPMs on every push. A tag `v<version>-<release>` (for example
`v0.1.0-1`, where the version matches `Cargo.toml` and the spec) publishes them as a GitHub
Release with a `SHA256SUMS` file; porcelain-os pins the release in its `build_files/build.sh`.

## License

The code is GPL-3.0-or-later ([LICENSE](LICENSE)).

The Porcelain OS name, logo and other artwork (here, the logo and the pictures in `docs/`) are
© 2026 Porcelain OS, all rights reserved, and are not covered by the GPL: see
[ASSETS-LICENSE.md](ASSETS-LICENSE.md).

The icons are Feather's (feathericons.com, MIT: [LICENSES/feather.txt](LICENSES/feather.txt));
those of the wired network, the mouse, the touchpad and the keyboard are Lucide's (lucide.dev, ISC:
[LICENSES/lucide.txt](LICENSES/lucide.txt)). None is our own: tests compare each with its original
in [icons/](icons/README.md).

Settings uses Slint under its GPL-3.0-only option, so the `porcelain-settings` program as a
whole is under GPL version 3.
