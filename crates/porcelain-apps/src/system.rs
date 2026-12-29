//! The small Linux that all apps of a kind share: Debian for `.deb`, Fedora for `.rpm`. It is
//! downloaded with the first app, and lies in one folder. Nothing in it is ever changed: the change
//! is made in a copy, which takes its place once all of it worked. On our disks such a copy takes
//! a moment and hardly any room, as both share what is the same.

mod debian;
mod fedora;

use std::fs::{self, File};
use std::io::{BufRead as _, BufReader, Read as _};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, bail, ensure};

use crate::list::Known;
use crate::reader::Kind;
use crate::space::{Space, ends_with_us};
use crate::step::{Teller, Why};
use crate::store::{Person, Store};

/// How often a download is looked at.
const LOOKS: Duration = Duration::from_millis(250); // not a design value

/// Runs the script that it is told, and ends at the first thing that doesn't work.
const SHELL: [&str; 3] = ["/bin/sh", "-ec", r#"eval "$SCRIPT""#];

/// What is run in the small Linux to change it.
pub struct Systems<'a> {
    pub store: &'a Store,
    pub person: &'a Person,
    pub space: Space,
}

/// A copy that is being changed. It is gone if nothing came of it.
pub struct Change<'a> {
    all: &'a Systems<'a>,
    pub kind: Kind,
    pub folder: PathBuf,
    kept: bool,
}

impl<'a> Systems<'a> {
    pub fn new(store: &'a Store, person: &'a Person) -> anyhow::Result<Self> {
        Ok(Self {
            store,
            person,
            space: Space::new(person)?,
        })
    }

