//! The helper as root, in a container that is thrown away: `porcelain/test-files-sudo.sh`.
//! It changes /etc and other people's homes, so by itself it does nothing.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{BufReader, Write as _};
use std::os::fd::AsRawFd as _;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, chown, symlink};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use porcelain_files_engine::{
    self as engine, Clash, Control, Done, Fault, OnClash, Phase, Progress, Quiet, Report, Step,
    Talk, Trashed,
};
use porcelain_files_helper::{
    self as helper, Ask, Order, Refusal, Say, State, Tell, Thing, Trouble, Way, read, write,
};

const SOCKET: &str = "/run/files-test.socket";
const NOTE: &str = "/var/lib/porcelain-files/allowed";
/// An administrator, and someone who isn't.
const ANNA: u32 = 1501;
const KID: u32 = 1502;

static LAST: AtomicI32 = AtomicI32::new(0);

/// The last helper that was started.
fn last() -> i32 {
    if std::env::var_os("FILES_HELPER_SYSTEM").is_none() {
        return LAST.load(Ordering::SeqCst);
    }
    // Systemd did. The highest number is the newest. Names are cut off there.
    let all = fs::read_dir("/proc").unwrap().flatten();
    let numbers = all.filter_map(|one| one.file_name().to_str()?.parse::<i32>().ok());
    let ours = numbers.filter(|number| {
        fs::read_to_string(format!("/proc/{number}/comm"))
            .is_ok_and(|name| name == "porcelain-files\n")
    });
    ours.max().unwrap_or(0)
}

/// One test after the other: they share the computer.
fn stage() -> Option<MutexGuard<'static, ()>> {
    static TURN: Mutex<()> = Mutex::new(());
    static LISTENS: OnceLock<()> = OnceLock::new();
    std::env::var_os("FILES_HELPER_TESTS")?;
    let turn = TURN.lock().unwrap_or_else(|error| error.into_inner());
    LISTENS.get_or_init(|| {
        // SAFETY: the first thing that happens here.
        unsafe {
            std::env::set_var("PORCELAIN_FILES_HELPER", SOCKET);
            std::env::set_var("HOME", "/home/anna");
        }
        if std::env::var_os("FILES_HELPER_SYSTEM").is_some() {
            // SAFETY: as above.
            unsafe { std::env::remove_var("PORCELAIN_FILES_HELPER") };
            return;
        }
        let _ = fs::remove_file(SOCKET);
        let listener = UnixListener::bind(SOCKET).unwrap();
        fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o666)).unwrap();
        thread::spawn(move || {
            // Like systemd: a helper for each connection.
            for line in listener.incoming() {
                let line = line.unwrap();
                let from = line.as_raw_fd();
                let mut start = Command::new(env!("CARGO_BIN_EXE_porcelain-files-helper"));
                start.env_clear().env("LISTEN_FDS", "1");
                // SAFETY: only what may be done there.
                unsafe {
                    start.pre_exec(move || {
                        if from == 3 {
                            libc::fcntl(3, libc::F_SETFD, 0);
                        } else if libc::dup2(from, 3) < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
                let mut child = start.spawn().unwrap();
                LAST.store(child.id() as i32, Ordering::SeqCst);
                thread::spawn(move || child.wait());
            }
        });
    });
    allow("anna");
    Some(turn)
}

fn socket() -> PathBuf {
    std::env::var_os("PORCELAIN_FILES_HELPER").map_or(helper::SOCKET.into(), PathBuf::from)
}

fn allow(name: &str) {
    fs::create_dir_all(NOTE).unwrap();
    for folder in ["/var/lib/porcelain-files", NOTE] {
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
    }
    fs::write(format!("{NOTE}/{ANNA}"), name).unwrap();
    fs::set_permissions(format!("{NOTE}/{ANNA}"), fs::Permissions::from_mode(0o600)).unwrap();
}

