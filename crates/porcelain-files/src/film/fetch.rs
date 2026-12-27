//! The external video decoder: where it is, and how it gets there. It is FFmpeg as Flathub builds it,
//! downloaded by the `flatpak` program when somebody asks for it. What was downloaded stays as it is.
//! Which version that is, the system's image says, because it was tried with it; if Flathub doesn't
//! have that one anymore, it is the newest of the same series.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::os::fd::AsRawFd as _;
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail, ensure};
use porcelain_video::{Locked, Room, Start};
use rustix::net::{AddressFamily, SocketType, netlink, socket};

use crate::places;

const NAME: &str = "org.freedesktop.Platform.codecs-extra";
const SERIES: &str = "25.08-extra";
const SHOP: &str = "https://dl.flathub.org/repo/flathub.flatpakrepo";
/// Which version was tried: lines of what kind of computer it is for, its name and how many bytes
/// are downloaded.
const PIN: &str = "/usr/share/porcelain/video-decoder";
/// About as much as it always was, if nobody says.
const USUAL: u64 = 15_000_000;
/// What is needed of it. FFmpeg can't start without the last two.
const PARTS: [&str; 7] = [
    "libavcodec.",
    "libavformat.",
    "libavutil.",
    "libswscale.",
    "libswresample.",
    "libx264.",
    "libx265.",
];
/// When nothing comes for this long, it won't anymore.
const PATIENCE: Duration = Duration::from_secs(45); // not a design value
const LOOK: Duration = Duration::from_millis(200); // not a design value
/// Some more comes than the files are large: lists, and what a safe connection adds.
const MORE: f64 = 1.06; // not a design value

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    NoInternet,
    /// The disk is full.
    NoSpace,
    /// Flathub doesn't have it, or what came doesn't work here.
    Unfit,
    Cancelled,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    /// So much of it is here.
    At(f64),
    Done,
    Failed(Why),
}

/// Who downloads it. In tests, someone else.
pub trait Shop: Send + Sync {
    /// Whether it is here already.
    fn has_it(&self) -> bool;
    /// In bytes.
    fn size(&self) -> u64;
    /// Says how it goes, and at the end that it is done or not. Ends soon when `stop` is set.
    fn fetch(&self, stop: &AtomicBool, say: &mut dyn FnMut(Step));
    fn start(&self) -> Arc<dyn Start>;
}

pub struct Flathub;

/// Where the decoder is once it was downloaded.
pub fn folder() -> PathBuf {
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from);
    let data = data.filter(|path| path.is_absolute());
    data.unwrap_or_else(|| places::home().join(".local/share"))
        .join("porcelain/video-decoder")
}

#[derive(Clone, Debug, PartialEq)]
struct Pin {
    version: Option<String>,
    size: u64,
}

fn pin(text: &str, kind: &str) -> Pin {
    let line = text.lines().map(|line| line.split_whitespace());
    let mut line = line.filter_map(|mut words| (words.next() == Some(kind)).then_some(words));
    let mut words = line.next().into_iter().flatten();
    let version = words.next();
    let is_one = |v: &&str| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit());
    Pin {
        version: version.filter(is_one).map(Into::into),
        size: words.next().and_then(|v| v.parse().ok()).unwrap_or(USUAL),
    }
}

fn our_pin() -> Pin {
    let text = fs::read_to_string(PIN).unwrap_or_default();
    pin(&text, std::env::consts::ARCH)
}

impl Shop for Flathub {
    fn has_it(&self) -> bool {
        folder().join("libavcodec.so.61").exists()
    }
    fn size(&self) -> u64 {
        our_pin().size
    }
    fn fetch(&self, stop: &AtomicBool, say: &mut dyn FnMut(Step)) {
        let into = folder();
        let step = match fetch(&into, &our_pin(), stop, say) {
            Ok(()) => Step::Done,
            Err(_) if stop.load(Ordering::Relaxed) => Step::Failed(Why::Cancelled),
            Err(err) => {
                log::warn!("the video decoder didn't come: {err:#}");
                Step::Failed(why(&format!("{err:#}")))
            }
        };
        say(step);
    }
    fn start(&self) -> Arc<dyn Start> {
        Arc::new(Locked::new(folder()))
    }
}

/// From what the program says, which is in English when asked for it.
fn why(text: &str) -> Why {
    let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
    // The last one is "Delta requires 33.2 MB free space, but only 15.7 MB available".
    let full = [
        "No space left",
        "os error 28",
        "ot enough disk space",
        " free space, but only ",
    ];
    if has(&full) {
        Why::NoSpace
    } else if has(&[UNFIT, "404", "No remote refs", "Nothing matches"]) {
        Why::Unfit
    } else {
        Why::NoInternet
    }
}

