#!/usr/bin/python3
"""Stands in for logind and UPower in test-daemon.sh, on a bus of its own. Going to sleep is
only pretended: the computer is awake again a moment later.

    fake-system.py LOG

The test steers it through org.porcelain.Test: Battery(b), Inhibit(s), Sleep()."""

import sys

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

LOGIND = "org.freedesktop.login1"
UPOWER = "org.freedesktop.UPower"
TEST = "org.porcelain.Test"
PROPERTIES = "org.freedesktop.DBus.Properties"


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


class Logind(Object):
    @dbus.service.method(LOGIND + ".Manager", out_signature="s")
    def CanSuspend(self):
        return "yes"

    @dbus.service.method(LOGIND + ".Manager", in_signature="b")
    def Suspend(self, _interactive):
        log("suspend asked")
        self.sleep()

    @dbus.service.signal(LOGIND + ".Manager", signature="b")
    def PrepareForSleep(self, start):
        pass

    def sleep(self):
        self.PrepareForSleep(True)
        GLib.timeout_add(300, self.wake)

    def wake(self):
        log("awake")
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


dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
logind = Logind(bus, "/org/freedesktop/login1", {"BlockInhibited": "handle-power-key"})
upower = Object(bus, "/org/freedesktop/UPower", {"OnBattery": False})
device = Object(bus, "/org/freedesktop/UPower/devices/DisplayDevice", {"IsPresent": True})
test = Test(bus, "/")
names = [dbus.service.BusName(name, bus) for name in (LOGIND, UPOWER, TEST)]
log("ready")
GLib.MainLoop().run()