    /// Where the next one goes: they are numbered.
    fn next(&self, kind: Kind) -> anyhow::Result<PathBuf> {
        let folder = self.store.kind(kind);
        fs::create_dir_all(&folder)?;
        let numbers = fs::read_dir(&folder)?.flatten().filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            name.parse::<u32>().ok()
        });
        Ok(folder.join((numbers.max().unwrap_or(0) + 1).to_string()))
    }

    /// A copy to work on. The first time, the system is downloaded.
    pub fn change(&'a self, kind: Kind, teller: &mut Teller) -> anyhow::Result<Change<'a>> {
        self.tidy();
        let folder = self.next(kind)?;
        let change = Change {
            all: self,
            kind,
            folder,
            kept: false,
        };
        let Some(now) = self.store.system(kind) else {
            change.make(teller)?;
            return Ok(change);
        };
        let mut copy = self.space.root("/usr/bin/cp");
        // Without --reflink=always: on a disk that can't share, it is a real copy.
        copy.args(["-a", "--reflink=auto"])
            .arg(now)
            .arg(&change.folder);
        done(copy, "the copy")?;
        Ok(change)
    }

    /// Removes what nothing uses anymore: copies that came to nothing, and earlier ones whose last
    /// app was closed since.
    pub fn tidy(&self) {
        for kind in [Kind::Debian, Kind::Fedora] {
            let now = self.store.system(kind);
            let folder = self.store.kind(kind);
            for entry in fs::read_dir(&folder).into_iter().flatten().flatten() {
                let (path, name) = (entry.path(), entry.file_name());
                let name = name.to_string_lossy();
                let is_one = name.parse::<u32>().is_ok() || name == "download";
                if is_one && Some(&path) != now.as_ref() && !crate::running::uses(kind, &name) {
                    self.remove(&path);
                }
            }
        }
    }

    /// "Root" in a system, for changing or asking it. What is downloaded lies outside of it.
    fn root_in(&self, kind: Kind, system: &Path, script: &str) -> anyhow::Result<Command> {
        let mut run = self.space.changing(system);
        let caches: &[(&str, &str)] = match kind {
            Kind::Debian => &debian::CACHES,
            Kind::Fedora => &fedora::CACHES,
        };
        let cache = self.store.kind(kind).join("cache");
        fs::create_dir_all(&cache)?;
        for (name, place) in caches {
            let folder = cache.join(name);
            if !folder.is_dir() {
                let mut make = self.space.root("/usr/bin/mkdir");
                make.args(["-p", "-m", "755"]).arg(&folder);
                done(make, "the cache")?;
            }
            run.arg("--bind").arg(folder).arg(place);
        }
        run.args(["--setenv", "SCRIPT", script]);
        Ok(run)
    }

    /// Whether an update would change anything.
    pub fn has_news(&self, kind: Kind) -> anyhow::Result<bool> {
        let system = self.store.system(kind).context("there is none")?;
        let script = match kind {
            Kind::Debian => debian::NEWS,
            Kind::Fedora => fedora::NEWS,
        };
        Ok(!self.ask(kind, &system, script, "")?.trim().is_empty())
    }

    fn ask(
        &self,
        kind: Kind,
        system: &Path,
        script: &str,
        package: &str,
    ) -> anyhow::Result<String> {
        let mut run = self.root_in(kind, system, script)?;
        run.args(["--setenv", "PACKAGE", package]).args(SHELL);
        let out = run.stdin(Stdio::null()).output().context("no bubblewrap")?;
        let said = String::from_utf8_lossy(&out.stderr);
        if !out.status.success() {
            log::error!("{}", said.trim());
            return Err(Why::from_words(&said)).context("it didn't answer");
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub fn remove(&self, folder: &Path) {
        let mut remove = self.space.root("/usr/bin/rm");
        remove.args(["-rf", "--"]).arg(folder);
        if let Err(err) = done(remove, "the removing") {
            log::warn!("{} stays: {err:#}", folder.display());
        }
    }
}

impl Drop for Change<'_> {
    fn drop(&mut self) {
        if !self.kept {
            self.all.remove(&self.folder);
        }
    }
}

impl Change<'_> {
    /// From here on, apps start in this one.
    pub fn keep(mut self) -> anyhow::Result<()> {
        let kind = self.all.store.kind(self.kind);
        let new = kind.join("now.new");
        let _ = fs::remove_file(&new);
        symlink(self.folder.file_name().context("no name")?, &new)?;
        fs::rename(&new, kind.join("now"))?;
        self.kept = true;
        self.all.tidy();
        Ok(())
    }

    /// Downloads the system, and gets it ready.
    fn make(&self, teller: &mut Teller) -> anyhow::Result<()> {
        let (address, bytes) = match self.kind {
            Kind::Debian => (debian::ADDRESS, debian::BYTES),
            Kind::Fedora => (fedora::ADDRESS, fedora::BYTES),
        };
        let download = self.all.store.kind(self.kind).join("download");
        self.all.remove(&download);
        teller.part(0., 0.15);
        let mut fetch = Command::new("/usr/bin/skopeo");
        fetch
            .args(["copy", "--quiet", "--retry-times", "2", address])
            .arg(format!("dir:{}", download.display()));
        ends_with_us(&mut fetch);
        fetch
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut fetch = fetch.spawn().context("no skopeo")?;
        while fetch.try_wait()?.is_none() {
            if stop::check().is_err() {
                let _ = fetch.kill();
            }
            teller.at(size(&download) as f32 / bytes as f32);
            thread::sleep(LOOKS);
        }
        let mut said = String::new();
        fetch
            .stderr
            .take()
            .map(|mut err| err.read_to_string(&mut said));
        let fine = fetch.wait()?.success();
        stop::check()?;
        if !fine {
            log::error!("{}", said.trim());
            return Err(Why::from_words(&said)).context("no system");
        }

        teller.part(0.15, 0.2);
        let manifest = fs::read(download.join("manifest.json"))?;
        let manifest: serde_json::Value = serde_json::from_slice(&manifest)?;
        fs::create_dir(&self.folder)?;
        // It belongs to the "root" in there, whom others may look at, or no app could start.
        for (program, how) in [("/usr/bin/chown", "0:0"), ("/usr/bin/chmod", "755")] {
            let mut give = self.all.space.root(program);
            give.arg(how).arg(&self.folder);
            done(give, "the folder")?;
        }
        for layer in manifest["layers"].as_array().context("no layers")? {
            let name = layer["digest"]
                .as_str()
                .and_then(|name| name.strip_prefix("sha256:"));
            let mut unpack = self.all.space.root("/usr/bin/tar");
            unpack
                .args(["-x", "-p", "--numeric-owner", "--exclude=dev/*", "-f"])
                .arg(download.join(name.context("no name")?))
                .arg("-C")
                .arg(&self.folder);
            done(unpack, "the unpacking")?;
        }
        self.all.remove(&download);

        teller.part(0.2, 0.6);
        let person = self.all.person;
        let setup = match self.kind {
            Kind::Debian => debian::SETUP,
            Kind::Fedora => fedora::SETUP,
        };
        let mut run = self.root_in(&format!("{COMMON}\n{setup}"))?;
        run.args(["--setenv", "PERSON", &person.name])
            .args(["--setenv", "NUMBER", &person.id.to_string()])
            .args(["--setenv", "GROUP", &person.group.to_string()])
            .args(SHELL);
        self.follow(run, teller)
    }

    /// Installs the package in this file. The computer's own program for that does the work.
    pub fn install(
        &self,
        file: &Path,
        known: Option<&Known>,
        teller: &mut Teller,
    ) -> anyhow::Result<()> {
        let inside = match self.kind {
            Kind::Debian => "/run/package.deb",
            Kind::Fedora => "/run/package.rpm",
        };
        let script = match self.kind {
            Kind::Debian => debian::INSTALL,
            Kind::Fedora => fedora::INSTALL,
        };
        let mut run = self.root_in(script)?;
        run.arg("--ro-bind").arg(file).arg(inside);
        let with = known.map(|known| known.with.join(" ")).unwrap_or_default();
        let off = known.map(|known| known.off.join(" ")).unwrap_or_default();
        run.args([
            "--setenv", "PACKAGE", inside, "--setenv", "WITH", &with, "--setenv", "OFF", &off,
        ]);
        run.args(SHELL);
        self.follow(run, teller)
    }

    pub fn uninstall(&self, package: &str, teller: &mut Teller) -> anyhow::Result<()> {
        self.run(
            match self.kind {
                Kind::Debian => debian::UNINSTALL,
                Kind::Fedora => fedora::UNINSTALL,
            },
            package,
            teller,
        )
    }

    /// Everything in it that there is something newer of.
    pub fn update(&self, teller: &mut Teller) -> anyhow::Result<()> {
        self.run(
            match self.kind {
                Kind::Debian => debian::UPDATE,
                Kind::Fedora => fedora::UPDATE,
            },
            "",
            teller,
        )
    }

    fn root_in(&self, script: &str) -> anyhow::Result<Command> {
        self.all.root_in(self.kind, &self.folder, script)
    }

    /// The version and size of a package, and the files that belong to it.
    pub fn facts(&self, package: &str) -> anyhow::Result<(String, u64, Vec<String>)> {
        let script = match self.kind {
            Kind::Debian => debian::FACTS,
            Kind::Fedora => fedora::FACTS,
        };
        let said = self.all.ask(self.kind, &self.folder, script, package)?;
        let mut lines = said.lines();
        let version = lines.next().context("it isn't there")?.to_owned();
        let bytes = lines.next().and_then(|line| line.trim().parse().ok());
        Ok((
            version,
            bytes.unwrap_or(0),
            lines.map(str::to_owned).collect(),
        ))
    }

    fn run(&self, script: &str, package: &str, teller: &mut Teller) -> anyhow::Result<()> {
        let mut run = self.root_in(script)?;
        run.args(["--setenv", "PACKAGE", package]).args(SHELL);
        self.follow(run, teller)
    }

    /// Runs it, and tells how far it is from what it writes. All of that is kept in a file, for
    /// finding out what went wrong.
    fn follow(&self, mut run: Command, teller: &mut Teller) -> anyhow::Result<()> {
        let log = File::create(self.all.store.kind(self.kind).join("log"))?;
        run.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = run.spawn().context("no bubblewrap")?;
        stop::with(child.id());
        let last = Arc::new(Mutex::new(Lines::new(log)));
        let theirs = child.stderr.take().context("no errors")?;
        let reads = thread::spawn({
            let last = last.clone();
            move || {
                for line in BufReader::new(theirs).split(b'\n').map_while(Result::ok) {
                    last.lock().unwrap().add(&String::from_utf8_lossy(&line));
                }
            }
        });
        let mut all = 0;
        let out = child.stdout.take().context("no output")?;
        for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
            let line = String::from_utf8_lossy(&line);
            let told = match self.kind {
                Kind::Debian => debian::hear(&line),
                Kind::Fedora => fedora::hear(&line),
            };
            match told {
                Some(Told::All(bytes)) => all = bytes,
                // Downloading is about half of the time.
                Some(Told::Got(share)) => {
                    teller.at(share * 0.5);
                    if all > 0 {
                        teller.got((share as f64 * all as f64) as u64, all);
                    }
                }
                Some(Told::Set(share)) => {
                    if all > 0 {
                        teller.got(all, all);
                        all = 0;
                    }
                    teller.at(0.5 + share * 0.5);
                }
                None => last.lock().unwrap().add(&line),
            }
        }
        let _ = reads.join();
        stop::without();
        let status = child.wait()?;
        stop::check()?;
        let last = last.lock().unwrap();
        if !status.success() {
            log::error!("{}", last.text());
            return Err(Why::from_words(&last.text())).context("it gave up");
        }
        Ok(())
    }
}

