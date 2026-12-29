#!/usr/bin/env python3
"""Checks what the Terminal commands really do, inside a running Porcelain OS.

    check.py --user NAME [--password-file FILE] PART...

Runs as root, for a user who is logged in to the desktop. vm.py runs it in a virtual machine.
Each part prints "ok" lines; the first thing that is wrong ends it.
"""

import argparse
import contextlib
import fcntl
import json
import os
import pty
import re
import select
import shlex
import signal
import socket
import struct
import subprocess
import sys
import time
from pathlib import Path

USER = PASSWORD = None
BARE = False
WEB = "example.com"
ADDRESS = None


class Wrong(Exception):
    pass


def ok(what):
    print(f"ok  {what}", flush=True)


def check(what, right, seen=""):
    if not right:
        raise Wrong(f"{what}: {seen}" if seen != "" else what)
    ok(what)


def root(command, timeout=60, **options):
    return subprocess.run(["bash", "-c", command], capture_output=True, text=True, timeout=timeout,
                          stdin=subprocess.DEVNULL, **options)


def as_user(command):
    """The command line that runs a script in the user's session."""
    uid = root(f"id -u {USER}").stdout.strip()
    runtime = f"/run/user/{uid}"
    sockets = sorted(Path(runtime).glob("niri.*.sock"), key=lambda path: path.stat().st_mtime)
    displays = [path.name for path in Path(runtime).glob("wayland-*") if path.suffix != ".lock"]
    environment = [f"HOME=/home/{USER}", f"USER={USER}", f"XDG_RUNTIME_DIR={runtime}", "TERM=xterm",
                   f"DBUS_SESSION_BUS_ADDRESS=unix:path={runtime}/bus", "PATH=/usr/bin", "LANG=C.UTF-8"]
    if sockets:
        environment.append(f"NIRI_SOCKET={sockets[-1]}")
    if displays:
        environment.append(f"WAYLAND_DISPLAY={sorted(displays)[0]}")
    # Among the user's own programs, as in a Terminal: permissions depend on it.
    group = f"/sys/fs/cgroup/user.slice/user-{uid}.slice/user@{uid}.service/app.slice/checks.scope"
    enter = f"mkdir -p {group} && echo $$ > {group}/cgroup.procs; exec \"$@\""
    return ["bash", "-c", enter, "bash", "runuser", "-u", USER, "--", "env", "-C", f"/home/{USER}", "-i", *environment, "bash", "-c", command]


def user(command, timeout=60, **options):
    options.setdefault("stdin", subprocess.DEVNULL)
    return subprocess.run(as_user(command), capture_output=True, text=True, timeout=timeout, **options)


@contextlib.contextmanager
def running(command, admin=False):
    """A command that goes on in the background, and is ended after."""
    line = ["bash", "-c", command] if admin else as_user(command)
    process = subprocess.Popen(line, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                               stderr=subprocess.STDOUT, text=True, start_new_session=True)
    try:
        yield process
    finally:
        with contextlib.suppress(ProcessLookupError):
            os.killpg(process.pid, signal.SIGKILL)
        process.wait()


def typed(command, answers, timeout=60):
    """Runs a command in a Terminal and types an answer after each text. Returns what it showed
    and its exit code."""
    pid, terminal = pty.fork()
    if pid == 0:
        line = as_user(command)
        os.execvp(line[0], line)
    shown, answers, deadline = "", list(answers), time.monotonic() + timeout
    looked = 0
    while True:
        if time.monotonic() > deadline:
            os.kill(pid, signal.SIGKILL)
            os.waitpid(pid, 0)
            raise Wrong(f"{command}: not done after {timeout} s: {shown[-500:]!r}")
        if not select.select([terminal], [], [], 0.2)[0]:
            continue
        try:
            data = os.read(terminal, 65536)
        except OSError:
            break
        if not data:
            break
        shown += data.decode(errors="replace")
        if answers and answers[0][0] in shown[looked:]:
            looked = len(shown)
            time.sleep(0.2)
            os.write(terminal, answers.pop(0)[1].encode())
    code = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
    if answers:
        raise Wrong(f"{command} never showed {answers[0][0]!r}: {shown[-500:]!r}")
    return shown, code


def wait_for(what, test, timeout=15):
    deadline = time.monotonic() + timeout
    while not (value := test()):
        if time.monotonic() > deadline:
            raise Wrong(f"{what}: not after {timeout} s")
        time.sleep(0.1)
    ok(what)
    return value


def about():
    said = user("about").stdout
    version = Path("/usr/share/porcelain/version")
    if version.exists():
        check("about names the version", said.splitlines()[0] == f"Porcelain OS {version.read_text().strip()}", said)
    memory = re.search(r"^Memory +(\d+) GB$", said, re.M)
    real = int(root("awk '/MemTotal/ {print $2}' /proc/meminfo").stdout) / 1024 / 1024
    check("about tells the memory", memory and real <= int(memory[1]) <= real * 1.3 + 1, said)
    check("about never says Fedora", "fedora" not in said.lower(), said)
    check("about has no styles in a pipe", "\x1b" not in said)


OURS = ["about", "brew", "ereset", "lockdown", "open", "packets", "speed", "stimulant", "unupdate", "update"]


