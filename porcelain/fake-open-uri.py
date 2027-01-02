"""Stands in for the desktop's portal in test-apps.sh: writes down what it is asked to open. fake-open-uri.py FILE"""
import sys

from gi.repository import Gio, GLib

WHAT = """<node><interface name="org.freedesktop.portal.OpenURI">
<method name="OpenURI"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
<method name="OpenFile"><arg type="s" direction="in"/><arg type="h" direction="in"/><arg type="a{sv}" direction="in"/><arg type="o" direction="out"/></method>
<property name="version" type="u" access="read"/>
</interface></node>"""


def asked(bus, sender, path, interface, method, words, answer):
    with open(sys.argv[1], "a") as out:
        out.write((words[1] if method == "OpenURI" else "file") + "\n")
    request = "/org/freedesktop/portal/desktop/request/%s/%s" % (sender[1:].replace(".", "_"), words[2].get("handle_token", "t"))
    answer.return_value(GLib.Variant("(o)", (request,)))
    bus.emit_signal(sender, request, "org.freedesktop.portal.Request", "Response", GLib.Variant("(ua{sv})", (0, {})))


def ready(bus, name):
    bus.register_object("/org/freedesktop/portal/desktop", Gio.DBusNodeInfo.new_for_xml(WHAT).interfaces[0], asked,
                        lambda *_: GLib.Variant("u", 4), None)
    open(sys.argv[1], "w").close()


Gio.bus_own_name(Gio.BusType.SESSION, "org.freedesktop.portal.Desktop", 0, ready, None, None)
GLib.MainLoop().run()
