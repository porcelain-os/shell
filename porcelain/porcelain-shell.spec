# The Porcelain OS shell (github.com/porcelain-os/shell).
# Built by .github/workflows/rpm.yml through porcelain/build-rpm.sh.

# One package, no debuginfo subpackage. Cargo strips debug info but keeps
# symbols, so panic backtraces still name functions; rpm's strip is off.
%global debug_package %{nil}
%global __strip /bin/true

%{!?porcelain_release: %global porcelain_release 0.dev}
%{!?commit: %global commit unknown}

Name:           porcelain-shell
Version:        0.13.0
Release:        %{porcelain_release}%{?dist}
Summary:        The Porcelain OS desktop shell

# The code is GPL-3.0-or-later. Slint, which draws Settings, is used under GPL-3.0-only; the
# other vendored crates and the Feather (MIT) and Lucide (ISC) icon paths bring the rest. The
# logo and the Settings icon are Porcelain OS artwork, all rights reserved (ASSETS-LICENSE.md).
License:        GPL-3.0-or-later AND GPL-3.0-only AND Apache-2.0 AND BSD-2-Clause AND BSD-3-Clause AND ISC AND MIT AND Unicode-3.0 AND Unlicense AND Zlib AND LicenseRef-Porcelain-All-Rights-Reserved
URL:            https://github.com/porcelain-os/shell
# git archive of the source, and its crates from `cargo vendor`.
Source0:        porcelain-shell-%{version}.tar.gz
Source1:        porcelain-shell-%{version}-vendor.tar.xz
Source2:        vendor.toml

ExcludeArch:    %{ix86}

BuildRequires:  cargo >= 1.95
BuildRequires:  rust >= 1.95
BuildRequires:  gcc
BuildRequires:  pkgconfig(cairo)
BuildRequires:  pkgconfig(cairo-gobject)
BuildRequires:  pkgconfig(dbus-1)
BuildRequires:  pkgconfig(egl)
BuildRequires:  pkgconfig(fontconfig)
BuildRequires:  pkgconfig(libpulse)
BuildRequires:  pkgconfig(pango)
BuildRequires:  pkgconfig(pangocairo)
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  pkgconfig(wayland-egl)
BuildRequires:  pkgconfig(xkbcommon)
# The tests draw text in the interface font.
BuildRequires:  redhat-display-fonts

# The interface font from the design deck.
Requires:       redhat-display-fonts
# fc-cache, for the font weight rule.
Requires(post): fontconfig
Requires(postun): fontconfig
# Battery status (started on demand through D-Bus).
Requires:       upower
# The names of the keyboard layouts.
Requires:       xkeyboard-config
# The names of the graphics chips, for About.
Requires:       hwdata
# GPU drivers, loaded at run time.
Requires:       mesa-dri-drivers
Requires:       mesa-libEGL

%description
The Porcelain OS desktop shell, drawn on the GPU as layer-shell clients: the
wallpaper, the top bar (workspaces, the date and time, Wi-Fi, sound, battery and
notifications) and the dock (app search, pinned and open apps); and Settings, a
window for the appearance, the displays and the dock.

%prep
%autosetup -n porcelain-shell-%{version} -a1
mkdir -p .cargo
cat %{SOURCE2} >> .cargo/config.toml

%build
# Fedora's build flags force full debuginfo; use the workspace's release
# profile instead.
unset RUSTFLAGS
export CARGO_PROFILE_RELEASE_STRIP=debuginfo
# Only what is installed: the gallery stays out.
cargo build --release --frozen --offline -p porcelain-shell -p porcelain-settings

%install
install -Dpm0755 target/release/porcelain-shell -t %{buildroot}%{_bindir}
install -Dpm0755 target/release/porcelain-settings -t %{buildroot}%{_bindir}
install -Dpm0755 target/release/porcelain-settings-daemon -t %{buildroot}%{_bindir}
install -Dpm0644 data/logo.png -t %{buildroot}%{_datadir}/porcelain-shell
install -Dpm0644 data/porcelain-settings.desktop -t %{buildroot}%{_datadir}/applications
install -Dpm0644 data/porcelain-settings.svg -t %{buildroot}%{_datadir}/icons/hicolor/scalable/apps
# Red Hat Display's weights, corrected so Medium text gets the Medium face.
install -Dpm0644 data/fontconfig/62-porcelain-redhat-weights.conf -t %{buildroot}%{_datadir}/fontconfig/conf.avail
install -dm0755 %{buildroot}%{_sysconfdir}/fonts/conf.d
ln -s %{_datadir}/fontconfig/conf.avail/62-porcelain-redhat-weights.conf %{buildroot}%{_sysconfdir}/fonts/conf.d/

# The weight rule applies when fonts are scanned, so rebuild the font cache.
%post
fc-cache -sf >/dev/null 2>&1 || :

%postun
fc-cache -sf >/dev/null 2>&1 || :

%files
%license LICENSE ASSETS-LICENSE.md LICENSES/feather.txt LICENSES/lucide.txt
%doc README.md
%{_bindir}/porcelain-shell
%{_bindir}/porcelain-settings
%{_bindir}/porcelain-settings-daemon
%{_datadir}/porcelain-shell/
%{_datadir}/applications/porcelain-settings.desktop
%{_datadir}/icons/hicolor/scalable/apps/porcelain-settings.svg
%{_datadir}/fontconfig/conf.avail/62-porcelain-redhat-weights.conf
%config(noreplace) %{_sysconfdir}/fonts/conf.d/62-porcelain-redhat-weights.conf