def help_():
    """In a Terminal, bash's help knows our commands. Everything else is as bash has it."""
    def terminal(command):
        """What bash shows and answers when someone types this, and what it says is wrong."""
        # After what a new Terminal says by itself.
        result = user(f"bash -ic {shlex.quote(f'echo @@@; echo @@@ >&2; {command}')}")
        return result.stdout.split("@@@\n", 1)[1], result.stderr.split("@@@\n", 1)[1], result.returncode

    said, wrong, code = terminal("help")
    plain = terminal("builtin help")[0]
    intro = plain[:plain.rindex("\n\n") + 2]
    check("help is bash's own list, as ever", "GNU bash" in intro and said.startswith(intro) and code == 0 and not wrong, said[:900])
    def cells(text):
        """Its two columns, one after the other, without the ends, which bash cuts differently in each."""
        lines = text[len(intro):].splitlines()
        return [cell for cell in [line[:35].rstrip() for line in lines] + [line[40:75].rstrip() for line in lines] if cell]
    listed, bashs = cells(said), cells(plain)
    ours = [cell for cell in listed if cell not in bashs]
    check("  with our commands in it", [cell.split()[0] for cell in ours] == OURS, ours)
    check("  and nothing else changed", [cell for cell in listed if cell not in ours] == bashs, said)
    # bash has this one before the letters.
    letters = [cell.split()[0] for cell in listed if cell.lstrip(" *")[0].islower() and not cell.startswith(" job_spec")]
    check("  in the order of the alphabet", letters == sorted(letters), letters)
    for name in OURS:
        page = terminal(f"help {name}")
        check(f"help {name}", page[0].startswith(f"{name}: ") and page[1:] == ("", 0), page)
        if name != "brew" or not Path("/home/linuxbrew").exists():
            result = user(f"{name} --help")
            check(f"  the same as {name} --help", (result.stdout, result.returncode) == (page[0], 0), result)
    for words in ["cd", "-d cd", "-s cd", "-m cd", "-ds cd", "-- cd", "cd pwd", "'c*'", "nosuch", "cd nosuch", "-x", "-d", "-x stimulant",
                  "help", "''"]:
        ours, bashs = terminal(f"help {words}"), terminal(f"builtin help {words}")
        check(f"help {words} is bash's", ours == bashs, f"{ours}\n{bashs}")
    check("help -d is short", terminal("help -d stimulant") == ("stimulant - Keeps the computer awake\n", "", 0))
    check("help -s is the usage", terminal("help -s ereset") == ("ereset: ereset [all]\n", "", 0))
    said, wrong, code = terminal("help stimulant cd")
    check("help takes several words", said.startswith("stimulant: ") and said.endswith(terminal("builtin help cd")[0]) and code == 0, said)
    check("no styles in a pipe", "\x1b" not in terminal("help | cat")[0] + terminal("help stimulant")[0])
    shown, code = typed("bash -ic 'help stimulant'", [])
    check("  and nothing bold in a Terminal", "stimulant: " in shown and "\x1b[1m" not in shown and code == 0, shown)
    result = user("bash -lc 'type -t help; help stimulant'")
    check("scripts have bash's own", result.stdout == "builtin\n" and result.returncode == 1, result)

    # What it costs a new Terminal: the best of many, taken in turns.
    def opens(line):
        start = time.perf_counter()
        subprocess.run(["bash", "--norc", "--noprofile", "-ic", line], stdin=subprocess.DEVNULL, capture_output=True)
        return (time.perf_counter() - start) * 1000
    took = [(opens(":"), opens(". /etc/profile.d/porcelain-help.sh")) for _ in range(300)]
    before, after = (min(times) for times in zip(*took))
    check(f"a Terminal opens in {after:.2f} ms, {before:.2f} ms without it", after - before < 0.5)


def locks():
    said = root("busctl get-property org.freedesktop.login1 /org/freedesktop/login1 "
                "org.freedesktop.login1.Manager BlockInhibited").stdout
    return set(said.split('"')[1].split(":")) - {""}


def screens_on():
    return {path.parent.name: path.read_text().strip() == "On" for path in Path("/sys/class/drm").glob("card*-*/dpms")
            if (path.parent / "status").read_text().strip() == "connected"}


def stimulant():
    before = locks()
    for flags, expected in [("", {"sleep"}), ("-i", {"sleep"}), ("-d", {"idle"}), ("-di", {"idle", "sleep"}),
                            ("-s", {"sleep", "handle-lid-switch"})]:
        with running(f"exec stimulant {flags}") as process:
            wait_for(f"stimulant {flags or 'alone'} holds {', '.join(sorted(expected))}", lambda: locks() - before == expected)
            check("  and says so", process.stdout.readline() == "Awake\n")
        wait_for("  and lets go at the end", lambda: locks() == before)
    start = time.monotonic()
    said = user("stimulant 2s").stdout
    check("stimulant 2s ends after 2 s", 1.9 < time.monotonic() - start < 3, time.monotonic() - start)
    check("  and says until when", re.fullmatch(r"Awake until (\w+ \d+ \w+ )?\d\d:\d\d\n", said), said)
    until = time.localtime(time.time() + 7200)
    with running(f"exec stimulant until {until.tm_hour}:00") as process:
        line = process.stdout.readline()
        check("stimulant until a time", line.endswith(f"{until.tm_hour:02}:00\n"), line)
    result = user("stimulant -d bash -c 'exit 7'")
    check("stimulant passes a command's exit code", result.returncode == 7, result)
    said = user("stimulant busctl get-property org.freedesktop.login1 /org/freedesktop/login1 "
                "org.freedesktop.login1.Manager BlockInhibited").stdout
    check("stimulant holds while a command runs", "sleep" in said, said)
    check("  and lets go after it", locks() == before, locks())
    with running("exec sleep 60") as other:
        pid = wait_for("a process", lambda: root(f"pgrep -u {USER} -x sleep -n").stdout.strip())
        with running(f"exec stimulant -w {pid}") as process:
            wait_for("stimulant -w holds", lambda: locks() - before == {"sleep"})
            os.killpg(other.pid, signal.SIGKILL)
            check("  until the process is gone", process.wait(5) == 0)
    result = user("stimulant -w 4194000")
    check("stimulant -w needs a process", result.returncode == 1 and "no such process" in result.stderr, result)
    result = user("stimulant -m")
    check("stimulant -m says that it has no effect", result.returncode == 1 and "no effect" in result.stderr, result)
    check("stimulant refuses nonsense", user("stimulant -x").returncode == 64)

    # Nothing may wake the processor while it waits.
    with running("exec stimulant -dis") as process:
        time.sleep(1)
        pid = root(f"pgrep -u {USER} -x stimulant -n").stdout.strip()
        switches = lambda: int(re.search(r"^voluntary\w+:\s+(\d+)", Path(f"/proc/{pid}/status").read_text(), re.M)[1])
        first = switches()
        time.sleep(5)
        check("stimulant sleeps while it waits", switches() == first, switches() - first)

    if screens_on():
        user("niri msg action power-off-monitors")
        wait_for("the screen is off", lambda: not any(screens_on().values()))
        user("stimulant -d true")
        time.sleep(1)
        check("stimulant -d doesn't turn it on", not any(screens_on().values()))
        user("stimulant -u true")
        wait_for("stimulant -u turns it on", lambda: all(screens_on().values()), 5)


