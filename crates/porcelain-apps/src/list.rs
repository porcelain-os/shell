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
    pub deb: Vec<String>,
    pub rpm: Vec<String>,
    /// Its maker's addresses: a server, or a place on one that others use, too. A file from
    /// elsewhere isn't this app, whatever it says.
    pub from: Vec<String>,
    /// Where the newest one for this kind of computer always is, or "github" with whose project it is
    /// and how the file's name ends, if the package brings no source of its own for updates.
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
    /// What does the same and works.
    pub instead: String,
    /// It reaches into the system, which we can't do yet.
    pub system: bool,
}

impl Known {
    pub fn read(text: &str) -> Self {
        let mut app = Self::default();
        let machine = match std::env::consts::ARCH {
            "x86_64" => "",
            other => &format!(" {other}"),
        };
        let [deb_update, rpm_update] = ["deb", "rpm"].map(|kind| format!("{kind} update{machine}"));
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
                "deb" => app.deb = words(value),
                "rpm" => app.rpm = words(value),
                "from" => app.from = words(value),
                key if key == deb_update => app.deb_update = value.into(),
                key if key == rpm_update => app.rpm_update = value.into(),
                "picture" => app.picture = value.trim_start_matches('/').into(),
                "instead" => app.instead = value.into(),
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

    pub fn packages(&self, kind: Kind) -> &[String] {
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

    /// Whether this is one of the maker's addresses.
    pub fn is_from(&self, address: &str) -> bool {
        let Some(server) = server(address) else {
            return false;
        };
        self.from.iter().any(|ours| match ours.split_once('/') {
            Some((its, place)) => {
                let path = address.trim().strip_prefix("https://");
                let path = path.and_then(|rest| rest.split_once('/'));
                let path = path.map_or("", |(_, path)| path);
                let rest = path.strip_prefix(place);
                server == its && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            }
            None => {
                let rest = server.strip_suffix(ours.as_str());
                rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
            }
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
    apps.find(|app| app.packages(kind).iter().any(|its| its == package))
}

/// Where a browser noted that this file is from. Any program of the person's own can write that too, so it
/// only chooses the words that the window asks with. It is no protection.
pub fn origin(file: &Path) -> Option<String> {
    let mut address = [0; 4096];
    let name = "user.xdg.origin.url";
    let length = rustix::fs::getxattr(file, name, &mut address).ok()?;
    let address = std::str::from_utf8(&address[..length]).ok()?;
    server(address).is_some().then(|| address.to_owned())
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
        assert_eq!(app.packages(Kind::Fedora), ["proton-vpn"]);
        assert!(app.system && !app.driver);
        let is_from = |address: &str| app.is_from(&format!("https://{address}/x.rpm"));
        assert!(is_from("repo.protonvpn.com") && is_from("proton.me"));
        assert!(!is_from("evilprotonvpn.com") && !is_from("protonvpn.com.evil.org"));
        assert!(!app.is_from("http://protonvpn.com/x.rpm"));
    }

    #[test]
    fn a_place_among_others_is_only_that_place() {
        let app = Known::read("from = localsend.org github.com/localsend/localsend");
        assert!(app.is_from("https://github.com/localsend/localsend/releases/x.deb"));
        assert!(!app.is_from("https://github.com/evil/localsend/x.deb"));
        assert!(!app.is_from("https://github.com/localsend/localsend-evil/x.deb"));
        assert!(!app.is_from("https://evil.github.com/localsend/localsend/x.deb"));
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