/// What the program for packages says.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Told {
    /// It is going to download so many bytes.
    All(u64),
    /// So much of that is there.
    Got(f32),
    /// So much is put into its place.
    Set(f32),
}

/// The last lines of a program, and all of them in a file.
struct Lines {
    file: File,
    last: std::collections::VecDeque<String>,
}

impl Lines {
    fn new(file: File) -> Self {
        Self {
            file,
            last: std::collections::VecDeque::new(),
        }
    }

    fn add(&mut self, line: &str) {
        use std::io::Write as _;
        let _ = writeln!(self.file, "{line}");
        if self.last.len() == 40 {
            self.last.pop_front();
        }
        self.last.push_back(line.to_owned());
    }

    fn text(&self) -> String {
        Vec::from_iter(self.last.iter().map(String::as_str)).join("\n")
    }
}

/// "98.4 MB" or "1,2 kB" as bytes.
fn bytes(number: &str, unit: &str) -> Option<u64> {
    let number: f64 = number.replace(',', "").parse().ok()?;
    let times = match unit.trim_end_matches('.') {
        "B" => 1.,
        "kB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "KiB" => 1024.,
        "MiB" => 1024. * 1024.,
        "GiB" => 1024. * 1024. * 1024.,
        _ => return None,
    };
    Some((number * times) as u64)
}