class Lid:
    """The switch of a laptop's lid."""

    def __init__(self):
        root("modprobe uinput")
        self.device = os.open("/dev/uinput", os.O_WRONLY)
        for request, value in [(0x40045564, 5), (0x4004556D, 0)]:  # UI_SET_EVBIT EV_SW, UI_SET_SWBIT SW_LID
            fcntl.ioctl(self.device, request, value)
        fcntl.ioctl(self.device, 0x405C5503, struct.pack("4H80sI", 0x19, 1, 1, 1, b"Test Lid", 0))  # UI_DEV_SETUP
        fcntl.ioctl(self.device, 0x5501)  # UI_DEV_CREATE
        root("udevadm settle")
        time.sleep(1)

    def close(self, closed=True):
        for event in [(5, 0, int(closed)), (0, 0, 0)]:
            os.write(self.device, struct.pack("llHHi", 0, 0, *event))

    def open(self):
        self.close(False)


POWER = Path("/var/lib/power-test")


def charger(plugged):
    (POWER / "charger").write_text(str(int(plugged)))


def on_battery():
    return "true" in root("busctl get-property org.freedesktop.UPower /org/freedesktop/UPower org.freedesktop.UPower OnBattery").stdout


def logind_says(what):
    return "true" in root("busctl get-property org.freedesktop.login1 /org/freedesktop/login1 "
                          f"org.freedesktop.login1.Manager {what}").stdout


def going_to_sleep():
    return logind_says("PreparingForSleep")


def sleeps():
    """How often the computer has slept."""
    return int(root("journalctl -b -u systemd-logind -o cat --no-pager | grep -c \"^Operation 'suspend' finished\"").stdout)


def goes_on(process):
    """Still there, and with nothing more to say."""
    more = select.select([process.stdout], [], [], 0)[0]
    return process.poll() is None and not more


@contextlib.contextmanager
def falling_asleep(start):
    """From the moment logind has said that the computer goes to sleep, until it has woken up
    again. Something that isn't ready to sleep yet makes that moment long enough to look at."""
    before = sleeps()
    line = ["systemd-inhibit", "--what=sleep", "--mode=delay", "--who=test", "sleep", "60"]
    busy = subprocess.Popen(line, stdout=subprocess.DEVNULL, start_new_session=True)
    try:
        time.sleep(0.5)
        start()
        wait_for("  the computer goes to sleep", going_to_sleep, 20)
        refused = root("systemd-inhibit --what=sleep true")
        check("  and refuses locks now", "already running" in refused.stderr, refused)
        yield
        check("  still on the way to sleep", going_to_sleep())
    finally:
        os.killpg(busy.pid, signal.SIGKILL)
        busy.wait()
    wait_for("  it wakes up", lambda: not going_to_sleep(), 30)
    time.sleep(0.3)
    check("  it slept once", sleeps() == before + 1, sleeps() - before)