%changelog
* Thu Dec 24 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.13.0-1
- A small glass pill at the bottom of the screen shows what a key changed: the
  volume, the sound or the microphone off or on, the brightness, the keyboard
  language. It needs a niri with shell-key for all but the language; niri runs
  its own commands for the keys while the shell isn't there
- The shell sleeps while NetworkManager talks: only what can change the network
  icon wakes it, and it follows the Wi-Fi list only while a menu shows it
- The battery's news comes with its values, so it wakes the shell once, not six
  times, and the bar isn't drawn again when only the time left changed
- The Settings icon is Feather's gear

* Thu Dec 24 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.12.0-1
- Settings is made of the design kit's parts: glass switches, choices, lists
  and drop-downs, light and dark. What it does is the same
- Settings: the keyboard moves between the dock's apps with the arrows, and
  Delete takes one out. The page follows the keyboard
- Settings has new pages: Night light, Mouse, Touchpad, Keyboard and Power. Only
  what works on the computer is there
- About shows more: the computer's name, graphics, storage, and the day the
  system is from. The version is Porcelain's own
- New in the settings file, applied at once:
  mouse, touchpad and keyboard (with a niri that has SetInput), night light, and
  when the screen turns off and the computer goes to sleep
- The screen turns off after 5 minutes on battery and 10 on the charger, and on
  battery the computer goes to sleep after 15. Playing video keeps it on

* Wed Dec 23 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.11.0-1
- New colors in light mode: the accent is a quiet green-blue, and small text a
  touch cooler
- Settings' window is clearer glass in light mode (44%)

* Wed Dec 23 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.10.1-1
- Sound: HDMI and DisplayPort outputs with no screen plugged in are hidden, and
  appear as soon as one is. They show the screen's name, or "HDMI"
- Sound: an output shared by speakers and headphones is named after the one in
  use

* Wed Dec 23 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.10.0-1
- Settings is a window: Appearance (light or dark, Reduce transparency, Reduce
  motion), Displays (resolution, refresh rate, size), Dock (add, remove and
  drag the pinned apps) and About. Changes apply at once. It used to open the
  settings file in Text Editor

* Tue Dec 22 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.9.0-1
- The control center: a new icon left of the bell opens separate pieces of
  clear glass with Wi-Fi, dark mode, screen brightness, volume, the battery
  and a way to Settings
- The volume slider in the Sound menu is the same thin line with a glass knob
- Clicking an empty spot on the top bar closes an open menu

* Tue Dec 22 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.8.0-1
- Dark mode switches everything: the shell draws the wallpaper (instead of
  swaybg) and crossfades between the light and dark one, and the settings
  daemon switches open and new Terminals and GTK apps
- Animations always draw their last frame. When a frame came late, the top bar
  and the dock could stop partway between light and dark

* Tue Dec 22 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.7.1-1
- Fix a crash since 0.7.0: opening search with a menu of the bar open (or the
  other way round) ended the shell. Pressing one panel now closes the other's
  popup, and so does Super+D

* Mon Dec 21 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.7.0-1
- The top bar and the dock are one program, porcelain-shell, sharing one
  Wayland connection, GPU context, niri event stream and settings watcher;
  porcelain-bar and porcelain-dock are gone (Super+D runs
  porcelain-shell --search)

* Mon Dec 21 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.6.0-1
- Every color, size and timing comes from Porcelain's design tokens; a test
  fails on one written into the code
- Dark mode, Reduce transparency and Reduce motion are set in settings.json
  ("appearance"); the settings daemon passes them to niri

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.5.2-1
- Red Hat Display's weights are corrected in fontconfig, so Medium text gets
  the Medium face (it used to fall back to Regular, and Bold to SemiBold)
- The --preview renderers are left out of the package (a development feature)
- Dependencies come from one workspace table; unused ones are gone

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.5.1-1
- Search: the caret blinks while the field has the keyboard, matched letters
  are drawn in the Medium face, and long lists scroll (wheel, touchpad, and
  the arrow keys keep the selection in view)
- Dock: resting on an icon shows the app's name above it

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.5.0-1
- Liquid workspace dots: only desktops in use get a dot; the active pill moves
  as one drop; resting on the dots grows a pill that pinches off and makes a
  new desktop; an empty desktop you leave melts away
- A compact dock: centered, as wide as what it holds, floating icons that grow
  in and narrow away
- App search in the dock: type in the field, a results panel above it, arrows
  and Enter; porcelain-dock --search for Super+D

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.4.1-1
- The top bar and the dock really slide away for a maximized window, and come
  back when it's unmaximized or the mouse reaches the edge

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.4.0-1
- The dock: launcher button and search field (app search), pinned and open
  apps with running dots, hover glow, a glow pulse on launch
- Settings: a JSON file for the displays (resolution, refresh rate, scale)
  and the dock's pinned apps, opened from app search, applied when saved
- The top bar and the dock slide away from maximized windows and come back
  at the screen's edge
- Shared code moved to a porcelain-ui library crate

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.3.1-1
- The switch knob settles 2% past its end, as in the approved demo

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.3.0-1
- Motion from the design deck: switches slide and settle, sliders ease, rows fade
  in and out, menus ease to their new height, dark mode and Reduce transparency
  crossfade
- New reduce-motion setting: plain 120 ms fades instead

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.2.0-1
- Status icons open menus: Wi-Fi on/off and joining networks, volume and output,
  battery time left, notifications
- Scrolling on the sound icon changes the volume

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.1.1-1
- Network always shown: Wi-Fi, Ethernet, or Wi-Fi off; sound always shown
- Hover glow at 35%

* Sun Dec 20 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.1.0-1
- First release: the top bar
