//! Which app a connection belongs to.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::Path;

use porcelain_ui::apps;

use super::plain;
use super::wire::{Flow, ICMP, ICMP6, TCP, UDP};
use crate::system;

/// These run other programs, which are the ones to name.
const INTERPRETERS: [&str; 7] = ["bash", "sh", "python", "perl", "ruby", "node", "java"];

pub struct Owners {
    /// The apps' names by their program, and by their id.
    programs: HashMap<String, String>,
    ids: HashMap<String, String>,
    /// Who had a connection before is asked first.
    known: HashSet<i32>,
    /// Connections that were closed before this started. The kernel ends them by itself.
    over: HashSet<(SocketAddr, SocketAddr)>,
}

impl Owners {
    pub fn new() -> Self {
        let mut programs = HashMap::new();
        let mut ids = HashMap::new();
        for (id, app) in apps::load_all() {
            if let Some(program) = app
                .exec
                .first()
                .and_then(|path| Path::new(path).file_name())
            {
                programs.insert(program.to_string_lossy().into_owned(), app.name.clone());
            }
            ids.insert(id, app.name);
        }
        // Flatpak starts all of its apps, and is none.
        programs.remove("flatpak");
        Self {
            programs,
            ids,
            // Name lookups are over in a moment, too soon to go through every program.
            known: system::processes()
                .filter(|pid| holds(*pid, "socket:["))
                .collect(),
            over: sockets(&["tcp", "tcp6"])
                .into_iter()
                .filter(|socket| socket.inode == 0)
                .map(|socket| (socket.local, socket.peer))
                .collect(),
        }
    }

    pub fn was_over(&self, flow: &Flow) -> bool {
        flow.protocol == TCP && self.over.contains(&(flow.local, flow.peer))
    }

    pub fn find(&mut self, flow: &Flow) -> Option<String> {
        let (inode, user) = socket(flow)?;
        let link = format!("socket:[{inode}]");
        // Whoever just started may be gone in a moment, and comes first; then who had a
        // connection before.
        let me = std::process::id().cast_signed();
        let (mut new, others): (Vec<_>, Vec<_>) = system::processes().partition(|pid| *pid > me);
        new.sort_unstable_by(|a, b| b.cmp(a));
        let known = self.known.iter().copied();
        // systemd keeps those it handed over; the other one uses it.
        let pid = new
            .into_iter()
            .chain(known.clone())
            .chain(others)
            .filter(|pid| *pid != 1)
            .find(|pid| holds(*pid, &link))
            .or_else(|| holds(1, &link).then_some(1))
            // Closed already. A service with a user of its own is still known by that.
            .or_else(|| {
                let mut owned = known.filter(|pid| owner(*pid) == Some(user));
                let service = (1..1000).contains(&user); // not a design value
                owned.next().filter(|_| service && owned.next().is_none())
            })?;
        self.known
            .retain(|pid| Path::new(&format!("/proc/{pid}")).exists());
        self.known.insert(pid);
        Some(plain(&self.name(pid)?))
    }

    fn name(&self, pid: i32) -> Option<String> {
        let groups = fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
        if let Some(id) = flatpak(&groups) {
            return Some(self.ids.get(id).cloned().unwrap_or_else(|| id.to_owned()));
        }
        let program = system::program(pid)?;
        if let Some(app) = self.programs.get(&program) {
            return Some(app.clone());
        }
        if INTERPRETERS.iter().any(|name| program.starts_with(name)) {
            let words = fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            if let Some(script) = script(&String::from_utf8_lossy(&words)) {
                return Some(script);
            }
        }
        Some(program)
    }
}

fn owner(pid: i32) -> Option<u32> {
    use std::os::unix::fs::MetadataExt as _;
    Some(fs::metadata(format!("/proc/{pid}")).ok()?.uid())
}

/// Whether one of a process's open files is this one, or starts like it.
fn holds(pid: i32, link: &str) -> bool {
    let files = fs::read_dir(format!("/proc/{pid}/fd"));
    files.into_iter().flatten().flatten().any(|file| {
        fs::read_link(file.path()).is_ok_and(|to| to.to_string_lossy().starts_with(link))
    })
}

/// "org.example.App" of ".../app-flatpak-org.example.App-1234.scope".
fn flatpak(groups: &str) -> Option<&str> {
    let (_, rest) = groups.split_once("app-flatpak-")?;
    let scope = rest.lines().next()?.split_once(".scope")?.0;
    Some(scope.rsplit_once('-')?.0)
}

/// The first word that isn't an option, after the interpreter itself.
fn script(words: &str) -> Option<String> {
    let mut words = words.split('\0').skip(1);
    let script = words.find(|word| !word.starts_with('-') && !word.is_empty())?;
    let name = Path::new(script).file_name()?.to_str()?;
    // `bash -c 'a whole program'` is no name.
    (!name.contains(char::is_whitespace)).then(|| name.to_owned())
}