def lid():
    """stimulant when the lid closes, and when the charger comes and goes, with real sleep."""
    here = Path(__file__).parent
    POWER.mkdir(exist_ok=True)
    charger(True)
    (POWER / "broken").unlink(missing_ok=True)
    root(f"cp {here}/power.py /usr/libexec/upowerd {POWER}")
    Path("/run/systemd/system/upower.service").write_text(
        "[Unit]\nStartLimitIntervalSec=0\n[Service]\nType=dbus\nBusName=org.freedesktop.UPower\n"
        f"ExecStartPre=/usr/bin/test ! -e {POWER}/broken\n"
        f"ExecStart=/usr/bin/umockdev-wrapper /usr/bin/python3 {POWER}/power.py {POWER}/upowerd\n")
    # From when it goes to sleep, the lid counts for nothing for a while, half a minute if we
    # don't say otherwise. That must be longer than the sleep.
    Path("/run/systemd/logind.conf.d").mkdir(parents=True, exist_ok=True)
    Path("/run/systemd/logind.conf.d/test.conf").write_text("[Login]\nHoldoffTimeoutSec=8s\n")
    started = root("systemctl daemon-reload && systemctl restart upower && systemctl reload systemd-logind")
    check("a computer with a battery", started.returncode == 0 and not on_battery(), started)
    if not BARE:
        # The kernel's own test of sleep: every program is frozen for 5 seconds.
        Path("/sys/power/pm_test").write_text("freezer")
    switch = Lid()
    before, held = locks(), {"sleep", "handle-lid-switch"}
    holds = lambda: locks() - before

    with running("exec stimulant -s") as process:
        wait_for("stimulant -s on the charger holds", lambda: holds() == held)
        check("  and says so", process.stdout.readline() == "Awake\n")
        slept = sleeps()
        switch.close()
        wait_for("  the lid is closed", lambda: logind_says("LidClosed"))
        time.sleep(4)
        check("  with the lid closed the computer stays awake", sleeps() == slept and not going_to_sleep())
        check("  and stimulant holds on", process.poll() is None and holds() == held)
        with falling_asleep(lambda: charger(False)):
            check("  without the charger it lets go", not on_battery() or not holds(), holds())
            charger(True)
            wait_for("  the charger is back too early", lambda: not on_battery())
            time.sleep(1)
            check("  stimulant goes on", goes_on(process), process.poll() is not None and process.stdout.read())
        wait_for("  and holds again", lambda: holds() == held)
        slept = sleeps()
        time.sleep(8)
        check("  so it stays awake, the lid still closed", logind_says("LidClosed") and sleeps() == slept and not going_to_sleep())
        switch.open()
    wait_for("  and lets go at the end", lambda: not holds())

    charger(False)
    wait_for("on battery", on_battery)
    with running("exec stimulant -s") as process:
        check("stimulant -s waits for the charger", process.stdout.readline() == "Awake once charging\n")
        with falling_asleep(switch.close):
            check("  stimulant goes on", goes_on(process))
        switch.open()
        time.sleep(1)
        check("  and still holds nothing", goes_on(process) and not holds(), holds())
        with falling_asleep(switch.close):
            charger(True)
            wait_for("  the charger comes while it falls asleep", lambda: not on_battery())
            time.sleep(1)
            check("  stimulant goes on", goes_on(process) and not holds(), process.poll() is not None and process.stdout.read())
        wait_for("  and holds after it", lambda: holds() == held)
        slept = sleeps()
        time.sleep(8)
        check("  so it stays awake, the lid still closed", logind_says("LidClosed") and sleeps() == slept and not going_to_sleep())
        switch.open()
        wait_for("  the lid is open", lambda: not logind_says("LidClosed"))
        charger(False)
        wait_for("  without the charger it lets go", lambda: not holds())
        # One that can't be asked says nothing about the charger.
        (POWER / "broken").touch()
        root("systemctl stop upower")
        time.sleep(1)
        check("UPower doesn't answer", root("busctl call org.freedesktop.UPower /org/freedesktop/UPower "
                                            "org.freedesktop.UPower GetCriticalAction").returncode != 0)
        check("without an answer about the charger it goes on", goes_on(process) and not holds(), holds())
        with falling_asleep(switch.close):
            # As if something had changed, which can't be asked then.
            asked = root("busctl emit /org/freedesktop/UPower org.freedesktop.DBus.Properties PropertiesChanged 'sa{sv}as' "
                         "org.freedesktop.UPower 0 0")
            time.sleep(1)
            check("  stimulant goes on", asked.returncode == 0 and goes_on(process), asked)
        switch.open()
        time.sleep(1)
        check("  and still holds nothing", goes_on(process) and not holds(), holds())
        result = user("timeout 5 stimulant -s")
        check("  a new one says what is wrong", result.returncode == 1 and "charg" in result.stderr, result)
        charger(True)
        (POWER / "broken").unlink()
        root("systemctl start upower")
        wait_for("  with an answer again it holds", lambda: holds() == held)
    wait_for("  and lets go at the end", lambda: not holds())

    for flags, now, after in [("", set(), {"sleep"}), ("-i", set(), {"sleep"}), ("-d", {"idle"}, {"idle"}),
                              ("-di", set(), {"idle", "sleep"}), ("-s", set(), held)]:
        with contextlib.ExitStack() as stack:
            with falling_asleep(lambda: root("systemctl suspend --no-block")):
                process = stack.enter_context(running(f"exec stimulant {flags}"))
                time.sleep(1)
                said = process.stdout.readline()
                check(f"stimulant {flags or 'alone'} started just then goes on", said == "Awake\n" and goes_on(process)
                      and holds() == now, f"{said} {holds()}")
            wait_for(f"  and holds {', '.join(sorted(after))}", lambda: holds() == after)
        wait_for("  and lets go at the end", lambda: not holds())

    if not BARE:
        Path("/sys/power/pm_test").write_text("none")
    root("rm /run/systemd/system/upower.service /run/systemd/logind.conf.d/test.conf; systemctl daemon-reload; "
         "systemctl restart upower; systemctl reload systemd-logind")


def windows():
    said = user("niri msg --json windows").stdout
    return json.loads(said) if said.strip() else []


def window(app):
    return [window for window in windows() if window["app_id"] == app]


def close(app):
    for found in window(app):
        user(f"niri msg action close-window --id {found['id']}")
    wait_for(f"{app} is closed", lambda: not window(app))


