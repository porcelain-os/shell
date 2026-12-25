#!/usr/bin/python3
"""Plays polkit on the system bus, for questions that the real one asks only with bad luck, or never:

    fake-polkit.py OUT LETTERS...

Asks whoever registers one question for each number, all at once and before it even has the answer to
its registration. The number says how many letters the question's name has. Writes each answer into
OUT, as the question's place and the error. Run it as polkit's own user, while polkit is stopped."""

import sys

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

NAME = "org.freedesktop.PolicyKit1"
AGENT = NAME + ".AuthenticationAgent"
out, letters = sys.argv[1], [int(number) for number in sys.argv[2:]]


class Authority(dbus.service.Object):
    @dbus.service.method(NAME + ".Authority", "(sa{sv})ss", "", sender_keyword="sender")
    def RegisterAuthenticationAgent(self, _subject, _language, path, sender=None):
        for number, length in enumerate(letters):
            person = ("unix-user", {"uid": dbus.UInt32(1000, variant_level=1)})
            details = dbus.Dictionary({}, "ss")
            question = ("org.example.x", f"Question {number}", "", details, "x" * length, [person])
            bus.call_async(
                sender, path, AGENT, "BeginAuthentication", "sssa{ss}sa(sa{sv})", question,
                lambda number=number: say(number, "yes"),
                lambda error, number=number: say(number, error.get_dbus_name()),
                timeout=60,
            )  # fmt: skip


def say(number, answer):
    with open(out, "a") as file:
        print(number, answer, file=file)


dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SystemBus()
name = dbus.service.BusName(NAME, bus, do_not_queue=True)
authority = Authority(bus, "/org/freedesktop/PolicyKit1/Authority")
GLib.MainLoop().run()