/// Does it as this person. Linux knows that for each thread.
fn by<T: Send>(user: u32, act: impl FnOnce() -> T + Send) -> T {
    thread::scope(|scope| {
        let run = scope.spawn(move || {
            // SAFETY: plain numbers.
            unsafe {
                assert_eq!(
                    libc::syscall(libc::SYS_setgroups, 0, std::ptr::null::<u32>()),
                    0
                );
                assert_eq!(libc::syscall(libc::SYS_setresgid, user, user, user), 0);
                assert_eq!(libc::syscall(libc::SYS_setresuid, user, user, user), 0);
            }
            act()
        });
        run.join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

fn anna(way: Way) -> Report {
    by(ANNA, move || helper::run(&way, &Control::new(), &mut Quiet))
}

fn undone(done: Done) -> Report {
    let (report, left) = by(ANNA, || helper::undo(&done, &Control::new(), &mut Quiet));
    assert_eq!(left, 0);
    report
}

fn fine(report: Report) -> Report {
    assert!(report.is_whole(), "{report:?}");
    report
}

fn refused(report: Report) {
    let all = report
        .ended
        .iter()
        .chain(report.problems.iter().map(|one| &one.fault));
    let all: Vec<_> = all.collect();
    assert!(!all.is_empty(), "{report:?}");
    for fault in all {
        let is = matches!(fault, Fault::NotAllowed | Fault::BadName | Fault::Changed | Fault::Gone)
            // A link on the way.
            || matches!(fault, Fault::Other(error) if error.raw_os_error() == Some(libc::ELOOP));
        assert!(is, "{fault:?}");
    }
    assert!(report.done.is_nothing() && report.placed.is_empty());
}

/// Says anything to it, as this person, and hears the last word.
fn say(user: u32, ask: &Ask) -> Option<Say> {
    let words = helper::line_of(ask).unwrap();
    by(user, || {
        let mut line = UnixStream::connect(socket()).unwrap();
        line.write_all(&words).unwrap();
        let mut from = BufReader::new(line.try_clone().unwrap());
        let mut last = None;
        while let Some(say) = read(&mut from).unwrap() {
            if let Say::Clash(_) = say {
                write(&mut line, &Tell::Clash(OnClash::KeepBoth)).unwrap();
            }
            last = Some(say);
        }
        last
    })
}

/// A folder in /etc, with root's things.
fn etc(name: &str) -> PathBuf {
    let folder = Path::new("/etc/files-test").join(name);
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    folder
}

fn file(path: PathBuf, words: &str, owner: u32, mode: u32) -> PathBuf {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, words).unwrap();
    chown(&path, Some(owner), Some(owner)).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    path
}

fn folder(path: PathBuf, owner: u32) -> PathBuf {
    fs::create_dir_all(&path).unwrap();
    chown(&path, Some(owner), Some(owner)).unwrap();
    path
}

/// The owner and the permissions.
fn whose(path: &Path) -> (u32, u32) {
    let meta = fs::symlink_metadata(path).unwrap();
    (meta.uid(), meta.mode() & 0o7777)
}

/// Where /home leads to, on the computer. The helper follows no links.
fn homes() -> PathBuf {
    fs::canonicalize("/home").unwrap()
}

fn home(name: &str) -> PathBuf {
    folder(homes().join(name), if name == "anna" { ANNA } else { KID })
}

fn things(folder: &Path) -> BTreeMap<PathBuf, (u32, u32, u64)> {
    let mut all = BTreeMap::new();
    let mut waiting = vec![folder.to_path_buf()];
    while let Some(path) = waiting.pop() {
        let meta = fs::symlink_metadata(&path).unwrap();
        if meta.is_dir() {
            waiting.extend(fs::read_dir(&path).unwrap().map(|one| one.unwrap().path()));
        }
        all.insert(
            path,
            (
                meta.uid(),
                meta.mode(),
                if meta.is_dir() { 0 } else { meta.len() },
            ),
        );
    }
    all
}

#[test]
fn who_may() {
    let Some(_turn) = stage() else { return };
    let state = |user| by(user, helper::state).unwrap();
    let hosts = file(etc("who").join("hosts"), "1", 0, 0o644);
    let try_it = |user| {
        let hosts = hosts.clone();
        by(user, move || {
            helper::set_rights(
                &hosts,
                &engine::about(&hosts).unwrap(),
                0o600,
                false,
                &Control::new(),
            )
        })
    };
    let refusal = |result| match result {
        Err(Trouble::Refused(why)) => why,
        other => panic!("{other:?}"),
    };
    // Never without the password.
    fs::remove_file(format!("{NOTE}/{ANNA}")).unwrap();
    assert_eq!(
        state(ANNA),
        State {
            allowed: false,
            administrator: true
        }
    );
    assert_eq!(refusal(try_it(ANNA)), Refusal::NotAllowed);
    // With it.
    allow("anna");
    assert_eq!(
        state(ANNA),
        State {
            allowed: true,
            administrator: true
        }
    );
    assert_eq!(try_it(ANNA).unwrap(), 0);
    assert_eq!(whose(&hosts), (0, 0o600));
    // Someone new with an old number.
    allow("berta");
    assert_eq!(refusal(try_it(ANNA)), Refusal::NotAllowed);
    // A note that someone else could have written.
    allow("anna");
    fs::set_permissions(format!("{NOTE}/{ANNA}"), fs::Permissions::from_mode(0o666)).unwrap();
    assert_eq!(refusal(try_it(ANNA)), Refusal::NotAllowed);
    allow("anna");
    chown(NOTE, Some(ANNA), None).unwrap();
    assert_eq!(refusal(try_it(ANNA)), Refusal::NotAllowed);
    chown(NOTE, Some(0), None).unwrap();
    // Not an administrator, whatever is noted.
    fs::write(format!("{NOTE}/{KID}"), "kid").unwrap();
    assert_eq!(
        state(KID),
        State {
            allowed: false,
            administrator: false
        }
    );
    assert_eq!(refusal(try_it(KID)), Refusal::NotAnAdministrator);
    assert_eq!(
        refusal(by(KID, || helper::allow(&Control::new())).map(|_| 0)),
        Refusal::NotAnAdministrator
    );
    // Not anymore.
    let change = |how: &str| {
        assert!(
            Command::new("gpasswd")
                .args([how, "anna", "wheel"])
                .status()
                .unwrap()
                .success()
        );
    };
    change("-d");
    assert_eq!(refusal(try_it(ANNA)), Refusal::NotAnAdministrator);
    change("-a");
    assert_eq!(try_it(ANNA).unwrap(), 0);
    // Root itself, and a number that is nobody's.
    for user in [0, 4242] {
        assert_eq!(refusal(try_it(user)), Refusal::Broken);
    }
    assert_eq!(
        by(ANNA, helper::take_back).unwrap(),
        State {
            allowed: false,
            administrator: true
        }
    );
    assert_eq!(refusal(try_it(ANNA)), Refusal::NotAllowed);
    // Only one's own.
    allow("anna");
    by(KID, helper::take_back).unwrap();
    assert!(state(ANNA).allowed);
}

/// What polkit says without a window that asks: the rules of the test decide.
#[test]
fn the_password() {
    let Some(_turn) = stage() else { return };
    let rule = |answer: &str| {
        let text = format!(
            "polkit.addRule(function (action, subject) {{ if (action.id == \"org.porcelain.files.allow\") return {answer}; }});"
        );
        fs::write("/etc/polkit-1/rules.d/00-files-test.rules", text).unwrap();
        // It looks again when the folder changes.
        thread::sleep(Duration::from_millis(1500));
    };
    let ask = || by(ANNA, || helper::allow(&Control::new()));
    fs::remove_file(format!("{NOTE}/{ANNA}")).unwrap();
    rule("polkit.Result.NO");
    assert!(matches!(ask(), Err(Trouble::Refused(Refusal::NotAllowed))));
    // As it is for real, but nobody is there to ask.
    rule("polkit.Result.AUTH_ADMIN");
    assert!(matches!(ask(), Err(Trouble::Refused(Refusal::NoWindow))));
    assert!(!Path::new(&format!("{NOTE}/{ANNA}")).exists());
    rule("polkit.Result.YES");
    assert_eq!(
        ask().unwrap(),
        State {
            allowed: true,
            administrator: true
        }
    );
    assert_eq!(
        fs::read_to_string(format!("{NOTE}/{ANNA}")).unwrap(),
        "anna"
    );
    assert_eq!(whose(Path::new(&format!("{NOTE}/{ANNA}"))), (0, 0o600));
    rule("null");
}

#[test]
fn in_etc_and_back() {
    let Some(_turn) = stage() else { return };
    let (anna_home, etc) = (home("anna").join("in-etc"), etc("back"));
    let _ = fs::remove_dir_all(&anna_home);
    folder(anna_home.clone(), ANNA);
    let ours = file(anna_home.join("Box/ours.conf"), "ours", ANNA, 0o640);
    chown(ours.parent().unwrap(), Some(ANNA), Some(ANNA)).unwrap();
    symlink("ours.conf", anna_home.join("Box/link")).unwrap();
    let there = things(&anna_home);

    // Copied: whose folder it is, theirs it is.
    let report = fine(anna(Way::Copy(vec![anna_home.join("Box")], etc.clone())));
    assert_eq!(report.placed, [etc.join("Box")]);
    assert_eq!(whose(&etc.join("Box/ours.conf")), (0, 0o640));
    assert_eq!(whose(&etc.join("Box/link")).0, 0);
    assert_eq!(things(&anna_home), there);
    // And undone, by way of the trash at home, not one in /etc.
    let back = fine(undone(report.done));
    let Some(Step::Trashed(thrown)) = back.done.steps.first().cloned() else {
        panic!("{back:?}");
    };
    assert!(
        thrown
            .item
            .starts_with(homes().join("anna/.local/share/Trash/files")),
        "{thrown:?}"
    );
    assert!(!etc.join("Box").exists() && !Path::new("/etc/.Trash-1501").exists());
    assert_eq!(whose(&thrown.item.join("ours.conf")), (0, 0o640));
    // The trash is still theirs, and so is the note.
    for part in ["", "files", "info"] {
        assert_eq!(
            whose(&Path::new("/home/anna/.local/share/Trash").join(part)),
            (ANNA, 0o700)
        );
    }
    let shown = by(ANNA, engine::trashed);
    let shown = shown.iter().find(|one| one.item == thrown.item).unwrap();
    assert_eq!(shown.from, Some(etc.join("Box")));
    // Put back where it was, as it was.
    fine(anna(Way::PutBack(vec![shown.clone()])));
    assert_eq!(whose(&etc.join("Box/ours.conf")), (0, 0o640));
    assert_eq!(
        fs::read_to_string(etc.join("Box/ours.conf")).unwrap(),
        "ours"
    );

    // Moved: keeps its owner, both ways, and only one of them is left.
    let secret = file(etc.join("secret"), "secret", 0, 0o600);
    let moved = fine(anna(Way::Move(vec![secret.clone()], anna_home.clone())));
    assert_eq!(whose(&anna_home.join("secret")), (0, 0o600));
    assert!(!secret.exists());
    fine(undone(moved.done));
    assert_eq!(whose(&secret), (0, 0o600));
    assert!(!anna_home.join("secret").exists());

    // Named, made, deleted.
    fine(anna(Way::Rename(secret.clone(), OsStr::new("b c").into())));
    let made = fine(anna(Way::Folder(etc.clone(), OsStr::new("new").into())));
    assert_eq!(whose(&made.placed[0]).0, 0);
    let made = fine(anna(Way::Folder(home("kid"), OsStr::new("new").into())));
    assert_eq!(whose(&made.placed[0]).0, KID);
    fine(anna(Way::Delete(vec![
        etc.join("b c"),
        etc.join("Box"),
        made.placed[0].clone(),
    ])));
    assert_eq!(things(&etc).len(), 2);
    // A program that runs as its owner doesn't, once copied.
    let program = file(etc.join("program"), "x", 0, 0o4755);
    fine(anna(Way::Copy(vec![program], anna_home.clone())));
    assert_eq!(whose(&anna_home.join("program")), (ANNA, 0o755));
}

/// The person can still use their trash after the helper was in it.
#[test]
fn the_trash_stays_theirs() {
    let Some(_turn) = stage() else { return };
    let etc = etc("trash");
    let _ = fs::remove_dir_all("/home/anna/.local");
    let paths = ["a", "b"].map(|name| file(etc.join(name).join("deep/x"), name, 0, 0o600));
    let tops: Vec<_> = paths
        .iter()
        .map(|path| path.ancestors().nth(2).unwrap().to_path_buf())
        .collect();
    let report = fine(anna(Way::Trash(tops)));
    assert_eq!(report.done.steps.len(), 2);
    assert_eq!(whose(Path::new("/home/anna/.local")), (ANNA, 0o700));
    let all = by(ANNA, engine::trashed);
    assert_eq!(all.len(), 2);
    // Anna can't delete root's folders. The helper can, all at once.
    let tried = by(ANNA, || {
        engine::delete_all(&all, &Control::new(), &mut Quiet)
    });
    assert!(!tried.is_whole());
    let all = by(ANNA, engine::trashed);
    assert_eq!(all.len(), 2);
    fine(anna(Way::Empty(all)));
    assert!(by(ANNA, engine::trashed).is_empty());
    // And now something of their own again.
    let own = file(home("anna").join("own"), "own", ANNA, 0o644);
    let report = by(ANNA, || {
        engine::trash_all(&[own], &Control::new(), &mut Quiet)
    });
    fine(report);
    let all = by(ANNA, engine::trashed);
    fine(by(ANNA, || {
        engine::delete_all(&all, &Control::new(), &mut Quiet)
    }));
    assert!(by(ANNA, engine::trashed).is_empty());
}

/// The trash is on another disk than /etc here. When only a part of the original can go, the copy
/// is all there is of the rest.
#[test]
fn half_of_it_cant_go() {
    let Some(_turn) = stage() else { return };
    let etc = etc("half");
    let trash = home("anna").join(".local/share/Trash");
    let _ = fs::remove_dir_all(home("anna").join(".local"));
    let names = ["a", "b", "c", "d", "e"];
    let fixed = |path: &Path, on: bool| {
        let how = if on { "+i" } else { "-i" };
        let done = Command::new("chattr").arg(how).arg(path).status();
        assert!(done.unwrap().success());
    };
    // Whichever is removed first, in one of the two something else goes before it.
    for stays in ["a", "e"] {
        let _ = fs::remove_dir_all(etc.join("box"));
        for name in names {
            file(etc.join("box").join(name), name, 0, 0o600);
        }
        fixed(&etc.join("box").join(stays), true);
        let report = anna(Way::Trash(vec![etc.join("box")]));
        fixed(&etc.join("box").join(stays), false);
        assert_eq!(report.problems.len(), 1, "{report:?}");
        let all = by(ANNA, engine::trashed);
        let whole = names.iter().all(|name| etc.join("box").join(name).exists());
        assert_eq!(all.len(), usize::from(!whole), "{report:?}");
        for one in &all {
            assert_eq!(one.from.as_deref(), Some(&*etc.join("box")));
            for name in names {
                assert_eq!(fs::read_to_string(one.item.join(name)).unwrap(), name);
            }
        }
        // And the other way.
        for one in all {
            fs::remove_dir_all(etc.join("box")).unwrap();
            fixed(&one.item.join(stays), true);
            let report = anna(Way::PutBack(vec![one.clone()]));
            fixed(&one.item.join(stays), false);
            assert_eq!(report.problems.len(), 1, "{report:?}");
            let at = match names.iter().all(|name| one.item.join(name).exists()) {
                true => one.item.clone(),
                false => etc.join("box"),
            };
            for name in names {
                assert_eq!(fs::read_to_string(at.join(name)).unwrap(), name);
            }
        }
        fs::remove_dir_all(&trash).unwrap();
    }
}

/// A disk that belongs to root, like a stick from another Linux: it has its own trash there.
#[test]
fn a_disk_of_roots() {
    let Some(_turn) = stage() else { return };
    let stick = Path::new("/run/media/anna/stick");
    fs::create_dir_all(stick).unwrap();
    let run = |what: &str, args: &[&str]| {
        assert!(
            Command::new(what)
                .args(args)
                .arg(stick)
                .status()
                .unwrap()
                .success()
        );
    };
    run("mount", &["-t", "tmpfs", "-o", "mode=755", "none"]);
    let one = file(stick.join("Box/one"), "one", 0, 0o600);
    let report = fine(anna(Way::Trash(vec![one.clone()])));
    let Step::Trashed(thrown) = &report.done.steps[0] else {
        panic!("{report:?}")
    };
    assert_eq!(thrown.item, stick.join(".Trash-1501/files/one"));
    assert_eq!(whose(&stick.join(".Trash-1501/files")), (ANNA, 0o700));
    assert!(by(ANNA, engine::trashed).contains(thrown));
    fine(undone(report.done));
    assert_eq!(whose(&one), (0, 0o600));
    // Without a detour through the trash at home, which could be too small for it.
    fine(anna(Way::Delete(vec![one.clone()])));
    assert!(!one.exists());
    // The stick itself, and what it is in.
    for path in ["/run/media/anna/stick", "/run/media/anna"] {
        let report = anna(Way::Delete(vec![path.into()]));
        assert!(
            !report.is_whole() && stick.join("Box").exists(),
            "{report:?}"
        );
    }
    run("umount", &[]);
}

#[test]
fn where_it_never_works() {
    let Some(_turn) = stage() else { return };
    let etc = etc("never");
    let ours = file(etc.join("ours"), "1", 0, 0o644);
    fs::create_dir_all("/boot/loader").unwrap();
    let boot = file(Path::new("/boot/loader/entry").into(), "1", 0, 0o644);
    home("kid");
    for path in [
        "/etc",
        "/var",
        "/usr",
        "/var/lib",
        "/home",
        "/home/kid",
        "/boot",
        "/proc/1",
        "/dev/null",
    ]
    .map(PathBuf::from)
    .into_iter()
    .chain([boot.clone(), homes(), homes().join("kid")])
    {
        refused(anna(Way::Trash(vec![path.clone()])));
        refused(anna(Way::Delete(vec![path.clone()])));
        refused(anna(Way::Move(vec![path.clone()], etc.clone())));
        refused(anna(Way::Rename(path.clone(), OsStr::new("other").into())));
        let about = engine::about(&path).unwrap();
        for inside in [false, true] {
            let (path, about) = (path.clone(), about.clone());
            let result = by(ANNA, move || {
                let control = Control::new();
                let rights = helper::set_rights(&path, &about, 0o700, inside, &control);
                (
                    rights,
                    helper::set_owner(&path, &about, (ANNA, ANNA), inside, &control),
                )
            });
            assert!(
                matches!(result, (Err(Trouble::Fault(_)), Err(Trouble::Fault(_)))),
                "{result:?}"
            );
        }
        assert!(path.exists());
    }
    for folder in ["/boot", "/boot/loader", "/proc", "/sys/fs", "/dev"] {
        refused(anna(Way::Copy(vec![ours.clone()], folder.into())));
        refused(anna(Way::Folder(folder.into(), OsStr::new("new").into())));
    }
    // What lets a program run as its owner.
    let about = engine::about(&ours).unwrap();
    for mode in [0o4755, 0o2755, 0o1777] {
        let result = by(ANNA, || {
            helper::set_rights(&ours, &about, mode, false, &Control::new())
        });
        assert!(matches!(result, Err(Trouble::Fault(Fault::NotAllowed))));
    }
    assert_eq!(whose(&ours), (0, 0o644));
    // What has it already keeps it, and gets no more of it. Like the folder of the system's log.
    let log = etc.join("log");
    fs::create_dir(&log).unwrap();
    std::os::unix::fs::chown(&log, Some(0), Some(KID)).unwrap();
    fs::set_permissions(&log, fs::Permissions::from_mode(0o2755)).unwrap();
    let about = engine::about(&log).unwrap();
    let give = |mode| {
        by(ANNA, || {
            helper::set_rights(&log, &about, mode, false, &Control::new())
        })
    };
    give(0o2750).unwrap();
    assert_eq!(whose(&log), (0, 0o2750));
    assert!(matches!(
        give(0o6750),
        Err(Trouble::Fault(Fault::NotAllowed))
    ));
    give(0o755).unwrap();
    assert_eq!(whose(&log), (0, 0o755));
    // Not even if it had it when someone looked.
    assert!(matches!(
        give(0o2755),
        Err(Trouble::Fault(Fault::NotAllowed))
    ));
}

/// Someone who doesn't use our side of it, but says what they like.
#[test]
fn lies() {
    let Some(_turn) = stage() else { return };
    let etc = etc("lies");
    let _ = fs::remove_dir_all("/etc/files-test/link");
    let ours = file(etc.join("ours"), "1", 0, 0o644);
    let _ = fs::remove_file("/etc/files-link");
    symlink(&etc, "/etc/files-link").unwrap();
    let id = Thing::at(&ours).unwrap().id;
    let before = things(&etc);
    let ended = |order: Order| match say(ANNA, &Ask::Do(order)) {
        Some(Say::Ended(report)) => refused(report),
        Some(Say::Failed(_)) => {}
        other => panic!("{other:?}"),
    };
    // Detours, and a link on the way.
    for path in [
        "/etc/files-link/ours",
        "/etc/files-test/lies/../lies/ours",
        "/etc/files-test/lies/./ours",
        "//etc/files-test/lies/ours",
        "/etc/files-test/lies/ours/",
        "etc/files-test/lies/ours",
        "/proc/1/root/etc/files-test/lies/ours",
        "/proc/self/cwd/etc/files-test/lies/ours",
        "",
    ] {
        let thing = Thing {
            path: path.into(),
            id,
        };
        let name: Box<OsStr> = OsStr::new("other").into();
        ended(Order::Delete(vec![thing.clone()]));
        ended(Order::Trash(vec![thing.clone()]));
        ended(Order::Copy {
            from: vec![thing.clone()],
            into: etc.clone(),
        });
        ended(Order::Move {
            from: vec![thing.clone()],
            into: "/etc".into(),
        });
        ended(Order::Rename {
            what: thing.clone(),
            name,
        });
        ended(Order::About(path.into()));
    }
    for into in ["/etc/files-link", "/etc/files-test/../files-test"] {
        ended(Order::Folder {
            into: into.into(),
            name: OsStr::new("new").into(),
        });
        ended(Order::List(into.into()));
    }
    let thing = Thing {
        path: ours.clone(),
        id,
    };
    for name in ["../up", "a/b", "..", ".", "", "/etc/x"] {
        ended(Order::Rename {
            what: thing.clone(),
            name: OsStr::new(name).into(),
        });
        ended(Order::Folder {
            into: etc.clone(),
            name: OsStr::new(name).into(),
        });
    }
    // Another file has the name by now.
    let other = Thing::at(Path::new("/etc/passwd")).unwrap().id;
    ended(Order::Delete(vec![Thing {
        path: ours.clone(),
        id: other,
    }]));
    // Things that aren't in Anna's trash, and notes that aren't theirs.
    file(
        home("kid").join(".local/share/Trash/files/his"),
        "his",
        KID,
        0o644,
    );
    let trashed = |item: &str, info: &str, from: &str| -> Trashed {
        let words = format!(r#"{{"item":"{item}","info":"{info}","from":"{from}","when":null}}"#);
        serde_json::from_str(&words).unwrap()
    };
    let bin = &format!("{}/anna/.local/share/Trash", homes().display());
    let his = bin.replace("/anna/", "/kid/");
    let real = file(Path::new(bin).join("files/x"), "x", ANNA, 0o644);
    let real = real.to_str().unwrap();
    let note = format!("{bin}/info/x.trashinfo");
    for one in [
        trashed("/etc/files-test/lies/ours", &note, "/etc/y"),
        trashed(
            &format!("{his}/files/his"),
            &format!("{his}/info/his.trashinfo"),
            "/etc/y",
        ),
        trashed(real, "/etc/files-test/lies/ours", "/etc/y"),
        trashed(
            &format!("{bin}/files/../../../../../../etc/files-test/lies/ours"),
            &note,
            "/etc/y",
        ),
        trashed(&format!("{bin}/files/.."), &note, "/etc/y"),
    ] {
        ended(Order::Empty(vec![one.clone()]));
        ended(Order::PutBack(vec![one]));
    }
    for from in [
        "/boot/y",
        "/etc/../boot/y",
        "/etc/files-link/y",
        "/proc/y",
        "y",
    ] {
        ended(Order::PutBack(vec![trashed(real, &note, from)]));
    }
    assert_eq!(things(&etc), before);
    assert!(Path::new(real).exists() && !Path::new("/etc/y").exists());
}

/// Noise, half a sentence, and nothing at all: it ends by itself, and soon.
#[test]
fn noise() {
    let Some(_turn) = stage() else { return };
    let pieces: [&[u8]; 8] = [
        b"",
        b"\n",
        b"{}\n",
        b"\"State\"",
        b"{\"Do\":{\"Delete\":[{\"path\":\"/etc\"}]}}\n",
        b"{\"Do\":{\"List\":\"/etc%00\"}}\n",
        b"\xff\xfe\x00\n",
        &[b'['; 200_000],
    ];
    for piece in pieces {
        let start = Instant::now();
        by(ANNA, || {
            let mut line = UnixStream::connect(socket()).unwrap();
            let _ = line.write_all(piece);
            line.shutdown(std::net::Shutdown::Write).unwrap();
            let mut words = String::new();
            let _ = std::io::Read::read_to_string(&mut line, &mut words);
            assert!(words.is_empty(), "{words}");
        });
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}

/// The kid swaps their folder for a link to something secret, again and again, while Anna deletes,
/// copies, moves and changes what is in it. Nothing secret changes or gets out.
#[test]
fn swapped_meanwhile() {
    let Some(_turn) = stage() else { return };
    let kid = home("kid");
    let secret = etc("secret");
    for n in 0..5 {
        file(secret.join(format!("Box/{n}")), "secret", 0, 0o600);
    }
    let before = things(&secret);
    let got = folder(home("anna").join("got"), ANNA);
    let stop = Arc::new(AtomicBool::new(false));
    let swaps = {
        let (stop, kid, secret) = (stop.clone(), kid.clone(), secret.clone());
        thread::spawn(move || {
            by(KID, move || {
                let (play, aside) = (kid.join("play"), kid.join("aside"));
                let mut count = 0;
                while !stop.load(Ordering::Relaxed) {
                    let _ = fs::rename(&play, &aside);
                    let _ = symlink(&secret, &play);
                    thread::sleep(Duration::from_micros(50));
                    let _ = fs::remove_file(&play);
                    let _ = fs::rename(&aside, &play);
                    thread::sleep(Duration::from_micros(50));
                    count += 1;
                }
                count
            })
        })
    };
    let mut worked = 0;
    for round in 0..150 {
        by(KID, || {
            for n in 0..5 {
                for place in ["play", "aside"] {
                    let folder = kid.join(place).join("Box");
                    if fs::create_dir_all(&folder).is_ok() {
                        let _ = fs::write(folder.join(n.to_string()), "play");
                    }
                }
            }
        });
        let thing = kid.join("play/Box");
        // Said as it is, without looking at where it really is.
        let Ok(what) = Thing::at(&thing) else {
            continue;
        };
        let from = vec![what.clone()];
        let seen = engine::about(&thing).map(Box::new);
        let order = match (round % 5, seen) {
            (0, _) => Order::Delete(from),
            (1, _) => Order::Copy {
                from,
                into: got.clone(),
            },
            (2, _) => Order::Move {
                from,
                into: got.clone(),
            },
            (3, Ok(seen)) => Order::Rights {
                path: thing,
                seen,
                mode: 0o777,
                inside: true,
            },
            (_, Ok(seen)) => Order::Owner {
                path: thing,
                seen,
                user: KID,
                group: KID,
                inside: true,
            },
            _ => continue,
        };
        if let Some(Say::Ended(report)) = say(ANNA, &Ask::Do(order)) {
            worked += u32::from(report.is_whole());
        }
    }
    stop.store(true, Ordering::Relaxed);
    let swapped = swaps.join().unwrap();
    println!("{worked} worked, {swapped} swaps");
    assert_eq!(things(&secret), before);
    for (path, _) in things(&got) {
        if path.is_file() {
            assert_ne!(fs::read_to_string(&path).unwrap(), "secret", "{path:?}");
        }
    }
    assert!(
        worked > 5 && swapped > 100,
        "{worked} worked, {swapped} swaps"
    );
}

#[test]
fn owners_and_permissions() {
    let Some(_turn) = stage() else { return };
    let etc = etc("owners");
    file(etc.join("Box/plain"), "1", 0, 0o600);
    file(etc.join("Box/program"), "1", 0, 0o711);
    // Another name of something outside: it isn't changed by way of this one.
    let outside = file(etc.join("outside"), "1", 0, 0o600);
    fs::hard_link(&outside, etc.join("Box/twice")).unwrap();
    symlink("/etc/passwd", etc.join("Box/link")).unwrap();
    let passwd = whose(Path::new("/etc/passwd"));
    let folder = etc.join("Box");
    let about = || engine::about(&folder).unwrap();
    let left = by(ANNA, || {
        helper::set_rights(&folder, &about(), 0o755, true, &Control::new())
    });
    assert_eq!(left.unwrap(), 1);
    assert_eq!(whose(&folder), (0, 0o755));
    assert_eq!(whose(&folder.join("plain")), (0, 0o644));
    assert_eq!(whose(&folder.join("program")), (0, 0o755));
    // Nobody has these numbers.
    for (to, inside) in [
        ((4711, 0), false),
        ((0, 4711), false),
        ((4711, 4711), true),
        ((u32::MAX, 0), false),
    ] {
        let result = by(ANNA, || {
            helper::set_owner(&folder, &about(), to, inside, &Control::new())
        });
        let no = matches!(result, Err(Trouble::Fault(Fault::NotAllowed)));
        assert!(no, "{to:?}: {result:?}");
    }
    assert_eq!(whose(&folder.join("plain")), (0, 0o644));
    let left = by(ANNA, || {
        helper::set_owner(&folder, &about(), (KID, KID), true, &Control::new())
    });
    assert_eq!(left.unwrap(), 1);
    for name in ["", "plain", "program", "link"] {
        assert_eq!(whose(&folder.join(name)).0, KID, "{name}");
    }
    assert_eq!(whose(&outside), (0, 0o600));
    assert_eq!(whose(Path::new("/etc/passwd")), passwd);
    let seen = about();
    let result = by(ANNA, || {
        helper::set_owner(&outside, &seen, (KID, KID), false, &Control::new())
    });
    assert!(matches!(result, Err(Trouble::Fault(Fault::Changed))));
}

#[test]
fn looking() {
    let Some(_turn) = stage() else { return };
    let closed = etc("closed");
    file(closed.join("inside/a"), "12345", 0, 0o600);
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o700)).unwrap();
    let inside = closed.join("inside");
    by(ANNA, || {
        assert!(engine::list(&inside, &Control::new(), |_| {}).is_err());
        let mut all = Vec::new();
        helper::list(&inside, &Control::new(), |some| all.extend(some)).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!((&*all[0].name, all[0].size), (OsStr::new("a"), 5));
        assert_eq!(helper::about(&inside.join("a")).unwrap().size, 5);
        assert_eq!(
            helper::count(std::slice::from_ref(&closed), &Control::new(), |_| {})
                .unwrap()
                .files,
            1
        );
        // Without being able to see it ourselves.
        fine(helper::run(
            &Way::Delete(vec![inside.join("a")]),
            &Control::new(),
            &mut Quiet,
        ));
    });
    assert!(!inside.join("a").exists());
}

/// Keeps going until it is told to stop, and says how far it is.
struct Watch<'a>(&'a mut dyn FnMut(&Progress), OnClash);
impl Talk for Watch<'_> {
    fn progress(&mut self, now: &Progress) {
        (self.0)(now);
    }
    fn clash(&mut self, clash: &Clash) -> OnClash {
        assert_eq!(clash.to.file_name(), clash.from.file_name());
        self.1
    }
}