def open_():
    editor, terminal, files, browser = "porcelain-text-editor", "foot", "porcelain-files", "porcelain-browser"
    user("echo hello > note.txt; mkdir -p folder")
    start = time.monotonic()
    result = user("open note.txt")
    took = time.monotonic() - start
    check("open comes back at once", result.returncode == 0 and took < 2, f"{took:.1f} s, {result}")
    wait_for("open opens a text file in Text Editor", lambda: any("note" in found["title"] for found in window(editor)), 40)
    close(editor)
    result = user("open folder")
    check("open takes a folder", result.returncode == 0 and not result.stderr, result)
    wait_for("  and opens it in Files", lambda: [found["title"] for found in window(files)] == ["folder"], 40)
    close(files)
    for words, problem in [("nothing.txt", "there is no nothing.txt"), ("-a Nothing", "there is no app Nothing")]:
        result = user(f"open {words}")
        check(f"open {words} says what is wrong", result.returncode == 1 and problem in result.stderr, result)
    result = user("open https://example.com")
    check("open takes a web page", result.returncode == 0 and not result.stderr, result)
    # While it gets ready after a login, the browser has a window that nobody sees.
    pages = lambda: [found for found in window(browser) if found["title"] != "porcelain-browser-ready"]
    wait_for("  and opens it in the browser", pages, 60)
    close(browser)
    user("open -a Terminal")
    wait_for("open -a opens an app", lambda: len(window(terminal)) == 1, 30)
    user("open -a terminal")
    time.sleep(2)
    check("  and one that is open comes to the front", len(window(terminal)) == 1, windows())
    user("open -na Terminal")
    wait_for("open -n opens another", lambda: len(window(terminal)) == 2)
    close(terminal)
    user("open -a Terminal --args --title=marked")
    wait_for("open --args passes them on", lambda: any(found["title"] == "marked" for found in window(terminal)), 30)
    close(terminal)
    user("echo from a pipe | open -f", stdin=None)
    wait_for("open -f shows what comes in", lambda: any("open-" in found["title"] for found in window(editor)), 40)
    close(editor)
    with running("exec open -W -e note.txt") as process:
        wait_for("open -We opens", lambda: window(editor), 40)
        check("  and waits", process.poll() is None)
        close(editor)
        check("  until the window is closed", process.wait(10) == 0)


def pids(name):
    return set(root(f"pgrep -u {USER} -f '^[^ ]*{name}'").stdout.split())


def layers():
    said = user("niri msg --json layers").stdout
    return {layer["namespace"] for layer in json.loads(said)} if said.strip() else set()


def ereset():
    user("open -a Terminal")
    wait_for("an app is open", lambda: window("foot"), 30)
    before = {name: pids(name) for name in ("porcelain-shell", "porcelain-settings-daemon", "niri")}
    check("everything runs", all(before.values()), before)
    start = time.monotonic()
    result = user("ereset")
    check(f"ereset, {time.monotonic() - start:.1f} s", result.returncode == 0 and result.stdout == "Restarted\n", result)
    for name in ("porcelain-shell", "porcelain-settings-daemon"):
        after = pids(name)
        check(f"  {name} is a new one", len(after) == 1 and not after & before[name], f"{before[name]} {after}")
    check("  the bar and the dock are there", {"porcelain-bar", "porcelain-dock"} <= layers(), layers())
    check("  niri and the app stay", pids("niri") >= before["niri"] and window("foot"))
    # One that crashed so often that systemd gave up.
    def gave_up():
        user("systemctl --user kill --signal=KILL porcelain-shell.service")
        return "start-limit-hit" in user("systemctl --user show -P Result porcelain-shell.service").stdout
    wait_for("the shell crashes until systemd gives up", gave_up, 30)
    result = user("ereset")
    check("  and ereset brings it back", result.returncode == 0 and "porcelain-bar" in layers(), result)
    for _ in range(4):
        user("systemctl --user kill --signal=KILL porcelain-shell.service")
        time.sleep(1.5)
    shown, code = typed("ereset all", [("[y/N]", "\n")])
    check("ereset all asks, and takes no for an answer", code == 1 and window("foot"), shown)


def ereset_all():
    user("open -a Terminal")
    wait_for("an app is open", lambda: window("foot"), 30)
    before = pids("niri")
    session = root(f"loginctl list-sessions --no-legend | grep -w {USER}").stdout
    with contextlib.suppress(Wrong):
        typed("ereset all", [("[y/N]", "y\n")], timeout=20)
    wait_for("niri is a new one", lambda: pids("niri") and not pids("niri") & before, 30)
    wait_for("the desktop is back", lambda: {"porcelain-bar", "porcelain-dock"} <= layers(), 30)
    check("the apps are closed", not windows(), windows())
    wait_for("the settings daemon is back", lambda: pids("porcelain-settings-daemon"))
    time.sleep(3)
    after = root(f"loginctl list-sessions --no-legend | grep -w {USER}").stdout
    check("still logged in", after.split()[:1] == session.split()[:1] and pids("niri"), f"{session} {after}")


def speed():
    moved = lambda: sum(int(path.read_text()) for path in Path("/sys/class/net").glob("[!l]*/statistics/[rt]x_bytes"))
    before = moved()
    start = time.monotonic()
    result = user("speed", timeout=90)
    took = time.monotonic() - start
    found = re.fullmatch(r"Download  ([\d.]+) Mbit/s\nUpload    ([\d.]+) Mbit/s\n", result.stdout)
    check("speed measures both ways", found and float(found[1]) > 0 and float(found[2]) > 0, result)
    megabytes = (moved() - before) / 1e6
    check(f"  {found[1]} down, {found[2]} up, {megabytes:.0f} MB, {took:.0f} s", megabytes < 215 and took < 30)
    check("  and leaves nothing running", not root(f"pgrep -u {USER} -x curl").stdout)


SOCKETS = """
import socket, sys, time
kind, host, port = sys.argv[1], sys.argv[2], int(sys.argv[3])
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM if kind == "udp" else socket.SOCK_STREAM)
if kind == "udp":
    s.sendto(b"x" * 100, (host, port))
else:
    s.settimeout(5)
    try: s.connect((host, port))
    except OSError: pass
time.sleep(1)
"""


