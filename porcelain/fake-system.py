#!/usr/bin/python3
"""Stands in for logind and UPower in test-daemon.sh, on a bus of its own. Going to sleep is
only pretended: it waits, as logind does, until nobody delays it any more, and then writes down
whether the screen was locked.

    fake-system.py LOG

The test steers it through org.porcelain.Test: Battery(b), Inhibit(s), Sleep(), Lock()."""

import os
import subprocess
import sys

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

LOGIND = "org.freedesktop.login1"
UPOWER = "org.freedesktop.UPower"
TEST = "org.porcelain.Test"
PROPERTIES = "org.freedesktop.DBus.Properties"
SESSION = "/org/freedesktop/login1/session/_31"


def log(line):
    with open(sys.argv[1], "a") as file:
        file.write(line + "\n")


class Object(dbus.service.Object):
    """An object with properties."""

    def __init__(self, bus, path, properties):
        super().__init__(bus, path)
        self.properties = properties

    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, _interface, name):
        return self.properties[name]

    @dbus.service.signal(PROPERTIES, signature="sa{sv}as")
    def PropertiesChanged(self, interface, changed, gone):
        pass

    def change(self, interface, name, value):
        self.properties[name] = value
        self.PropertiesChanged(interface, {name: value}, [])


class Session(Object):
    SUPPORTS_MULTIPLE_OBJECT_PATHS = True

    @dbus.service.method(LOGIND + ".Session", in_signature="b")
    def SetLockedHint(self, locked):
        log(f"locked hint {bool(locked)}")

    @dbus.service.signal(LOGIND + ".Session")
    def Lock(self):
        pass


class Logind(Object):
    delays = []

    @dbus.service.method(LOGIND + ".Manager", in_signature="s", out_signature="o")
    def GetSession(self, _id):
        return dbus.ObjectPath(SESSION)

    @dbus.service.method(LOGIND + ".Manager", out_signature="s")
    def CanSuspend(self):
        return "yes"

    @dbus.service.method(LOGIND + ".Manager", in_signature="ssss", out_signature="h")
    def Inhibit(self, what, _who, _why, mode):
        ours, theirs = os.pipe()
        os.set_blocking(ours, False)
        self.delays.append(ours)
        log(f"inhibit {what} {mode}")
        reply = dbus.types.UnixFd(theirs)
        os.close(theirs)
        return reply

    @dbus.service.method(LOGIND + ".Manager", in_signature="b")
    def Suspend(self, _interactive):
        log("suspend asked")
        self.sleep()

    @dbus.service.signal(LOGIND + ".Manager", signature="b")
    def PrepareForSleep(self, start):
        pass

    def sleep(self):
        self.PrepareForSleep(True)
        self.waited = 0
        GLib.timeout_add(50, self.try_to_sleep)

    def try_to_sleep(self):
        def held(delay):
            try:
                return os.read(delay, 1) != b""  # Nothing to read: every other end is closed.
            except BlockingIOError:
                return True

        self.waited += 50
        if any([held(delay) for delay in self.delays]) and self.waited < 5000:
            return True
        self.delays.clear()
        locked = subprocess.run(["pgrep", "-x", "-r", "R,S,D", "swaylock"], stdout=subprocess.DEVNULL).returncode == 0
        log(f"slept locked={locked} late={self.waited >= 5000}")
        GLib.timeout_add(300, self.wake)
        return False

    def wake(self):
        self.PrepareForSleep(False)
        return False


class Test(dbus.service.Object):
    @dbus.service.method(TEST, in_signature="b")
    def Battery(self, on):
        upower.change(UPOWER, "OnBattery", on)

    @dbus.service.method(TEST, in_signature="s")
    def Inhibit(self, what):
        logind.change(LOGIND + ".Manager", "BlockInhibited", what)

    @dbus.service.method(TEST)
    def Sleep(self):
        logind.sleep()

    @dbus.service.method(TEST)
    def Lock(self):
        session.Lock()


dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
logind = Logind(bus, "/org/freedesktop/login1", {"BlockInhibited": "handle-power-key"})
session = Session(bus, SESSION, {"Id": "1"})
session.add_to_connection(bus, "/org/freedesktop/login1/session/auto")
upower = Object(bus, "/org/freedesktop/UPower", {"OnBattery": False})
device = Object(bus, "/org/freedesktop/UPower/devices/DisplayDevice", {"IsPresent": True})
test = Test(bus, "/")
names = [dbus.service.BusName(name, bus) for name in (LOGIND, UPOWER, TEST)]
log("ready")
GLib.MainLoop().run()