fn size(folder: &Path) -> u64 {
    let files = fs::read_dir(folder).into_iter().flatten().flatten();
    files
        .filter_map(|file| file.metadata().ok())
        .map(|about| about.len())
        .sum()
}

/// Giving up halfway, when the person cancels.
pub mod stop {
    use std::fs;
    use std::sync::Mutex;

    use rustix::process::{Pid, Signal, kill_process};

    use crate::step::Why;

    /// Whether to stop, and the program that is at work.
    static STOP: Mutex<(bool, Option<u32>)> = Mutex::new((false, None));

    pub fn now() {
        let mut stop = STOP.lock().unwrap();
        stop.0 = true;
        let Some(room) = stop.1 else { return };
        let kill = |pid: u32, how| Pid::from_raw(pid as i32).map(|pid| kill_process(pid, how));
        // Everything inside ends with the first one in there, but that one doesn't end with bubblewrap,
        // as it is somebody else (root, in there). Held still, bubblewrap can't start it meanwhile.
        // What was changed is only a copy.
        kill(room, Signal::STOP);
        let inside = fs::read_to_string(format!("/proc/{room}/task/{room}/children"));
        for first in inside.unwrap_or_default().split_whitespace() {
            first.parse().ok().map(|pid| kill(pid, Signal::KILL));
        }
        kill(room, Signal::KILL);
    }

    pub fn check() -> Result<(), Why> {
        if STOP.lock().unwrap().0 {
            Err(Why::Cancelled)
        } else {
            Ok(())
        }
    }

    pub(super) fn with(pid: u32) {
        let stopped = {
            let mut stop = STOP.lock().unwrap();
            stop.1 = Some(pid);
            stop.0
        };
        if stopped {
            now();
        }
    }

    pub(super) fn without() {
        STOP.lock().unwrap().1 = None;
    }
}

/// Runs it to its end. What it wrote about a failure is the reason.
fn done(mut run: Command, what: &str) -> anyhow::Result<()> {
    let out = run
        .stdin(Stdio::null())
        .output()
        .with_context(|| format!("{what} didn't start"))?;
    let said = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        return Err(Why::from_words(&said)).with_context(|| format!("{what}: {}", said.trim()));
    }
    Ok(())
}

/// Checks that a package is for this computer.
pub fn fits(kind: Kind, machine: &str) -> anyhow::Result<()> {
    let ours = match (kind, std::env::consts::ARCH) {
        (Kind::Fedora, arch @ ("x86_64" | "aarch64")) => arch,
        (Kind::Debian, "x86_64") => "amd64",
        (Kind::Debian, "aarch64") => "arm64",
        (_, other) => bail!("a computer nobody makes packages for: {other}"),
    };
    ensure!(
        matches!(machine, "all" | "noarch") || machine == ours,
        Why::Machine
    );
    Ok(())
}

/// For both: the places that a running app finds the real system's files in, the person, and a
/// way for links and files to open in the real system's apps.
const COMMON: &str = r#"
mkdir -p /etc/dconf /var/home /usr/local/bin /usr/share/zoneinfo
rm -f /etc/hosts /etc/hostname /etc/machine-id
touch /etc/hosts /etc/hostname /etc/machine-id
rmdir /home 2>/dev/null && ln -s var/home /home
printf '%s\n' '#!/bin/sh' 'exec gio open "$@"' > /usr/local/bin/xdg-open
chmod 755 /usr/local/bin/xdg-open
echo "$PERSON:x:$NUMBER:$GROUP::/home/$PERSON:/bin/sh" >> /etc/passwd
grep -q "^[^:]*:[^:]*:$GROUP:" /etc/group || echo "$PERSON:x:$GROUP:" >> /etc/group
mkdir -p "/var/home/$PERSON"
chown "$NUMBER:$GROUP" "/var/home/$PERSON"
"#;