def packets():
    script = Path(f"/home/{USER}/talker")
    script.write_text("#!/usr/bin/python3" + SOCKETS)
    script.chmod(0o755)
    root("resolvectl flush-caches")
    with running("exec packets", admin=True) as process:
        time.sleep(1)
        user("for name in example.org example.net iana.org; do resolvectl query $name; done")
        user(f"curl -s -m 5 -o /dev/null https://{WEB}/")
        user("curl -s -m 5 -o /dev/null http://1.1.1.1/")
        user("./talker udp 192.0.2.7 9999")
        user("./talker tcp 1.1.1.1 81")
        user("ping -c 1 -W 1 1.0.0.1")
        user("curl -s -m 5 -o /dev/null http://127.0.0.1:631/")
        time.sleep(1.5)
        os.killpg(process.pid, signal.SIGINT)
        lines = process.stdout.read().splitlines()
    check("packets names the app and the site", f"curl\t{WEB}" in lines, lines)
    check("  an address without a name", "curl\t1.1.1.1" in lines, lines)
    check("  a script, over UDP, with the port", "talker\t192.0.2.7 port 9999" in lines, lines)
    check("  and over TCP", "talker\t1.1.1.1 port 81" in lines, lines)
    check("  a ping", "ping\t1.0.0.1" in lines, lines)
    check("  who looks up the names", any(line.startswith("systemd-resolved\t") for line in lines), lines)
    check("  nothing that stays inside", not any("127.0.0.1" in line for line in lines), lines)
    check("  each only once", len(lines) == len(set(lines)), lines)

    # In a Terminal: a table, and the screen as it was after.
    admin = [("Password: ", f"{PASSWORD}\n")] * bool(PASSWORD)
    # Several times: on a busy computer one can be over before anyone sees whose it was.
    shown, code = typed("stty cols 90 rows 20; "
                        f"(sleep 3; for i in 1 2 3 4 5; do curl -s -m 5 -o /dev/null https://{WEB}/; sleep 1; done) & packets",
                        [*admin, ("curl  ", "\x03")], timeout=30)
    check("packets draws a table in a Terminal", re.search(rf"curl +{WEB} +[\d.]+ [KM]?B +[\d.]+ [KM]?B", shown), shown[-800:])
    check("  and gives the screen back", shown.rindex("\x1b[?1049l") > shown.rindex("\x1b[?1049h") and "\x1b[?25h" in shown)

    if PASSWORD:
        check("packets needs an administrator", user("sudo -k; packets").returncode != 0)


def state():
    path = Path("/run/porcelain/lockdown.json")
    return json.loads(path.read_text()) if path.exists() else None


def online(timeout=3):
    return user(f"curl -s -m {timeout} -o /dev/null http://{ADDRESS}/").returncode == 0


def rights():
    """Every camera, microphone and radio file with its owner and rights."""
    return root("getfacl -p /dev/video* /dev/snd/* /dev/rfkill 2>/dev/null").stdout


def captures():
    """Microphones and cameras. Some video devices only play or only tell about the picture."""
    def records(path):
        return ":capture:" in root(f"/usr/lib/udev/v4l_id {path}").stdout
    return sorted([*Path("/dev/snd").glob("pcmC*c"), *filter(records, Path("/dev").glob("video[0-9]*"))])


def nodes(kind):
    """The sound server's "Sinks" (speakers) or "Sources" (microphones)."""
    said = user("wpctl status --name", timeout=10).stdout
    part = re.search(rf"{kind}:\n(.*?)\n[^\n\w]*\n", said.partition("Audio")[2], re.S)
    return set(re.findall(r"\d+\. (\S+)", part[1])) - {"auto_null"} if part else set()


RECORD = """
import ctypes
pulse = ctypes.CDLL("libpulse-simple.so.0")
class Spec(ctypes.Structure):
    _fields_ = [("format", ctypes.c_int), ("rate", ctypes.c_uint32), ("channels", ctypes.c_uint8)]
pulse.pa_simple_new.restype = ctypes.c_void_p
pulse.pa_simple_new.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p, ctypes.c_char_p,
                                ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p, ctypes.c_void_p]
pulse.pa_simple_read.argtypes = [ctypes.c_void_p, ctypes.c_void_p, ctypes.c_size_t, ctypes.c_void_p]
stream = pulse.pa_simple_new(None, b"test", 2, None, b"test", ctypes.byref(Spec(3, 48000, 1)), None, None, None)
sound = ctypes.create_string_buffer(48000)
print("recorded" if stream and pulse.pa_simple_read(stream, sound, 48000, None) == 0 else "nothing")
"""


def records_sound():
    """Asks the sound server for half a second from the microphone, as an app does."""
    Path(f"/home/{USER}/record.py").write_text(RECORD)
    return user("timeout 5 python3 record.py").stdout == "recorded\n"


def turn_off_lockdown():
    answers = [("Password: ", f"{PASSWORD}\n")] if PASSWORD else []
    user("sudo -k")
    return typed("lockdown off", answers, timeout=60)


