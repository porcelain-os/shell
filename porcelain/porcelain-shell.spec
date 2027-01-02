# The Porcelain OS shell (github.com/porcelain-os/shell).
# Built by .github/workflows/rpm.yml through porcelain/build-rpm.sh.

# One package, no debuginfo subpackage. Cargo strips debug info but keeps
# symbols, so panic backtraces still name functions; rpm's strip is off.
%global debug_package %{nil}
%global __strip /bin/true

%{!?porcelain_release: %global porcelain_release 0.dev}
%{!?commit: %global commit unknown}

Name:           porcelain-shell
Version:        0.25.0
Release:        %{porcelain_release}%{?dist}
Summary:        The Porcelain OS desktop shell

# The code is GPL-3.0-or-later. Slint, which draws Settings, is used under GPL-3.0-only; the
# other vendored crates, the Feather (MIT) and Lucide (ISC) icon paths, and the fonts and tables
# for PDFs without their own (Foxit's and Adobe's, BSD-3-Clause) bring the rest. The
# logo and the Settings icon are Porcelain OS artwork, all rights reserved (ASSETS-LICENSE.md).
License:        GPL-3.0-or-later AND GPL-3.0-only AND Apache-2.0 AND BSD-2-Clause AND BSD-3-Clause AND CC0-1.0 AND ISC AND MIT AND Unicode-3.0 AND Unlicense AND Zlib AND LicenseRef-Porcelain-All-Rights-Reserved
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
# %%{_unitdir}, %%{_userunitdir}, %%{_sysusersdir} and %%{_tmpfilesdir}
BuildRequires:  systemd-rpm-macros

# The interface font from the design deck.
Requires:       redhat-display-fonts
# fc-cache, for the font weight rule.
Requires(post): fontconfig
Requires(postun): fontconfig
# Checks passwords for the login screen, whose files belong to its user.
Requires:       greetd
# Battery status (started on demand through D-Bus).
Requires:       upower
# USB sticks: finds, opens and ejects them.
Requires:       udisks2
# What it formats, checks and resizes with.
Requires:       btrfs-progs
Requires:       dosfstools
Requires:       e2fsprogs
Requires:       exfatprogs
Requires:       ntfsprogs
Requires:       xfsprogs
# UDisks2 calls its eject.
Requires:       util-linux
# What the Viewer reads pictures, PDFs and videos in, each in a locked room of its own.
Requires:       bubblewrap
# What reads the pictures. PDFs have our own reader.
Requires:       glycin-libs >= 2.2
Requires:       glycin-loaders
# Downloads the decoder for videos from Flathub, when somebody wants one. We never hand it out.
Requires:       flatpak
# What that decoder is loaded with; nothing here is linked to them.
Requires:       libdav1d.so.7()(64bit)
Requires:       libbz2.so.1()(64bit)
Requires:       liblzma.so.5()(64bit)
Requires:       libstdc++.so.6()(64bit)
Requires:       libz.so.1()(64bit)
# Apps from .deb and .rpm files: their small Linux is made and changed with these.
Requires:       shadow-utils
Requires:       skopeo
# The names of the keyboard layouts.
Requires:       xkeyboard-config
# The names of the graphics chips, for About.
Requires:       hwdata
# What the Terminal commands run. Everything else they need is in every system with systemd.
Requires:       curl
Requires:       glib2
Requires:       NetworkManager
Requires:       nftables
Requires:       sudo
# Asks who may do what; the password window is its agent.
Requires:       polkit
# GPU drivers, loaded at run time.
Requires:       mesa-dri-drivers
Requires:       mesa-libEGL

%description
The Porcelain OS desktop, all but the compositor: the wallpaper with the files on
it, the top bar with its menus and the control center, the dock with app search;
Settings, Files, Disks, Text Editor and Viewer; the login screen, the password
window, the picture while the computer starts; and the Terminal commands about,
brew, ereset, help, lockdown, open, packets, speed, stimulant, unupdate and
update.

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
cargo build --release --frozen --offline -p porcelain-shell -p porcelain-settings -p porcelain-files -p porcelain-files-helper -p porcelain-commands -p porcelain-password -p porcelain-pdf -p porcelain-video -p porcelain-video-nothing -p porcelain-splash -p porcelain-login -p porcelain-apps
# What it is made of asks that its licenses come along.
porcelain/licenses.sh vendor porcelain-shell porcelain-settings porcelain-files porcelain-files-helper porcelain-commands porcelain-password porcelain-pdf porcelain-video porcelain-video-nothing porcelain-splash porcelain-login porcelain-apps > LICENSES/crates.txt