const UNFIT: &str = "what came doesn't fit";

/// The folder where it all happens, which is gone after it.
struct Work(PathBuf);

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fetch(
    into: &Path,
    pin: &Pin,
    stop: &AtomicBool,
    say: &mut dyn FnMut(Step),
) -> anyhow::Result<()> {
    let beside = into.parent().context("no folder")?;
    fs::create_dir_all(beside)?;
    // Beside where it goes, so that it only has to be moved. What a crash left there goes first.
    for old in fs::read_dir(beside)?.flatten() {
        let name = old.file_name().to_string_lossy().into_owned();
        let of = name.strip_prefix(".video-decoder-").map(str::to_owned);
        if of.is_some_and(|of| !Path::new("/proc").join(of).exists()) {
            let _ = fs::remove_dir_all(old.path());
        }
    }
    let work = Work(beside.join(format!(".video-decoder-{}", std::process::id())));
    fs::create_dir_all(&work.0)?;
    let name = format!("runtime/{NAME}/{}/{SERIES}", std::env::consts::ARCH);
    say(Step::At(0.));
    let mut last = 0f64;
    let mut run = |args: &[&str], counts: bool| -> anyhow::Result<String> {
        let mut say_at = |bytes: u64| {
            if counts {
                let part = bytes as f64 / (pin.size.max(1) as f64 * MORE);
                last = last.max(part.min(0.99)); // not a design value
                say(Step::At(last));
            }
        };
        flatpak(&work.0, args, stop, &mut say_at)
    };
    run(&["remote-add", "flathub", SHOP], false)?;
    let newest = run(&["remote-info", "--show-commit", "flathub", &name], false)?;
    let quiet = ["--noninteractive", "--no-related", "--no-deps"];
    let with = |first: &str, rest: &[&str]| -> Vec<String> {
        let all = [first].into_iter().chain(quiet).chain(rest.iter().copied());
        all.map(Into::into).collect()
    };
    let mut run = |args: Vec<String>, counts| {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        run(&args, counts)
    };
    match &pin.version {
        Some(version) if newest.trim() != version => {
            // Only the newest can be installed, so first nothing of it, and then all of the other.
            let nothing = with("install", &["--subpath=/none", "flathub", &name]);
            run(nothing, false)?;
            let commit = format!("--commit={version}");
            let done = run(with("update", &[&commit, "--subpath=", &name]), true);
            if let Err(err) = done {
                ensure!(!stop.load(Ordering::Relaxed), "it was stopped");
                if !format!("{err:#}").contains("404") {
                    return Err(err);
                }
                log::info!("the tried video decoder is gone, so it is the newest one");
                run(with("update", &["--subpath=", &name]), true)?;
            }
        }
        _ => {
            run(with("install", &["flathub", &name]), true)?;
        }
    }
    let kind = std::env::consts::ARCH;
    let there = work.0.join("flatpak/runtime").join(NAME).join(kind);
    let there = there.join(SERIES).join("active");
    let (new, files) = (work.0.join("new"), there.join("files"));
    keep(&files, &new)?;
    let version = fs::canonicalize(&there).unwrap_or_default();
    fs::write(
        new.join("version"),
        version.file_name().unwrap_or_default().as_encoded_bytes(),
    )?;
    if let Err(fault) = Room::fits(&Locked::new(new.clone())) {
        bail!("{UNFIT}: {fault:?}");
    }
    ensure!(!stop.load(Ordering::Relaxed), "it was stopped");
    let old = work.0.join("old");
    match fs::rename(into, &old) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err.into()),
        _ => {}
    }
    fs::rename(&new, into).context("can't put it in its place")
}

/// Copies what is needed, and the licenses.
fn keep(files: &Path, new: &Path) -> anyhow::Result<()> {
    fs::create_dir_all(new)?;
    let mut found = 0;
    for entry in fs::read_dir(files.join("lib")).context(UNFIT)?.flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        let part = PARTS.iter().find(|part| text.starts_with(**part));
        if part.is_none() || !text.contains(".so") {
            continue;
        }
        let to = new.join(&name);
        if entry.file_type()?.is_symlink() {
            let of = fs::read_link(entry.path())?;
            // Only to one that is beside it.
            ensure!(of.components().count() == 1 && !of.is_absolute(), UNFIT);
            std::os::unix::fs::symlink(of, to)?;
        } else {
            fs::copy(entry.path(), to)?;
            found += 1;
        }
    }
    ensure!(found >= PARTS.len(), UNFIT);
    copy(&files.join("share/licenses"), &new.join("licenses"))
}