def lockdown():
    for module in ("snd-aloop", "vivid", "hci_vhci"):
        loaded = root(f"modprobe {module}").returncode == 0
        print(f"    {module}: {'there' if loaded else 'not in this kernel'}")
    vhci = open("/dev/vhci", "r+b", buffering=0) if Path("/dev/vhci").exists() else None
    if vhci:
        vhci.write(b"\xff\x00")
        time.sleep(1)
    root("udevadm settle")
    time.sleep(2)
    before = rights()
    recorders = captures()
    if not BARE:
        check("there are microphones, cameras and radios to test with", {path.name[:3] for path in recorders} == {"pcm", "vid"}
              and root("cat /sys/class/rfkill/*/name").stdout, recorders)
    print(f"    {len(recorders)} recording devices: {', '.join(path.name for path in recorders)}")
    print(f"    radios: {root('cat /sys/class/rfkill/*/name').stdout.split()}")
    server = bool(root("rpm -q pipewire").returncode == 0)
    if server:
        try:
            wait_for("sound works before", lambda: nodes("Sinks") and nodes("Sources"), 20)
        except Wrong:
            print(user("wpctl status --name").stdout)
            raise
        sinks, sources = nodes("Sinks"), nodes("Sources")
        print(f"    sinks {sinks}, sources {sources}")
        check("the microphone records", records_sound())
    check("online before", online(10))

    # One connection that is open, and one program that records.
    link = socket.create_connection((WEB, 80), 10)
    link.settimeout(3)
    recorder = None
    if recorders:
        code = f"import os,time\nf=os.open('{recorders[-1]}', os.O_RDWR|os.O_NONBLOCK)\nprint('open',flush=True)\ntime.sleep(999)"
        recorder = subprocess.Popen(["python3", "-c", code], stdout=subprocess.PIPE, text=True)
        check("a program holds a recording device", recorder.stdout.readline() == "open\n")

    start = time.monotonic()
    result = user("lockdown")
    check(f"lockdown needs no password, {time.monotonic() - start:.1f} s",
          result.returncode == 0 and result.stdout == "Lockdown is on\n", result)
    check("  every part says it's off", state() and all(state().values()), state())
    check("  offline", not online())
    link.sendall(f"HEAD / HTTP/1.1\r\nHost: {WEB}\r\n\r\n".encode())
    try:
        answer = link.recv(1)
    except OSError:
        answer = b""
    check("  the open connection is dead", not answer)
    check("  no way out as root", root(f"curl -s -m 3 http://{ADDRESS}/; ping -c1 -W1 1.1.1.1").returncode != 0)
    check("  no way out over IPv6", root("ping -6 -c1 -W1 ff02::1%$(ls /sys/class/net | grep -v lo | head -1)").returncode != 0)
    check("  the computer can talk to itself", root("ping -c1 -W1 127.0.0.1").returncode == 0)
    check("  no recording device to be seen", not captures(), captures())
    if recorder:
        check("  the program that recorded is cut off", recorder.wait(5) != 0)
    check("  every radio is off", "0" not in root("cat /sys/class/rfkill/*/soft").stdout.split())
    if server:
        wait_for("  the speakers still work", lambda: nodes("Sinks") >= sinks, 20)
        check("  an app gets nothing from the microphone", not records_sound())
        user("systemctl --user restart pipewire.service")
        time.sleep(3)
        print(f"    a sound server started now has sinks {nodes('Sinks')}, sources {nodes('Sources')}")
        check("  nor from a new sound server", not records_sound())

    # What someone at the computer could try.
    user("nmcli networking on; nmcli radio wifi on; systemctl --no-ask-password stop porcelain-lockdown.service")
    check("  a user can't switch the radios", not Path("/dev/rfkill").exists()
          and "0" not in root("cat /sys/class/rfkill/*/soft").stdout.split())
    check("  a user can't undo it", all(state().values()) and not online()
          and root("nmcli networking").stdout.strip() == "disabled", state())
    check("  location can't start", root("systemctl start geoclue.service").returncode != 0)

    # Plugged in meanwhile.
    if root("modprobe -r snd-aloop vivid; modprobe snd-aloop && modprobe vivid").returncode == 0:
        root("udevadm settle")
        check("  new devices are hidden too", not captures(), captures())
        others = [path for path in Path("/dev/.porcelain-lockdown").iterdir()]
        check("  and wait out of reach", others and user("ls /dev/.porcelain-lockdown").returncode != 0, others)
    check("lockdown twice is fine", user("lockdown").stdout == "Lockdown is on\n")
    check("speed knows", "lockdown is on" in user("speed").stderr)

    if PASSWORD:
        result = user("sudo -k; lockdown off")
        check("lockdown off needs the password", result.returncode != 0 and state(), result)
    start = time.monotonic()
    shown, code = turn_off_lockdown()
    check(f"lockdown off, {time.monotonic() - start:.1f} s", code == 0 and "Lockdown is off" in shown and state() is None, shown)
    wait_for("  online again", online, 30)
    time.sleep(2)
    check("  every device is back with the same rights", rights() == before, f"\n{before}\n---\n{rights()}")
    check("  nothing is left", not root("nft list tables | grep porcelain; ls /dev/.porcelain-lockdown /run/udev/rules.d "
          "/run/polkit-1/rules.d /var/lib/porcelain | grep lockdown; systemctl list-unit-files --state=masked-runtime --no-legend").stdout.strip())
    if server:
        wait_for("  the microphone and speakers are back",
                 lambda: nodes("Sources") >= sources and nodes("Sinks") >= sinks, 20)
        check("  and it records again", records_sound())
    if vhci:
        # What was off before stays off.
        root("rfkill block bluetooth")
        user("lockdown")
        turn_off_lockdown()
        check("  a radio that was off before stays off", root("rfkill --noheadings --output SOFT list bluetooth").stdout.split() == ["blocked"])
        root("rfkill unblock bluetooth")
        vhci.close()
    log = root("journalctl -u porcelain-lockdown -b -o cat --no-pager | grep -v 'Lockdown\\|Deactivated\\|Consumed'").stdout
    check("no part reported a problem", not log.strip(), log)
    denied = root("journalctl -b _TRANSPORT=audit -o cat --no-pager | grep -i 'denied.*porcelain'").stdout
    check("SELinux had nothing against it", not denied, denied)


def lockdown_before_restart():
    root("modprobe -a snd-aloop vivid; echo snd-aloop > /etc/modules-load.d/test.conf")
    check("lockdown is on", user("lockdown").returncode == 0)


