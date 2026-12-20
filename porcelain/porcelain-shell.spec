# The Porcelain OS shell (github.com/porcelain-os/shell).
# Built by .github/workflows/rpm.yml through porcelain/build-rpm.sh.

# One package, no debuginfo subpackage. Cargo strips debug info but keeps
# symbols, so panic backtraces still name functions; rpm's strip is off.
%global debug_package %{nil}
%global __strip /bin/true

%{!?porcelain_release: %global porcelain_release 0.dev}
%{!?commit: %global commit unknown}

Name:           porcelain-shell
Version:        0.3.1
Release:        %{porcelain_release}%{?dist}
Summary:        The Porcelain OS desktop shell

License:        GPL-3.0-or-later AND Apache-2.0 AND ISC AND MIT AND Unicode-3.0 AND Unlicense AND Zlib
URL:            https://github.com/porcelain-os/shell
# git archive of the source, and its crates from `cargo vendor`.
Source0:        porcelain-shell-%{version}.tar.gz
Source1:        porcelain-shell-%{version}-vendor.tar.xz
Source2:        vendor.toml

ExcludeArch:    %{ix86}

BuildRequires:  cargo >= 1.88
BuildRequires:  rust >= 1.88
BuildRequires:  gcc
BuildRequires:  pkgconfig(cairo)
BuildRequires:  pkgconfig(cairo-gobject)
BuildRequires:  pkgconfig(dbus-1)
BuildRequires:  pkgconfig(egl)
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
# Battery status (started on demand through D-Bus).
Requires:       upower
# GPU drivers, loaded at run time.
Requires:       mesa-dri-drivers
Requires:       mesa-libEGL

%description
The Porcelain OS desktop shell. This release has the top bar: workspaces,
the date and time, Wi-Fi, sound, battery and notifications, drawn on the GPU
as a layer-shell client.

%prep
%autosetup -n porcelain-shell-%{version} -a1
mkdir -p .cargo
cat %{SOURCE2} >> .cargo/config.toml

%build
# Fedora's build flags force full debuginfo; use the workspace's release
# profile instead.
unset RUSTFLAGS
export CARGO_PROFILE_RELEASE_STRIP=debuginfo
cargo build --release --frozen --offline

%install
install -Dpm0755 target/release/porcelain-bar -t %{buildroot}%{_bindir}

%files
%license LICENSE
%doc README.md
%{_bindir}/porcelain-bar

%changelog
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
