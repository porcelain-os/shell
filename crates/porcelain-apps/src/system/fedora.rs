//! Fedora, for `.rpm`. `dnf5` does the work, and the makers' own sources that packages bring along
//! are used for updates.

use super::{Told, bytes};

pub const ADDRESS: &str = "docker://registry.fedoraproject.org/fedora:45";
/// About what it is to download.
pub const BYTES: u64 = 72_000_000;

/// The same as Debian's.
pub const SETUP: &str = r#"
mkdir -p /etc/dnf/libdnf5.conf.d
cat > /etc/dnf/libdnf5.conf.d/20-porcelain.conf <<'E'
[main]
excludepkgs=kernel,kernel-core,kernel-modules*,kernel-devel*,grub2*,shim*,dracut*
install_weak_deps=False
E
rm -f /etc/yum.repos.d/fedora-cisco-openh264.repo
dnf5 -y install ca-certificates xdg-utils glib2 shared-mime-info \
  libglvnd-glx libglvnd-egl libglvnd-gles mesa-libGL mesa-libEGL mesa-dri-drivers mesa-vulkan-drivers \
  vulkan-loader pulseaudio-libs alsa-plugins-pulseaudio dconf gsettings-desktop-schemas \
  adwaita-icon-theme hicolor-icon-theme procps-ng
printf '%s\n' 'pcm.!default pulse' 'ctl.!default pulse' > /etc/asound.conf
dnf5 clean packages
"#;

pub const INSTALL: &str = r#"
dnf5 -y install "$PACKAGE" $WITH
name=$(rpm -qp --qf '%{NAME}' "$PACKAGE" 2>/dev/null)
rpm -q "$name" >/dev/null
for program in $OFF; do chmod a-x "$program"; done
dnf5 clean packages
"#;

pub const UNINSTALL: &str = r#"dnf5 -y remove "$PACKAGE""#;

pub const CACHES: [(&str, &str); 1] = [("files", "/var/cache/libdnf5")];

pub const NEWS: &str = r#"
set +e
dnf5 -q check-upgrade >&2
case $? in 100) echo yes;; 0) ;; *) exit 1;; esac
"#;

pub const UPDATE: &str = r#"
dnf5 -y upgrade
dnf5 clean packages
"#;

pub const FACTS: &str = r#"
rpm -q --qf '%{VERSION}-%{RELEASE}\n%{SIZE}\n' "$PACKAGE"
for file in /usr/share/applications/*.desktop /usr/local/share/applications/*.desktop; do
  [ -e "$file" ] || continue
  owner=$(rpm -qf --qf '%{NAME}\n' "$file" 2>/dev/null | head -1) || owner=
  case $owner in "$PACKAGE"|""|*"not owned"*) echo "$file";; esac
done
"#;

/// `[ 3/12] Installing foo-0:1.0-1.fc45 100% | 4.5 MiB/s | ...`. What is before the first line
/// with "Verify package files" is the download.
pub fn hear(line: &str) -> Option<Told> {
    if let Some((_, rest)) = line.split_once("Need to download ") {
        let mut words = rest.split_whitespace();
        return Some(Told::All(bytes(words.next()?, words.next()?)?));
    }
    let (count, what) = line.strip_prefix('[')?.split_once(']')?;
    let (now, all) = count.split_once('/')?;
    let now: f32 = now.trim().parse().ok()?;
    let all: f32 = all.trim().parse().ok()?;
    if all < 1. {
        return None;
    }
    let what = what.trim_start();
    let sets = [
        "Verify",
        "Prepare",
        "Installing",
        "Upgrading",
        "Removing",
        "Cleanup",
        "Running",
        "Reinstalling",
        "Downgrading",
        "Erasing",
    ];
    Some(if sets.iter().any(|word| what.starts_with(word)) {
        Told::Set(now / all)
    } else {
        Told::Got(now / all)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_dnf() {
        let is = |line, told| assert_eq!(hear(line), told, "{line}");
        is(
            "Total size of inbound packages is 5 MiB. Need to download 2 MiB.",
            Some(Told::All(2 << 20)),
        );
        is(
            "[1/2] foo-0:1.0-1.fc45.x86_64   100% |  1.0 MiB/s |",
            Some(Told::Got(0.5)),
        );
        is(
            "[ 3/12] Installing foo-0:1.0-1.fc45   100% |",
            Some(Told::Set(0.25)),
        );
        is("Running transaction", None);
    }
}