def lockdown_after_restart():
    """Runs before anyone logs in."""
    check("lockdown is on after a restart", state() and all(state().values()), state())
    check("  offline", root(f"curl -s -m 3 http://{ADDRESS}/").returncode != 0 and root("nmcli networking").stdout.strip() == "disabled")
    check("  no recording device to be seen", not captures(), captures())
    order = root("systemctl show -P ActiveEnterTimestampMonotonic porcelain-lockdown NetworkManager").stdout.split()
    check("  since before the network started", int(order[0]) < int(order[1]), order)
    check("lockdown off", root("lockdown off").returncode == 0 and state() is None)
    wait_for("  online again", lambda: root(f"curl -s -m 3 -o /dev/null http://{ADDRESS}/").returncode == 0, 30)
    check("  the microphone is back", captures())


def brew():
    shown, code = typed("brew --version", [("[y/N]", "\n")])
    check("brew asks first", code == 1 and "Install Homebrew" in shown and not Path("/home/linuxbrew").exists(), shown)
    start = time.monotonic()
    answers = [("[y/N]", "y\n")] + ([("Password: ", f"{PASSWORD}\n")] if PASSWORD else [])
    user("sudo -k")
    shown, code = typed("brew --version", answers, timeout=600)
    check(f"brew installs itself, {time.monotonic() - start:.0f} s", code == 0 and "Homebrew " in shown, shown[-1500:])
    print(f"    {root('du -sm /home/linuxbrew').stdout.split()[0]} MB")
    check("  with its analytics off", "disabled" in user("brew analytics").stdout, user("brew analytics"))
    result = user("brew install hello", timeout=300)
    check("brew installs a program", result.returncode == 0, result)
    check("  and it runs in a new Terminal", "Hello, world!" in user("bash -lc hello").stdout, user("bash -lc hello"))
    check("  our own brew stays first", user("bash -lc 'command -v brew'").stdout == "/usr/bin/brew\n")


def brew_after_update():
    check("Homebrew still works after an update", "Hello, world!" in user("bash -lc hello").stdout
          and user("brew list").stdout.split() == ["hello"], user("brew list"))


def version():
    return user("about").stdout.splitlines()[0]


def update():
    """The image that this system follows has a newer version."""
    old = version()
    start = time.monotonic()
    shown, code = typed("update", [], timeout=600)
    check(f"update, {time.monotonic() - start:.0f} s", code == 0 and "is ready, restart to use it" in shown, shown[-800:])
    check("  only its own words", "Failed" not in shown, shown[-800:])
    check("  shows how far it is", "%" in shown and " of " in shown, shown[-800:])
    check("  nothing changes before the restart", version() == old)
    check("update again says the same", "is ready, restart to use it" in user("update", timeout=120).stdout)


def updated():
    result = user("update", timeout=120)
    check("up to date after the restart", result.stdout.startswith("Porcelain is up to date\n"), result)
    print(f"    {version()}")
    admin = [("Password: ", f"{PASSWORD}\n")] * bool(PASSWORD)
    shown, code = typed("unupdate", [*admin, ("[y/N]", "\n")])
    check("unupdate asks, and takes no for an answer", code == 1 and "Go back to Porcelain OS" in shown, shown)
    check("  nothing is queued", not json.loads(root("bootc status --format json").stdout)["status"]["rollbackQueued"])
    shown, code = typed("unupdate", [*admin, ("[y/N]", "y\n")])
    check("unupdate", code == 0 and "is ready, restart to use it" in shown, shown)
    check("unupdate twice doesn't go forward again", "is ready, restart" in root("unupdate").stdout
          and json.loads(root("bootc status --format json").stdout)["status"]["rollbackQueued"])


def unupdated():
    print(f"    {version()}")
    root("systemctl start bootc-fetch-apply-updates.service", timeout=300)
    status = json.loads(root("bootc status --format json").stdout)["status"]
    check("the system doesn't update by itself after unupdate", not status["staged"], status["staged"])
    result = root("unupdate </dev/null")
    check("there is nothing earlier to go back to", result.returncode == 1 and "no earlier version" in result.stderr, result)
    result = user("update", timeout=600)
    check("update brings the new one again", "is ready, restart" in result.stdout, result)
    condition = root("systemctl start bootc-fetch-apply-updates.service; systemctl show -P ConditionResult bootc-fetch-apply-updates.service", timeout=300)
    check("  and automatic updates", condition.stdout.strip() == "yes", condition)


def update_offline():
    root("nmcli networking off")
    try:
        result = user("update", timeout=120)
        check("update without a network says so", result.returncode == 1 and result.stderr == "update: no internet connection\n", result)
    finally:
        root("nmcli networking on; nm-online -q")


PARTS = {name.rstrip("_").replace("_", "-"): part for name, part in list(globals().items())
         if name in ("about", "help_", "stimulant", "lid", "open_", "ereset", "ereset_all", "speed", "packets", "lockdown",
                     "lockdown_before_restart", "lockdown_after_restart", "brew", "brew_after_update",
                     "update", "updated", "unupdated", "update_offline")}

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--user", required=True)
    parser.add_argument("--password-file")
    parser.add_argument("--bare", action="store_true", help="without the devices that lockdown is for, as in a container")
    parser.add_argument("parts", nargs="+", choices=PARTS)
    options = parser.parse_args()
    USER, BARE = options.user, options.bare
    if options.password_file:
        PASSWORD = Path(options.password_file).read_text().strip()
    # Kept, for the parts that start without a network.
    address = Path("/var/tmp/web-address")
    with contextlib.suppress(OSError):
        address.write_text(socket.gethostbyname(WEB))
    ADDRESS = address.read_text()
    failed = []
    for name in options.parts:
        print(f"--- {name}", flush=True)
        try:
            PARTS[name]()
        except (Wrong, subprocess.TimeoutExpired) as problem:
            print(f"WRONG  {problem}", flush=True)
            failed.append(name)
    sys.exit(f"wrong: {', '.join(failed)}" if failed else 0)