%install
install -Dpm0755 target/release/porcelain-shell -t %{buildroot}%{_bindir}
install -Dpm0755 target/release/porcelain-files -t %{buildroot}%{_bindir}
install -Dpm0755 target/release/porcelain-settings -t %{buildroot}%{_bindir}
install -Dpm0755 target/release/porcelain-settings-daemon -t %{buildroot}%{_bindir}
# The sudo mode of Files: always listening, never running unless it's asked.
install -Dpm0755 target/release/porcelain-files-helper -t %{buildroot}%{_libexecdir}
install -Dpm0644 data/systemd/porcelain-files-helper.socket "data/systemd/porcelain-files-helper@.service" data/systemd/porcelainfiles.slice -t %{buildroot}%{_unitdir}
install -dm0755 %{buildroot}%{_unitdir}/sockets.target.wants
ln -s ../porcelain-files-helper.socket %{buildroot}%{_unitdir}/sockets.target.wants/
install -Dpm0644 data/polkit/org.porcelain.files.policy -t %{buildroot}%{_datadir}/polkit-1/actions
# Reads PDFs for the Viewer, which starts it in a locked room.
install -Dpm0755 target/release/porcelain-pdf-reader -t %{buildroot}%{_libexecdir}
# The same for videos, with what stands in for the libraries that they don't need.
install -Dpm0755 target/release/porcelain-video-decoder target/release/libporcelain_video_nothing.so -t %{buildroot}%{_libexecdir}
# The dots while the computer starts, from the initial RAM disk on, and the login screen after them.
install -Dpm0755 target/release/porcelain-splash target/release/porcelain-login -t %{buildroot}%{_libexecdir}
install -Dpm0755 data/dracut/95porcelain-splash/module-setup.sh -t %{buildroot}%{_prefix}/lib/dracut/modules.d/95porcelain-splash
install -Dpm0644 data/boot/porcelain.cfg -t %{buildroot}%{_datadir}/porcelain/boot
install -Dpm0644 data/systemd/porcelain-splash.service data/systemd/porcelain-started.{path,service} -t %{buildroot}%{_unitdir}
install -Dpm0644 data/systemd/greetd-porcelain.conf %{buildroot}%{_unitdir}/greetd.service.d/porcelain.conf
install -Dpm0644 data/tmpfiles/porcelain-login.conf -t %{buildroot}%{_tmpfilesdir}
# The Terminal commands are one program, which goes by the name it's started with.
install -Dpm0755 target/release/porcelain-commands -t %{buildroot}%{_libexecdir}
for command in about brew ereset lockdown open packets speed stimulant unupdate update; do
  ln -s ../libexec/porcelain-commands %{buildroot}%{_bindir}/$command