/// The number of the socket at this end and its user, from the kernel's lists.
fn socket(flow: &Flow) -> Option<(u64, u32)> {
    let files: &[&str] = match flow.protocol {
        TCP => &["tcp", "tcp6"],
        UDP => &["udp", "udp6"],
        ICMP | ICMP6 => &["icmp", "icmp6"],
        _ => return None,
    };
    best(&sockets(files), flow)
}

fn sockets(files: &[&str]) -> Vec<Socket> {
    let texts = files
        .iter()
        .filter_map(|file| fs::read_to_string(format!("/proc/net/{file}")).ok());
    texts
        .flat_map(|text| text.lines().filter_map(line).collect::<Vec<_>>())
        .collect()
}

/// The one for exactly this connection, or else one that takes what comes to its port.
fn best(sockets: &[Socket], flow: &Flow) -> Option<(u64, u32)> {
    let exact = |socket: &&Socket| socket.local == flow.local && socket.peer == flow.peer;
    let open = |socket: &&Socket| {
        let ip = socket.local.ip();
        socket.peer.port() == 0
            && socket.local.port() == flow.local.port()
            && (ip.is_unspecified() || ip == flow.local.ip())
    };
    let found = sockets
        .iter()
        .find(exact)
        .or_else(|| sockets.iter().find(open));
    found
        .map(|socket| (socket.inode, socket.user))
        .filter(|(inode, _)| *inode != 0)
}

#[derive(Debug, PartialEq)]
struct Socket {
    local: SocketAddr,
    peer: SocketAddr,
    user: u32,
    /// 0 for one that no program holds any more.
    inode: u64,
}

fn line(line: &str) -> Option<Socket> {
    let mut words = line.split_whitespace();
    Some(Socket {
        local: address(words.nth(1)?)?,
        peer: address(words.next()?)?,
        user: words.nth(4)?.parse().ok()?,
        inode: words.nth(1)?.parse().ok()?,
    })
}

/// "0100007F:0035": words of four bytes in the computer's own order.
fn address(text: &str) -> Option<SocketAddr> {
    let (ip, port) = text.split_once(':')?;
    let mut bytes = Vec::with_capacity(16);
    for at in (0..ip.len()).step_by(8) {
        let word = u32::from_str_radix(ip.get(at..at + 8)?, 16).ok()?;
        bytes.extend(word.to_ne_bytes());
    }
    let ip = match bytes.len() {
        4 => IpAddr::from(Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?)),
        // An IPv4 connection of a socket for both.
        16 => IpAddr::from(Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?)).to_canonical(),
        _ => return None,
    };
    Some(SocketAddr::new(ip, u16::from_str_radix(port, 16).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0200000A:9C40 0ED7B85D:01BB 01 00000000:00000000 00:00000000 00000000  1000        0 4242 1
   1: 00000000:14E9 00000000:0000 07 00000000:00000000 00:00000000 00000000   193        0 77 2
   2: 0200000A:9C41 0ED7B85D:01BB 06 00000000:00000000 00:00000000 00000000     0        0 0 3
";

    #[test]
    fn finds_the_socket_of_a_connection() {
        let sockets: Vec<_> = LIST.lines().filter_map(line).collect();
        assert_eq!(sockets.len(), 3);
        let flow = |local: &str, peer: &str| Flow {
            protocol: TCP,
            local: local.parse().unwrap(),
            peer: peer.parse().unwrap(),
        };
        let web = flow("10.0.0.2:40000", "93.184.215.14:443");
        assert_eq!(best(&sockets, &web), Some((4242, 1000)));
        assert_eq!(
            best(&sockets, &flow("10.0.0.2:5353", "10.0.0.9:5353")),
            Some((77, 193))
        );
        assert_eq!(
            best(&sockets, &flow("10.0.0.2:40001", "93.184.215.14:443")),
            None
        );
    }

    #[test]
    fn reads_both_kinds_of_address() {
        let old = address("0000000000000000FFFF00000200000A:0050");
        assert_eq!(old, "10.0.0.2:80".parse().ok());
        let new = address("000080FE00000000FF005450B6AD1DFE:1F90");
        assert_eq!(new, "[fe80::5054:ff:fe1d:adb6]:8080".parse().ok());
        assert_eq!(address("zz:1"), None);
    }

    #[test]
    fn names_flatpaks_and_scripts() {
        let group = "0::/user.slice/app.slice/app-flatpak-org.mozilla.firefox-4242.scope\n";
        assert_eq!(flatpak(group), Some("org.mozilla.firefox"));
        assert_eq!(flatpak("0::/system.slice/sshd.service"), None);
        assert_eq!(
            script("python3\0-u\0/usr/bin/dnf\0update\0").as_deref(),
            Some("dnf")
        );
        assert_eq!(script("bash\0-c\0curl example.com\0"), None);
    }
}
