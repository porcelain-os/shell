//! Debian, for `.deb`. `apt` does the work, and the makers' own sources that packages bring along
//! are used for updates.

use super::{Told, bytes};

pub const ADDRESS: &str = "docker://docker.io/library/debian:13";
/// About what it is to download.
pub const BYTES: u64 = 50_000_000;

/// What nearly every app needs and few ask for: the drivers for drawing, sound, and what makes
/// links, colors and pointers the ones of the real system. Never a kernel: there is one.
pub const SETUP: &str = r#"
cat > /etc/apt/preferences.d/porcelain <<'E'
Package: linux-image-* linux-headers-* grub-* systemd-boot* dracut* initramfs-tools
Pin: release *
Pin-Priority: -1
E
cat > /etc/apt/apt.conf.d/90porcelain <<'E'
APT::Install-Recommends "false";
APT::Status-Fd "1";
Acquire::Retries "3";
Dpkg::Options { "--force-confdef"; "--force-confold"; };
E
apt-get -q update
apt-get -q -y install ca-certificates xdg-utils libglib2.0-bin shared-mime-info \
  libgl1 libglx-mesa0 libegl1 libegl-mesa0 libgles2 libgl1-mesa-dri libvulkan1 mesa-vulkan-drivers \
  libpulse0 libasound2-plugins dconf-gsettings-backend gsettings-desktop-schemas \
  adwaita-icon-theme hicolor-icon-theme
# Every desktop has these, so some packages don't say that they need them, and can't be installed then.
mkdir -p /opt /usr/share/applications /usr/share/pixmaps /usr/share/metainfo /usr/share/appdata \
  /usr/share/mime/packages /usr/share/man/man1 /usr/share/doc /usr/local/share/applications
printf '%s\n' 'pcm.!default pulse' 'ctl.!default pulse' > /etc/asound.conf
apt-get clean
"#;

pub const INSTALL: &str = r#"
case "$WITH" in *:i386*) dpkg --add-architecture i386;; esac
apt-get -q update
apt-get -q -y --allow-downgrades --reinstall install "$PACKAGE" $WITH
for program in $OFF; do chmod a-x "$program"; done
apt-get clean
"#;

pub const UNINSTALL: &str = r#"apt-get -q -y --autoremove purge "$PACKAGE""#;

/// Where what it downloads is kept, for the next copy too.
pub const CACHES: [(&str, &str); 2] =
    [("lists", "/var/lib/apt/lists"), ("files", "/var/cache/apt")];

pub const NEWS: &str = r#"
apt-get -q update >&2
apt-get -q -s dist-upgrade | grep '^Inst' || true
"#;

pub const UPDATE: &str = r#"
apt-get -q -y --autoremove dist-upgrade
apt-get clean
"#;

pub const FACTS: &str = r#"
dpkg-query -W -f '${Version}\n' "$PACKAGE"
size=$(dpkg-query -W -f '${Installed-Size}' "$PACKAGE")
echo $(( ${size:-0} * 1024 ))
for file in /usr/share/applications/*.desktop /usr/local/share/applications/*.desktop; do
  [ -e "$file" ] || continue
  owner=$(dpkg -S "$file" 2>/dev/null | cut -d: -f1)
  if [ -z "$owner" ] || [ "$owner" = "$PACKAGE" ]; then echo "$file"; fi
done
"#;

/// `dlstatus:3:41.2:Retrieving file 3 of 12` and `pmstatus:discord:57.1:Installing discord`.
pub fn hear(line: &str) -> Option<Told> {
    if let Some(rest) = line.strip_prefix("Need to get ") {
        // "98.4 MB/104 MB of archives": some of it is there already.
        let rest = rest.split(['/', 'o']).next()?;
        let mut words = rest.split_whitespace();
        return Some(Told::All(bytes(words.next()?, words.next()?)?));
    }
    let mut parts = line.splitn(4, ':');
    let kind = parts.next()?;
    let share = |part: Option<&str>| part?.trim().parse::<f32>().ok().map(|all| all / 100.);
    match kind {
        "dlstatus" => Some(Told::Got(share(parts.nth(1))?)),
        // The name can have a colon of its own, as in "libc6:amd64".
        "pmstatus" => {
            let (first, second) = (parts.nth(1), parts.next());
            let second = second.and_then(|rest| rest.split(':').next());
            Some(Told::Set(share(first).or_else(|| share(second))?))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_apt() {
        let is = |line, told| assert_eq!(hear(line), told, "{line}");
        is(
            "Need to get 98.4 MB of archives.",
            Some(Told::All(98_400_000)),
        );
        is(
            "Need to get 1,024 kB/104 MB of archives.",
            Some(Told::All(1_024_000)),
        );
        is(
            "dlstatus:3:50.0000:Retrieving file 3 of 12 (1min remaining)",
            Some(Told::Got(0.5)),
        );
        is(
            "pmstatus:discord:75.0000:Installing discord (amd64)",
            Some(Told::Set(0.75)),
        );
        is(
            "pmstatus:libc6:amd64:25.0000:Unpacking",
            Some(Told::Set(0.25)),
        );
        is("Setting up discord (1.0) ...", None);
    }
}
