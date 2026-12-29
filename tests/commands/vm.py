#!/usr/bin/env python3
"""Boots Porcelain OS with this shell in a virtual machine and runs check.py in it.

    vm.py --boot-test DIR --disk disk.raw --out results/ desktop|update

DIR is tests/boot of porcelain-os/porcelain-os, whose virtual machine this uses.
"""

import argparse
import secrets
import sys
import time
from pathlib import Path

USER = "tester"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--boot-test", type=Path, required=True)
    parser.add_argument("--disk", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("what", choices=["desktop", "update"])
    options = parser.parse_args()
    sys.path.insert(0, str(options.boot_test))
    global boot_test
    import boot_test

    options.out.mkdir(parents=True, exist_ok=True)
    password = secrets.token_hex(6)
    vm = boot_test.Vm(options.disk, options.out)
    try:
        started(vm)
        # The first account is an administrator's, as the installer makes it.
        vm.run(f"useradd --create-home --uid 1000 --groups wheel {USER} && echo {USER}:{password} | chpasswd\n"
               f"install -m 600 /dev/null /root/password && echo {password} > /root/password")
        # The login screen only looks for people when it starts.
        vm.run(f"systemctl stop greetd; rm -f {boot_test.LOGIN_SHOWN}; systemctl start greetd")
        boot_test.wait_for_login(vm)
        for name in ("check.py", "power.py"):
            put(vm, Path(__file__).with_name(name), f"/root/{name}")
        right = {"desktop": desktop, "update": update}[options.what](vm, password)
    finally:
        try:
            log = vm.run("journalctl --no-pager -o short-monotonic | tail -c 3000000 | gzip | base64 -w0", timeout=60)
            (options.out / "journal.gz.base64").write_text(log)
        except Exception as problem:  # noqa: BLE001 - the test's own result matters more
            boot_test.log(f"no journal: {problem}")
        vm.stop()
    sys.exit(0 if right else 1)


def put(vm, path, to):
    """In pieces, since a command can only be so long."""
    vm.run(f": > {to}")
    text = path.read_bytes()
    for at in range(0, len(text), 20000):
        vm.run(f"python3 -c 'import sys; sys.stdout.buffer.write(bytes.fromhex(\"{text[at:at + 20000].hex()}\"))' >> {to}")


def started(vm):
    boot_test.wait_for("an answer from the system", vm.answers, 180)
    boot_test.wait_for_login(vm)


def restart(vm):
    boot_test.log("restarting")
    before = vm.run("cat /proc/sys/kernel/random/boot_id")
    vm.shell.sendall(b"systemctl reboot\n")
    time.sleep(5)

    def back():
        vm.buffer = b""
        try:
            return vm.run("cat /proc/sys/kernel/random/boot_id", timeout=2, check=False) not in ("", before)
        except TimeoutError:
            return False

    boot_test.wait_for("the system after a restart", back, 240)
    started(vm)


def log_in(vm, password):
    # The login screen has the only person already chosen.
    time.sleep(2)
    vm.type(f"{password}\n")
    boot_test.wait_for("the desktop", lambda: {"porcelain-bar", "porcelain-dock"} <= boot_test.layers(vm), 60)
    boot_test.log("logged in")


def check(vm, *parts, timeout=600):
    said = vm.run(f"python3 /root/check.py --user {USER} --password-file /root/password {' '.join(parts)} 2>&1; echo \"exit $?\"",
                  timeout=timeout, check=False)
    print(said, flush=True)
    return said.endswith("exit 0")


def desktop(vm, password):
    log_in(vm, password)
    # All of them, also when one is wrong: a run takes long.
    right = [check(vm, "about", "help", "stimulant", "speed", "packets", "open", "ereset", "lockdown"),
             check(vm, "lid"),
             check(vm, "ereset-all"),
             check(vm, "lockdown-before-restart")]
    restart(vm)
    right.append(check(vm, "lockdown-after-restart"))
    return all(right)


def update(vm, password):
    log_in(vm, password)
    if not check(vm, "brew", "update-offline", "update", timeout=1500):
        return False
    restart(vm)
    log_in(vm, password)
    if not check(vm, "brew-after-update", "updated", timeout=900):
        return False
    restart(vm)
    log_in(vm, password)
    return check(vm, "unupdated", timeout=1200)


if __name__ == "__main__":
    main()