fn copy(from: &Path, to: &Path) -> anyhow::Result<()> {
    let Ok(entries) = fs::read_dir(from) else {
        return Ok(());
    };
    fs::create_dir_all(to)?;
    for entry in entries.flatten() {
        let (kind, to) = (entry.file_type()?, to.join(entry.file_name()));
        if kind.is_dir() {
            copy(&entry.path(), &to)?;
        } else if kind.is_file() {
            fs::copy(entry.path(), to)?;
        }
    }
    Ok(())
}

/// Ends the program with everything it started, however this goes.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: only sends a signal. It is the leader of its own group, and wasn't waited for yet
        // if it still runs.
        if matches!(self.0.try_wait(), Ok(None)) {
            unsafe { libc::kill(-self.0.id().cast_signed(), libc::SIGKILL) };
        }
        let _ = self.0.wait();
    }
}

fn flatpak(
    work: &Path,
    args: &[&str],
    stop: &AtomicBool,
    say: &mut dyn FnMut(u64),
) -> anyhow::Result<String> {
    let (out, wrong) = (work.join("out"), work.join("wrong"));
    let mut program = Command::new("flatpak");
    program
        .arg("--user")
        .args(args)
        // Nothing of it is left anywhere else, and it doesn't mix with other apps from there.
        .env("FLATPAK_USER_DIR", work.join("flatpak"))
        .env("XDG_CACHE_HOME", work.join("cache"))
        .env("LC_ALL", "C.UTF-8")
        .stdin(Stdio::null())
        .stdout(fs::File::create(&out)?)
        .stderr(fs::File::create(&wrong)?)
        .process_group(0);
    // SAFETY: only asks the system to end it together with this program.
    unsafe {
        program.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    let mut running = Running(program.spawn().context("flatpak didn't start")?);
    let mut came = Came::new(running.0.id());
    let (mut most, mut moved) = (0, Instant::now());
    let ended = loop {
        if let Some(ended) = running.0.try_wait()? {
            break ended;
        }
        ensure!(!stop.load(Ordering::Relaxed), "it was stopped");
        let bytes = came.all();
        if bytes > most {
            (most, moved) = (bytes, Instant::now());
            say(bytes);
        }
        ensure!(moved.elapsed() < PATIENCE, "nothing comes anymore");
        thread::sleep(LOOK);
    };
    if ended.success() {
        return Ok(fs::read_to_string(out)?);
    }
    let text = fs::read_to_string(wrong).unwrap_or_default();
    bail!("flatpak {}: {}", args.first().unwrap_or(&""), text.trim())
}

/// How many bytes came to a program over the internet. flatpak itself only says how many of its
/// steps are done, and here that is a single one.
struct Came {
    of: u32,
    /// By connection: one that is closed isn't listed anymore.
    by: HashMap<u32, u64>,
}

impl Came {
    fn new(of: u32) -> Self {
        let by = HashMap::new();
        Self { of, by }
    }

    fn all(&mut self) -> u64 {
        let open = fs::read_dir(format!("/proc/{}/fd", self.of));
        let ours: Vec<u32> = open
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|fd| {
                let what = fs::read_link(fd.path()).ok()?;
                let what = what.to_str()?.strip_prefix("socket:[")?;
                what.strip_suffix(']')?.parse().ok()
            })
            .collect();
        for family in [libc::AF_INET, libc::AF_INET6] {
            for (id, bytes) in connections(family as u8).unwrap_or_default() {
                if ours.contains(&id) {
                    let most = self.by.entry(id).or_default();
                    *most = bytes.max(*most);
                }
            }
        }
        self.by.values().sum()
    }
}

