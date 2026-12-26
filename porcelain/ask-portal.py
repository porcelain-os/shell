#!/usr/bin/python3
"""Asks the system's portal for a file, like any program does, and prints the answer.

  ask-portal.py OpenFile|SaveFile|SaveFiles [options as Python, with GLib in reach] [seconds]
prints the code and what came with it as JSON. After so many seconds it takes the question back.
"""

import json
import sys

from gi.repository import Gio, GLib

method = sys.argv[1]
options = eval(sys.argv[2]) if len(sys.argv) > 2 else {}  # Only the test beside this calls it.
bus = Gio.bus_get_sync(Gio.BusType.SESSION)
loop = GLib.MainLoop()
token = "test"
name = bus.get_unique_name()[1:].replace(".", "_")
request = f"/org/freedesktop/portal/desktop/request/{name}/{token}"


def answered(_bus, _sender, _path, _interface, _signal, answer):
    code, results = answer.unpack()
    print(json.dumps([code, results], sort_keys=True))
    loop.quit()


def take_back():
    bus.call_sync("org.freedesktop.portal.Desktop", request, "org.freedesktop.portal.Request",
                  "Close", None, None, Gio.DBusCallFlags.NONE, -1)
    print("taken back")
    loop.quit()


bus.signal_subscribe("org.freedesktop.portal.Desktop", "org.freedesktop.portal.Request", "Response",
                     request, None, Gio.DBusSignalFlags.NONE, answered)
options["handle_token"] = GLib.Variant("s", token)
bus.call_sync("org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
              "org.freedesktop.portal.FileChooser", method,
              GLib.Variant("(ssa{sv})", ("", "Asked", options)), None, Gio.DBusCallFlags.NONE, -1)
if len(sys.argv) > 3:
    GLib.timeout_add_seconds(int(sys.argv[3]), take_back)
loop.run()
