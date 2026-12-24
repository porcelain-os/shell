#!/usr/bin/python3
"""Stands in for NetworkManager and UPower in test-wakeups.sh, on a bus of its own: a laptop
with a battery, connected to Wi-Fi. Like the real one, it never stops talking: ten times a
second it says something that changes nothing on screen.

    fake-network.py LOG

Writes a line for every question it's asked. The test steers it through org.porcelain.Test:
Connected(b), Battery(percent d, seconds left x)."""

import sys

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

NM = "org.freedesktop.NetworkManager"
ROOT = "/org/freedesktop/NetworkManager"
DEVICE = NM + ".Device"
WIRELESS = DEVICE + ".Wireless"
POINT = NM + ".AccessPoint"
UPOWER = "org.freedesktop.UPower"
TEST = "org.porcelain.Test"
PROPERTIES = "org.freedesktop.DBus.Properties"


def log(line):
    with open(sys.argv[1], "a") as file:
        file.write(line + "\n")


class Object(dbus.service.Object):
    """An object with properties."""

    def __init__(self, path, properties):
        super().__init__(bus, path)
        self.path = path
        self.properties = properties

    @dbus.service.method(PROPERTIES, in_signature="ss", out_signature="v")
    def Get(self, _interface, name):
        log(f"asked {self.path} {name}")
        return self.properties[name]

    @dbus.service.method(PROPERTIES, in_signature="s", out_signature="a{sv}")
    def GetAll(self, _interface):
        log(f"asked {self.path} everything")
        return self.properties

    @dbus.service.signal(PROPERTIES, signature="sa{sv}as")
    def PropertiesChanged(self, interface, changed, gone):
        pass

    def change(self, interface, name, value):
        self.properties[name] = value
        self.PropertiesChanged(interface, {name: value}, [])


class Device(Object):
    @dbus.service.signal(DEVICE, signature="uuu")
    def StateChanged(self, new, old, reason):
        pass

    @dbus.service.signal(WIRELESS, signature="o")
    def AccessPointAdded(self, point):
        pass

    @dbus.service.signal(WIRELESS, signature="o")
    def AccessPointRemoved(self, point):
        pass

    @dbus.service.method(WIRELESS, in_signature="a{sv}")
    def RequestScan(self, _options):
        log("asked for a scan")


class Settings(dbus.service.Object):
    @dbus.service.method(NM + ".Settings", out_signature="ao")
    def ListConnections(self):
        log("asked for the saved networks")
        return []


class Test(dbus.service.Object):
    @dbus.service.method(TEST, in_signature="b")
    def Connected(self, on):
        old, new = (30, 100) if on else (100, 30)
        wifi.change(DEVICE, "State", dbus.UInt32(new))
        wifi.StateChanged(new, old, 0)

    @dbus.service.method(TEST, in_signature="dx")
    def Battery(self, percent, seconds):
        news = {"Percentage": percent, "TimeToEmpty": seconds, "UpdateTime": dbus.UInt64(seconds)}
        battery.properties.update(news)
        battery.PropertiesChanged(UPOWER + ".Device", news, [])


said = 0


def chatter():
    """What a laptop's NetworkManager says while nothing happens."""
    global said
    said += 1
    match said % 8:
        case 0:
            wifi.change(WIRELESS, "Bitrate", dbus.UInt32(54000 + said))
        case 1:
            wifi.change(DEVICE + ".Statistics", "RxBytes", dbus.UInt64(said))
        case 2:
            wifi.change(WIRELESS, "LastScan", dbus.Int64(said))
        case 3:
            point.change(POINT, "Strength", dbus.Byte(50 + said % 40))
        case 4:
            point.change(POINT, "LastSeen", dbus.Int32(said))
        case 5:
            wifi.AccessPointAdded(ROOT + "/AccessPoint/9")
        case 6:
            wifi.AccessPointRemoved(ROOT + "/AccessPoint/9")
        case 7:
            wifi.PropertiesChanged(DEVICE, {"Ip4Config": dbus.ObjectPath("/")}, [])
    return True


dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
point = Object(
    ROOT + "/AccessPoint/1",
    {
        "Ssid": dbus.ByteArray(b"Home"),
        "Strength": dbus.Byte(80),
        "Flags": dbus.UInt32(1),
        "WpaFlags": dbus.UInt32(0),
        "RsnFlags": dbus.UInt32(0x100),
    },
)
wifi = Device(
    ROOT + "/Devices/1",
    {
        "State": dbus.UInt32(100),
        "DeviceType": dbus.UInt32(2),
        "AccessPoints": dbus.Array([dbus.ObjectPath(point.path)], signature="o"),
        "ActiveAccessPoint": dbus.ObjectPath(point.path),
    },
)
manager = Object(
    ROOT,
    {
        "Devices": dbus.Array([dbus.ObjectPath(wifi.path)], signature="o"),
        "WirelessEnabled": True,
    },
)
settings = Settings(bus, ROOT + "/Settings")
battery = Object(
    "/org/freedesktop/UPower/devices/DisplayDevice",
    {
        "IsPresent": True,
        "Type": dbus.UInt32(2),
        "State": dbus.UInt32(2),
        "Percentage": 80.0,
        "TimeToEmpty": dbus.Int64(7800),
        "TimeToFull": dbus.Int64(0),
    },
)
test = Test(bus, "/")
names = [dbus.service.BusName(name, bus) for name in (NM, UPOWER, TEST)]
GLib.timeout_add(100, chatter)
log("ready")
GLib.MainLoop().run()