/// Asks the kernel for every connection: its number, and how many bytes were received.
fn connections(family: u8) -> io::Result<Vec<(u32, u64)>> {
    const BY_FAMILY: u16 = 20;
    const INFO: u16 = 2;
    /// Where `tcpi_bytes_received` is in the kernel's `tcp_info`, which only ever grows at its end.
    const RECEIVED: usize = 128;
    let line = socket(
        AddressFamily::NETLINK,
        SocketType::DGRAM,
        Some(netlink::SOCK_DIAG),
    )?;
    let mut ask = Vec::new();
    ask.extend(72u32.to_ne_bytes());
    ask.extend(BY_FAMILY.to_ne_bytes());
    ask.extend(((libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16).to_ne_bytes());
    ask.extend([0; 8]);
    ask.extend([family, libc::IPPROTO_TCP as u8, 1 << (INFO - 1), 0]);
    // In every state.
    ask.extend(u32::MAX.to_ne_bytes());
    ask.resize(72, 0);
    let mut found = Vec::new();
    // SAFETY: the bytes are ours and as long as said, here and below.
    if unsafe { libc::send(line.as_raw_fd(), ask.as_ptr().cast(), ask.len(), 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let got = unsafe {
            libc::recv(
                line.as_raw_fd(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                0,
            )
        };
        let Ok(got) = usize::try_from(got) else {
            return Err(io::Error::last_os_error());
        };
        let mut rest = &buffer[..got];
        if rest.is_empty() {
            return Ok(found);
        }
        while let Some(long) = four(rest, 0).map(|v| v as usize) {
            let kind = rest.get(4..6).map(|v| u16::from_ne_bytes([v[0], v[1]]));
            if kind == Some(libc::NLMSG_DONE as u16) || kind == Some(libc::NLMSG_ERROR as u16) {
                return Ok(found);
            }
            let Some(message) = rest.get(16..long) else {
                break;
            };
            // The number is the last thing before the attributes.
            if let Some(id) = four(message, 68) {
                let mut parts = message.get(72..).unwrap_or_default();
                while let Some(long) = parts.get(..4).map(|v| u16::from_ne_bytes([v[0], v[1]])) {
                    let (long, kind) = (long as usize, u16::from_ne_bytes([parts[2], parts[3]]));
                    let Some(part) = parts.get(4..long.max(4)) else {
                        break;
                    };
                    if kind == INFO
                        && let Some(bytes) = part.get(RECEIVED..RECEIVED + 8)
                    {
                        let bytes = bytes.try_into().unwrap_or_default();
                        found.push((id, u64::from_ne_bytes(bytes)));
                    }
                    parts = parts
                        .get(long.next_multiple_of(4).max(4)..)
                        .unwrap_or_default();
                }
            }
            rest = rest.get(long.next_multiple_of(4)..).unwrap_or_default();
        }
    }
}

fn four(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at + 4)?;
    Some(u32::from_ne_bytes(four.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read as _, Write as _};
    use std::net::{TcpListener, TcpStream};

    #[test]
    fn the_pin_is_read_and_doubted() {
        let good = "a46f83122ab8f3e36018b9ccac5dae47b1f2c97a4cda637142d89c311ea8aee6";
        let text = format!("# what was tried\nx86_64 {good} 14800000\naarch64 --force 1\n");
        let pinned = pin(&text, "x86_64");
        assert_eq!(pinned.version.as_deref(), Some(good));
        assert_eq!(pinned.size, 14_800_000);
        assert_eq!(pin(&text, "aarch64").version, None);
        let none = Pin {
            version: None,
            size: USUAL,
        };
        assert_eq!(pin("", "x86_64"), none);
    }

    #[test]
    fn it_says_why() {
        for text in [
            "flatpak install: Error: Not enough disk space to complete this operation",
            "flatpak install: Error: Delta requires 33.2\u{a0}MB free space, but only 3.1\u{a0}MB available",
        ] {
            assert_eq!(why(text), Why::NoSpace);
        }
        assert_eq!(why("error: Writing: No space left on device"), Why::NoSpace);
        assert_eq!(why("Could not resolve hostname"), Why::NoInternet);
        assert_eq!(why("Server returned status 404"), Why::Unfit);
        assert_eq!(why("nothing comes anymore"), Why::NoInternet);
    }

    #[test]
    fn what_comes_is_counted() {
        let there = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut here = TcpStream::connect(there.local_addr().unwrap()).unwrap();
        let (mut sends, _) = there.accept().unwrap();
        let mut came = Came::new(std::process::id());
        let before = came.all();
        sends.write_all(&[7; 5000]).unwrap();
        here.read_exact(&mut [0; 5000]).unwrap();
        let after = came.all();
        assert_eq!(after - before, 5000);
        drop((here, sends));
        assert_eq!(came.all(), after, "a closed connection still counts");
    }

    #[test]
    fn only_what_is_needed_is_kept() {
        let base = std::env::temp_dir().join(format!("keep-{}", std::process::id()));
        let (files, new) = (base.join("files"), base.join("new"));
        fs::create_dir_all(files.join("lib")).unwrap();
        fs::create_dir_all(files.join("share/licenses/ffmpeg")).unwrap();
        fs::write(files.join("share/licenses/ffmpeg/COPYING"), "GPL").unwrap();
        for part in PARTS.iter().chain(&["libavdevice.", "libde265."]) {
            fs::write(files.join("lib").join(format!("{part}so.1.2")), "x").unwrap();
        }
        let link = files.join("lib/libavutil.so.1");
        std::os::unix::fs::symlink("libavutil.so.1.2", &link).unwrap();
        keep(&files, &new).unwrap();
        assert!(new.join("libavutil.so.1").exists() && new.join("libx265.so.1.2").exists());
        assert!(!new.join("libavdevice.so.1.2").exists());
        assert!(new.join("licenses/ffmpeg/COPYING").exists());
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", &link).unwrap();
        assert!(keep(&files, &base.join("again")).is_err());
        fs::remove_dir_all(&base).unwrap();
    }
}