/// Any program of Anna's can write a note that says where something in the Trash comes from. It
/// gets nowhere that a copy wouldn't, and what it is about stays in the Trash.
#[test]
fn forged_notes() {
    let Some(_turn) = stage() else { return };
    let etc = etc("notes");
    file(etc.join("taken"), "root's", 0, 0o600);
    fs::create_dir_all("/boot/loader").unwrap();
    let away = folder(home("kid").join("notes"), KID);
    let link = etc.join("link");
    symlink(&away, &link).unwrap();
    let trash = home("anna").join(".local/share/Trash");
    let _ = fs::remove_dir_all(&trash);
    for part in ["", "files", "info"] {
        let one = folder(trash.join(part), ANNA);
        fs::set_permissions(one, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let note = |from: &str| {
        file(trash.join("files/x"), "anna's", ANNA, 0o644);
        let words = format!("[Trash Info]\nPath={from}\nDeletionDate=2026-12-25T12:00:00\n");
        file(trash.join("info/x.trashinfo"), &words, ANNA, 0o644);
        let all = by(ANNA, engine::trashed);
        assert!(all.len() <= 1);
        all
    };
    let before = (things(&etc), things(Path::new("/boot")), things(&away));
    let up = etc.join("../../boot/loader/x");
    for from in [
        "/boot/loader/x",
        "/boot/new/x",
        "/sysroot/x",
        "/ostree/x",
        "/efi/EFI/x",
        "/proc/x",
        "/sys/fs/cgroup/x",
        "/dev/shm/x",
        link.join("x").to_str().unwrap(),
        link.join("new/x").to_str().unwrap(),
        up.to_str().unwrap(),
        "x",
        "../../../../../../etc/files-test/notes/x",
        "/etc/files-test/notes/%0a%00x",
    ] {
        // Some of them aren't even taken for a note.
        for one in note(from) {
            let report = anna(Way::PutBack(vec![one]));
            assert!(
                report.placed.is_empty() && report.done.is_nothing(),
                "{from}: {report:?}"
            );
            assert!(
                report.ended.is_some() || !report.problems.is_empty(),
                "{from}"
            );
        }
        assert!(trash.join("files/x").exists(), "{from}");
        for closed in ["/sysroot", "/ostree", "/efi"] {
            assert!(
                !Path::new(closed).join("x").exists() && !Path::new(closed).join("EFI").exists()
            );
        }
        let now = (things(&etc), things(Path::new("/boot")), things(&away));
        assert_eq!(now, before, "{from}");
    }
    // Something is there already. It stays as it is, and this one gets a number.
    let taken = etc.join("taken");
    let all = note(taken.to_str().unwrap());
    assert_eq!(all.len(), 1);
    fine(anna(Way::PutBack(all)));
    assert_eq!(fs::read_to_string(&taken).unwrap(), "root's");
    assert_eq!(whose(&taken), (0, 0o600));
    let second = etc.join("taken (2)");
    assert_eq!(fs::read_to_string(&second).unwrap(), "anna's");
    assert_eq!(whose(&second), (ANNA, 0o644));
    assert!(!trash.join("files/x").exists());
    // And where it may, it works.
    let all = note("/etc/files-test/notes/new/x");
    fine(anna(Way::PutBack(all)));
    assert_eq!(fs::read_to_string(etc.join("new/x")).unwrap(), "anna's");
}

/// What someone sends never begins an entry of its own in the system's log.
#[test]
fn the_log() {
    let Some(_turn) = stage() else { return };
    if std::env::var_os("FILES_HELPER_SYSTEM").is_none() {
        return;
    }
    let etc = etc("log");
    let mark = format!("fake{}", std::process::id());
    let name = format!("a\n<0>{mark} one\r{mark} two\u{1b}[2K\u{202e}");
    fine(anna(Way::Folder(etc.clone(), OsStr::new(&name).into())));
    fine(anna(Way::Delete(vec![etc.join(&name)])));
    let request = format!("{{\"Do\":{{\"x\\n<0>{mark} three\":1}}}}\n");
    // So long that systemd would make two entries of it.
    let long = format!("{{\"Do\":{{\"{}{mark} four\":1}}}}\n", " ".repeat(49_100));
    for request in [request, long] {
        by(ANNA, || {
            let mut line = UnixStream::connect(socket()).unwrap();
            line.write_all(request.as_bytes()).unwrap();
            let _ = std::io::Read::read_to_end(&mut line, &mut Vec::new());
        });
    }
    thread::sleep(Duration::from_millis(500));
    let log = Command::new("journalctl")
        .args([
            "-q",
            "--no-pager",
            "-o",
            "json",
            "-t",
            "porcelain-files-helper",
        ])
        .output()
        .unwrap();
    let log = String::from_utf8(log.stdout).unwrap();
    let mut entries = 0;
    for entry in log.lines().filter(|entry| entry.contains(&mark)) {
        entries += 1;
        let entry: serde_json::Value = serde_json::from_str(entry).unwrap();
        // Anything else than text comes as numbers.
        let words = entry["MESSAGE"].as_str().expect("plain text");
        assert!(!words.chars().any(char::is_control), "{words:?}");
        assert!(!words.trim_start().starts_with(&mark), "{words:?}");
        assert_ne!(entry["PRIORITY"], "0", "{words:?}");
    }
    assert!(entries >= 5, "{log}");
}

/// Nobody can fill its memory, or keep others from it.
#[test]
fn too_much() {
    let Some(_turn) = stage() else { return };
    // Short paths, so there are as many as can be.
    let fake = |count: usize| -> Vec<Thing> {
        let id = Thing::at(Path::new("/etc")).unwrap().id;
        let path = PathBuf::from("/etc/x");
        vec![Thing { path, id }; count]
    };
    let one = serde_json::to_vec(&fake(1)).unwrap().len() as u64;
    let some = |bytes: u64| Ask::Do(Order::Delete(fake((bytes / one) as usize)));
    // More than they may say, though nothing is allowed to them anyway.
    let no = say(KID, &some(helper::LONGEST / 2));
    assert!(
        matches!(no, Some(Say::Refused(Refusal::NotAnAdministrator))),
        "{no:?}"
    );
    // From here on, the kid has as many lines open as they get.
    let mut hold = Vec::new();
    if std::env::var_os("FILES_HELPER_SYSTEM").is_some() {
        by(KID, || {
            hold.extend((0..60).filter_map(|_| UnixStream::connect(socket()).ok()));
        });
    }
    // As much as fits. All of it is wrong, so it says so.
    let much = say(ANNA, &some(helper::LONGEST - 100));
    let Some(Say::Ended(report)) = much else {
        panic!("no answer")
    };
    assert_eq!(report.problems.len() as u64, (helper::LONGEST - 100) / one);
    // And more than that.
    let end = by(ANNA, || {
        let mut line = UnixStream::connect(socket()).unwrap();
        let piece = vec![b' '; 1 << 20];
        for _ in 0..=helper::LONGEST >> 20 {
            line.write_all(&piece).unwrap();
        }
        line.write_all(b"\n").unwrap();
        read::<Say>(&mut BufReader::new(line)).unwrap()
    });
    assert!(
        matches!(end, Some(Say::Refused(Refusal::TooMuch))),
        "{end:?}"
    );
    assert!(helper::line_of(&some(helper::LONGEST * 2)).is_err());
    // Answers that nobody asked for go nowhere.
    let etc = etc("much");
    by(ANNA, || {
        let mut line = UnixStream::connect(socket()).unwrap();
        let into = etc.clone();
        let from = vec![Thing::at(Path::new("/etc/hostname")).unwrap()];
        write(&mut line, &Ask::Do(Order::Copy { from, into })).unwrap();
        for _ in 0..10_000 {
            // It may be through by now.
            if write(&mut line, &Tell::Clash(OnClash::Skip)).is_err() {
                break;
            }
        }
    });
    // Whoever says nothing is sent away.
    let start = Instant::now();
    let quiet = by(ANNA, || UnixStream::connect(socket()).unwrap());
    let _ = std::io::Read::read_to_end(&mut &quiet, &mut Vec::new());
    let waited = start.elapsed();
    assert!(waited < Duration::from_secs(20), "{waited:?}");
    drop(hold);
}

#[test]
fn stopping_and_asking() {
    let Some(_turn) = stage() else { return };
    let etc = etc("stop");
    let from = home("anna").join("big");
    let _ = fs::remove_dir_all(&from);
    for n in 0..40 {
        file(from.join(n.to_string()), &"x".repeat(8 << 20), ANNA, 0o644);
    }
    let parts = |folder: &Path| {
        let all: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|one| one.unwrap().path())
            .collect();
        all.iter()
            .filter(|path| path.to_string_lossy().contains(".porcelain-part"))
            .count()
    };
    let copy = Way::Copy(vec![from.clone()], etc.clone());
    // Paused from the start: it stands still, with nothing but the rights it needs, and goes on.
    let control = Control::new();
    control.pause(true);
    let before = last();
    let looks = {
        let (control, etc) = (control.clone(), etc.clone());
        thread::spawn(move || {
            let mut works = before;
            while works == before || works == 0 {
                thread::sleep(Duration::from_millis(1));
                works = last();
            }
            thread::sleep(Duration::from_millis(600));
            assert!(!etc.join("big").exists(), "it didn't wait");
            let status = fs::read_to_string(format!("/proc/{works}/status")).unwrap();
            let line = |name: &str| {
                let found = status.lines().find_map(|line| line.strip_prefix(name));
                found.unwrap().trim().to_owned()
            };
            // CHOWN 0, DAC_OVERRIDE 1, DAC_READ_SEARCH 2, FOWNER 3, FSETID 4, LEASE 28.
            for name in ["CapEff:", "CapPrm:", "CapBnd:"] {
                let rights = u64::from_str_radix(&line(name), 16).unwrap();
                assert_eq!(rights, 0x1000_001f, "{name}");
            }
            assert_eq!(line("NoNewPrivs:"), "1");
            control.pause(false);
        })
    };
    let mut told = false;
    fine(by(ANNA, || {
        let mut look = |now: &Progress| told |= now.phase == Phase::Working;
        helper::run(&copy, &control, &mut Watch(&mut look, OnClash::Stop))
    }));
    looks.join().unwrap();
    assert!(told);
    // It is there already.
    let kept = things(&etc);
    for (answer, count) in [
        (OnClash::Skip, 0),
        (OnClash::Stop, 0),
        (OnClash::KeepBoth, 1),
    ] {
        let report = by(ANNA, || {
            helper::run(&copy, &Control::new(), &mut Watch(&mut |_| {}, answer))
        });
        assert_eq!(report.placed.len(), count, "{answer:?} {report:?}");
    }
    for (path, one) in &kept {
        assert_eq!(things(&etc).get(path), Some(one));
    }
    // Stopped, hung up on, and killed. Every time all originals are there, and no half copy is left.
    // Root's own, out of /etc, as well: that is another disk here.
    let roots = Path::new("/etc/files-test/big").to_path_buf();
    let _ = fs::remove_dir_all(&roots);
    for n in 0..20 {
        file(roots.join(n.to_string()), &"y".repeat(8 << 20), 0, 0o600);
    }
    let out = home("anna").join("out");
    let ways = [
        (false, &from, &etc, ANNA),
        (true, &from, &etc, ANNA),
        (true, &roots, &out, 0),
    ];
    for way in ["stop", "hang up", "kill"] {
        for (moves, from, etc, owner) in ways {
            let whole = things(from);
            assert_eq!(whose(&from.join("1")).0, owner);
            let _ = fs::remove_dir_all(etc);
            fs::create_dir_all(etc).unwrap();
            let order = |from: Vec<Thing>, into| match moves {
                true => Order::Move { from, into },
                false => Order::Copy { from, into },
            };
            let ask = Ask::Do(order(vec![Thing::at(from).unwrap()], etc.clone()));
            let (before, mut works) = (last(), 0);
            // Open until the end, or it would notice that and tidy up before it is killed.
            let line = by(ANNA, || {
                let mut line = UnixStream::connect(socket()).unwrap();
                write(&mut line, &ask).unwrap();
                // It goes in tiny steps until it copies, and stands still there. So it is in the
                // middle, however fast this computer is.
                write(&mut line, &Tell::Pause(true)).unwrap();
                while works == 0 || works == before {
                    thread::sleep(Duration::from_millis(1));
                    works = last();
                }
                while parts(etc) == 0 {
                    write(&mut line, &Tell::Pause(false)).unwrap();
                    thread::sleep(Duration::from_millis(2));
                    write(&mut line, &Tell::Pause(true)).unwrap();
                    thread::sleep(Duration::from_millis(5));
                }
                match way {
                    "stop" => write(&mut line, &Tell::Stop).unwrap(),
                    "hang up" => line.shutdown(std::net::Shutdown::Both).unwrap(),
                    _ => {}
                }
                line
            });
            let process = PathBuf::from(format!("/proc/{works}"));
            if way == "kill" {
                // SAFETY: plain numbers.
                unsafe { libc::kill(works, libc::SIGKILL) };
            }
            let start = Instant::now();
            while process.exists() {
                assert!(
                    start.elapsed() < Duration::from_secs(10),
                    "{way}: it goes on"
                );
                thread::sleep(Duration::from_millis(10));
            }
            drop(line);
            if way == "kill" {
                assert!(parts(etc) > 0, "it was too late");
                // The next time.
                fine(anna(Way::Folder(etc.clone(), OsStr::new("next").into())));
            }
            assert_eq!(parts(etc), 0, "{way}, moves: {moves}");
            assert_eq!(things(from), whole, "{way}, moves: {moves}");
            assert!(!etc.join("big").exists(), "{way}, moves: {moves}");
        }
    }
    fs::remove_dir_all(&roots).unwrap();
    let _ = fs::remove_dir_all(&out);
    fs::remove_dir_all(&from).unwrap();
}
