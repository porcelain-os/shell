//! Our list of apps: one small text file for each, from github.com/porcelain-os/apps. It says who
//! makes an app and what it needs beyond its package.

use std::fs;
use std::path::Path;

use crate::reader::Kind;

const FOLDER: &str = "/usr/share/porcelain/apps";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Known {
    pub name: String,
    /// What its packages are called.
    pub deb: String,
    pub rpm: String,
    /// Its maker's addresses. A file from elsewhere isn't this app, whatever it says.
    pub from: Vec<String>,
    /// Where the newest one always is, if the package brings no source of its own for updates.
    pub deb_update: String,
    pub rpm_update: String,
    /// Where its picture is, if that isn't where such pictures are.
    pub picture: String,
    /// Packages that it needs and doesn't ask for.
    pub with: Vec<String>,
    /// Programs in it that must not run here.
    pub off: Vec<String>,
    /// It needs a driver of its own, so it can't work.
    pub driver: bool,
    /// It reaches into the system, which we can't do yet.
    pub system: bool,
}

impl Known {
    pub fn read(text: &str) -> Self {
        let mut app = Self::default();
        let words = |value: &str| value.split_whitespace().map(str::to_owned).collect();
        for line in text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
        {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim();
            match key.trim() {
                "name" => app.name = value.into(),
                "deb" => app.deb = value.into(),
                "rpm" => app.rpm = value.into(),
                "from" => app.from = words(value),
                "deb update" => app.deb_update = value.into(),
                "rpm update" => app.rpm_update = value.into(),
                "picture" => app.picture = value.trim_start_matches('/').into(),
                "with" => app.with = words(value),
                "off" => app.off = words(value),
                "needs" => {
                    app.driver = value == "a driver";
                    app.system = value == "the system";
                }
                _ => {}
            }
        }
        app
    }

    pub fn package(&self, kind: Kind) -> &str {
        match kind {
            Kind::Debian => &self.deb,
            Kind::Fedora => &self.rpm,
        }
    }

    pub fn update(&self, kind: Kind) -> &str {
        match kind {
            Kind::Debian => &self.deb_update,
            Kind::Fedora => &self.rpm_update,
        }
    }

    /// Whether this server is the maker's.
    pub fn is_from(&self, server: &str) -> bool {
        self.from.iter().any(|ours| {
            let rest = server.strip_suffix(ours.as_str());
            rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
    }
}

/// The app with this package, if there is one on the list.
pub fn find(kind: Kind, package: &str) -> Option<Known> {
    find_in(Path::new(FOLDER), kind, package)
}

pub fn find_in(folder: &Path, kind: Kind, package: &str) -> Option<Known> {
    let files = fs::read_dir(folder).ok()?.flatten();
    let mut apps = files.filter_map(|file| {
        let is_one = file
            .path()
            .extension()
            .is_some_and(|ending| ending == "txt");
        let text = is_one.then(|| fs::read_to_string(file.path()).ok())??;
        Some(Known::read(&text))
    });
    apps.find(|app| !package.is_empty() && app.package(kind) == package)
}

/// The address a browser noted on a file when it downloaded it.
pub fn origin(file: &Path) -> Option<String> {
    let mut address = [0; 4096];
    let name = "user.xdg.origin.url";
    let length = rustix::fs::getxattr(file, name, &mut address).ok()?;
    let address = std::str::from_utf8(&address[..length]).ok()?;
    server(address)
}

/// "discord.com" out of "https://discord.com/api/download". Only of addresses nobody on the way
/// could change.
pub fn server(address: &str) -> Option<String> {
    let rest = address.trim().strip_prefix("https://")?;
    let server = rest.split(['/', '?', '#']).next()?;
    let server = server.rsplit('@').next()?.split(':').next()?;
    let fits = |byte: u8| byte.is_ascii_alphanumeric() || b".-".contains(&byte);
    (!server.is_empty() && server.len() <= 253 && server.bytes().all(fits))
        .then(|| server.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_list() {
        let app = Known::read(
            "# x\nname = Proton VPN\nrpm = proton-vpn\nfrom = protonvpn.com proton.me\nneeds = the system\n",
        );
        assert_eq!(app.package(Kind::Fedora), "proton-vpn");
        assert!(app.system && !app.driver);
        assert!(app.is_from("repo.protonvpn.com") && app.is_from("proton.me"));
        assert!(!app.is_from("evilprotonvpn.com") && !app.is_from("protonvpn.com.evil.org"));
    }

    #[test]
    fn an_address_has_a_server() {
        let is = |address, name: &str| assert_eq!(server(address).as_deref(), Some(name));
        is("https://dl.Discordapp.net/a/b.deb?x=1", "dl.discordapp.net");
        is("https://discord.com@evil.org:8/x", "evil.org");
        assert_eq!(server("http://discord.com/x"), None);
        assert_eq!(server("https:///x"), None);
    }
}