done
install -Dpm0644 data/systemd/porcelain-{lockdown,lockdown-restore,update}.service -t %{buildroot}%{_unitdir}
# Always on, as it does nothing unless lockdown was on before the restart.
install -dm0755 %{buildroot}%{_unitdir}/sysinit.target.wants
ln -s ../porcelain-lockdown-restore.service %{buildroot}%{_unitdir}/sysinit.target.wants/
ln -s ../porcelain-splash.service %{buildroot}%{_unitdir}/sysinit.target.wants/
install -Dpm0644 data/systemd/bootc-fetch-apply-updates.conf %{buildroot}%{_unitdir}/bootc-fetch-apply-updates.service.d/20-porcelain-held.conf
install -Dpm0644 data/tmpfiles/porcelain-shell.conf -t %{buildroot}%{_tmpfilesdir}
install -Dpm0644 data/polkit/50-porcelain-commands.rules -t %{buildroot}%{_datadir}/polkit-1/rules.d
install -Dpm0644 data/profile/porcelain-{brew,help}.sh -t %{buildroot}%{_sysconfdir}/profile.d
# Its group (%%files) is how niri tells it from other programs. The window inherits it from the
# listener, so it has none when anyone else starts it.
install -Dpm2755 target/release/porcelain-password -t %{buildroot}%{_libexecdir}
install -Dpm0755 target/release/porcelain-password-window -t %{buildroot}%{_libexecdir}
install -Dpm0644 data/sysusers/porcelain-password.conf -t %{buildroot}%{_sysusersdir}
install -Dpm0644 data/systemd-user/porcelain-password.service -t %{buildroot}%{_userunitdir}
install -Dpm0644 data/systemd-user/porcelain-desktop.service -t %{buildroot}%{_userunitdir}
install -dm0755 %{buildroot}%{_userunitdir}/graphical-session.target.wants
ln -s ../porcelain-password.service %{buildroot}%{_userunitdir}/graphical-session.target.wants/
ln -s ../porcelain-desktop.service %{buildroot}%{_userunitdir}/graphical-session.target.wants/
# The window that programs open and save files with. Which one the system asks for that is up to
# niri's list (niri-portals.conf).
install -Dpm0644 data/portal/porcelain.portal -t %{buildroot}%{_datadir}/xdg-desktop-portal/portals
install -Dpm0644 data/dbus/org.freedesktop.impl.portal.desktop.porcelain.service -t %{buildroot}%{_datadir}/dbus-1/services
install -Dpm0644 data/systemd-user/porcelain-file-window.service -t %{buildroot}%{_userunitdir}
# Installs apps from .deb and .rpm files, reads those files in a locked room, and what we know about
# some of them.
install -Dpm0755 target/release/porcelain-apps target/release/porcelain-package-reader -t %{buildroot}%{_libexecdir}
install -Dpm0644 data/apps/*.txt -t %{buildroot}%{_datadir}/porcelain/apps
install -Dpm0755 data/app-room/xdg-open -t %{buildroot}%{_datadir}/porcelain/app-room
install -Dpm0644 data/app-room/{porcelain-open.desktop,mimeinfo.cache} -t %{buildroot}%{_datadir}/porcelain/app-room
install -Dpm0644 data/systemd-user/porcelain-apps.{service,timer} -t %{buildroot}%{_userunitdir}
install -dm0755 %{buildroot}%{_userunitdir}/timers.target.wants
ln -s ../porcelain-apps.timer %{buildroot}%{_userunitdir}/timers.target.wants/
install -Dpm0644 data/logo.png -t %{buildroot}%{_datadir}/porcelain-shell
install -Dpm0644 data/porcelain-{disks,files,install,text-editor,viewer}.desktop -t %{buildroot}%{_datadir}/applications
install -Dpm0644 data/porcelain-{disks,files,text-editor,viewer}.svg -t %{buildroot}%{_datadir}/icons/hicolor/scalable/apps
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
%license LICENSE ASSETS-LICENSE.md LICENSES/feather.txt LICENSES/lucide.txt LICENSES/foxit-fonts.txt LICENSES/adobe-cmaps.txt LICENSES/crates.txt
%doc README.md
%{_bindir}/porcelain-shell
%{_bindir}/porcelain-files
%{_bindir}/porcelain-settings
%{_bindir}/porcelain-settings-daemon
%{_bindir}/about
%{_bindir}/brew
%{_bindir}/ereset
%{_bindir}/lockdown
%{_bindir}/open
%{_bindir}/packets
%{_bindir}/speed
%{_bindir}/stimulant
%{_bindir}/unupdate
%{_bindir}/update
%{_libexecdir}/porcelain-commands
%attr(2755,root,porcelain-password) %{_libexecdir}/porcelain-password
%{_libexecdir}/porcelain-password-window
%{_sysusersdir}/porcelain-password.conf
%{_userunitdir}/porcelain-password.service
%{_userunitdir}/porcelain-desktop.service
%{_userunitdir}/porcelain-file-window.service
%{_datadir}/dbus-1/services/org.freedesktop.impl.portal.desktop.porcelain.service
%{_datadir}/xdg-desktop-portal/portals/porcelain.portal
%{_userunitdir}/graphical-session.target.wants/porcelain-password.service
%{_userunitdir}/graphical-session.target.wants/porcelain-desktop.service
%{_libexecdir}/porcelain-apps
%{_libexecdir}/porcelain-package-reader
%{_datadir}/porcelain/apps/
%{_datadir}/porcelain/app-room/
%{_userunitdir}/porcelain-apps.service
%{_userunitdir}/porcelain-apps.timer
%{_userunitdir}/timers.target.wants/porcelain-apps.timer
%{_libexecdir}/porcelain-files-helper
%{_libexecdir}/porcelain-pdf-reader
%{_libexecdir}/porcelain-video-decoder
%{_libexecdir}/libporcelain_video_nothing.so
%{_libexecdir}/porcelain-splash
%{_libexecdir}/porcelain-login
%{_prefix}/lib/dracut/modules.d/95porcelain-splash/
%{_datadir}/porcelain/boot/
%{_unitdir}/porcelain-splash.service
%{_unitdir}/sysinit.target.wants/porcelain-splash.service
%{_unitdir}/porcelain-started.path
%{_unitdir}/porcelain-started.service
%dir %{_unitdir}/greetd.service.d
%{_unitdir}/greetd.service.d/porcelain.conf
%{_tmpfilesdir}/porcelain-login.conf
%{_unitdir}/porcelain-files-helper.socket
%{_unitdir}/porcelain-files-helper@.service
%{_unitdir}/porcelainfiles.slice
%{_unitdir}/sockets.target.wants/porcelain-files-helper.socket
%{_datadir}/polkit-1/actions/org.porcelain.files.policy
%{_unitdir}/porcelain-lockdown.service
%{_unitdir}/porcelain-lockdown-restore.service
%{_unitdir}/sysinit.target.wants/porcelain-lockdown-restore.service
%{_unitdir}/porcelain-update.service
%dir %{_unitdir}/bootc-fetch-apply-updates.service.d
%{_unitdir}/bootc-fetch-apply-updates.service.d/20-porcelain-held.conf
%{_tmpfilesdir}/porcelain-shell.conf
%{_datadir}/polkit-1/rules.d/50-porcelain-commands.rules
%config(noreplace) %{_sysconfdir}/profile.d/porcelain-brew.sh
%config(noreplace) %{_sysconfdir}/profile.d/porcelain-help.sh
%{_datadir}/porcelain-shell/
%{_datadir}/applications/porcelain-disks.desktop
%{_datadir}/applications/porcelain-files.desktop
%{_datadir}/applications/porcelain-install.desktop
%{_datadir}/applications/porcelain-text-editor.desktop
%{_datadir}/applications/porcelain-viewer.desktop
%{_datadir}/applications/porcelain-settings.desktop
%{_datadir}/icons/hicolor/scalable/apps/porcelain-disks.svg
%{_datadir}/icons/hicolor/scalable/apps/porcelain-files.svg
%{_datadir}/icons/hicolor/scalable/apps/porcelain-settings.svg
%{_datadir}/icons/hicolor/scalable/apps/porcelain-text-editor.svg
%{_datadir}/icons/hicolor/scalable/apps/porcelain-viewer.svg
%{_datadir}/fontconfig/conf.avail/62-porcelain-redhat-weights.conf
%config(noreplace) %{_sysconfdir}/fonts/conf.d/62-porcelain-redhat-weights.conf

%changelog
* Fri Jan 01 2027 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.25.0-1
- Notifications: cards at the top right, and the list behind the bell
- Installed apps made from Chrome start: Chrome itself, Discord, Visual Studio Code and others
- A new resolution or refresh rate goes back by itself unless it is kept
- The start screen tells the journal when it can't show the dots

* Wed Dec 30 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.24.1-1
- The files on the desktop always come up after logging in
- Files can be dragged out of a window that opened under the mouse

* Wed Dec 30 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.24.0-1
- The top bar and the dock stay where they are when a window is maximized

* Tue Dec 29 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.23.0-1
- .deb and .rpm files install with a double click. Their apps open, update and go away like all
  others. An app that isn't on our list asks first, one that needs its own driver says it won't work
- The dock and search see new apps at once
- A right click on an app that was installed offers to uninstall it, also in search
- Apps that keep running without a window have a faint dot, and can be quit

* Tue Dec 29 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.22.0-1
- An accent color of the user's own, for every app and the browser
- Settings in groups, with pages for the Control Center, Storage and Update, and those that don't
  work yet in a red box
- Smaller resolutions for a laptop's display, and night light and an order of one's own in the
  Control Center
- The logo in the dock opens a menu to shut down, and a right click on an app in it one too
- Files go from Files to the desktop and back, lie where they were put, and have three sizes
- `help` lists our commands among the others
- The boot menu stays away on computers whose /boot can't be written to

* Mon Dec 28 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.21.0-1
- A login screen of our own
- Three dots while the computer starts, and no boot menu unless the last start went wrong
- Files and folders on the desktop
- The window switcher shows the apps as the dock does

* Mon Dec 28 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.20.0-1
- Search shows the apps that people use first
- Apps in the dock can be dragged to another place
- Settings: a picture of your own as the wallpaper
- Text Editor saves files by itself, as often as Settings says
- Viewer: zoom with two fingers on the touchpad

* Sun Dec 27 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.19.2-1
- `update` can install versions with SELinux labels that the running one doesn't know

* Sun Dec 27 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.19.1-1
- The browser's icon in the dock and in search is thin like the others, in dark mode too

* Sun Dec 27 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.19.0-1
- Viewer, our own: pictures, PDFs and videos. Each is read by a small program in a locked room.
  The decoder for videos is downloaded from Flathub when somebody wants one
- Files asks which app should open a file when none is set
- The licenses of the crates that the programs are made of come along

* Sat Dec 26 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.18.0-1
- Files are opened and saved in our own window, for every program that asks the system
- Settings shows the credits from the file that the system comes with

* Sat Dec 26 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.17.0-1
- Text Editor, our own: only the text, and a window for each file. Find and
  replace, old encodings, very large files. What isn't saved is there again
  after a crash
- Settings, Files: tabs in Text Editor. The page is always there now
- A dock that had the old text editor pinned gets this one

* Sat Dec 26 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.16.0-1
- A window asks for the administrator's password when something needs it, for
  the whole system. While it is open, no other program sees the keys
- Files: sudo mode, to change files of the system and of other people. An
  administrator gives their password once. A small program does each action as
  root and ends; the window never runs as root. Only for Files, not the Terminal
- Properties: in sudo mode, the owner and the group can be changed
- Settings, Files: allow sudo mode or take that back, and always start in it
- Cancel in the password window isn't an error in Disks and Files
- Bigger apps in the dock, with a smaller dot under those that are open
- help in the Terminal ends with our commands. They used to scroll away

* Fri Dec 25 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.15.0-1
- Emptying the Trash: it is empty at once, however much is in it, and what was
  in it is removed in the background. The bar goes by what is really removed.
  Stopped, what is left is in the Trash again; cut off, it is finished the next
  time Files opens. Asking again while it runs does nothing twice
- Files never waits while many things are deleted, moved to the Trash or put
  back, and a Trash with a lot in it opens much faster
- Shortcuts in Files work with Caps Lock on. New: Ctrl+Backspace moves to the
  Trash, Ctrl+W closes the window. Ctrl+A works from everywhere in it
- Settings, Touchpad: a right click is a press in the bottom right corner, or
  with two fingers. This needs niri 26.04-15; without it the row isn't there
- Disks, a window of its own: formats USB sticks and other disks that aren't
  the system's, and creates, deletes and renames partitions. In Files, a disk
  has a menu with Format in it
- View options at the top of Files: hidden items, name extensions, sorting,
  the size of icons and more, in a panel that stays open
- Properties, for files, folders, several at once and disks: permissions,
  checksums, which app opens it. Alt+Enter or Ctrl+I
- Ctrl+N opens a new window, Ctrl+Shift+N creates a folder
- A long text stays inside its field
- help in the Terminal lists our commands, and help with a name explains one
- Apps stand on small tiles of glass, in the dock and in search

* Fri Dec 25 2026 Siimonwith2is <219548625+Siimonwith2is@users.noreply.github.com> - 0.14.0-1
- Files, the file browser: icons, a list or columns, with a preview; copying,
  moving, renaming, the Trash and undo. A copy that is stopped or breaks off
  never leaves half a file under a real name, and a move only removes the
  original once its copy is safe on the disk
- USB sticks and SD cards open by themselves and are ejected from Files. The
  settings daemon opens them, through UDisks2
- Files is glass with a niri that has a rule for porcelain-files
- open shows a folder in Files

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
- Terminal commands: about, brew, ereset, lockdown, open, packets, speed,
  stimulant, unupdate and update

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
