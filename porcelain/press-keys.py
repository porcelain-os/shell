#!/usr/bin/python3
"""Presses keys as a keyboard would, by their numbers in linux/input-event-codes.h:

    press-keys.py CODE...

Several with a + between them are held together, like 29+47 for Ctrl+V.
Needs $WAYLAND_DISPLAY to be a compositor with zwp_virtual_keyboard_manager_v1, like sway. A niri
inside it then takes them for real ones."""

import array
import os
import socket
import struct
import sys
import tempfile
import time

DISPLAY, REGISTRY, DONE, SEAT, MANAGER, KEYBOARD = range(1, 7)
KEYMAP = b"""xkb_keymap {
    xkb_keycodes { include "evdev+aliases(qwerty)" };
    xkb_types { include "complete" };
    xkb_compat { include "complete" };
    xkb_symbols { include "pc+us+inet(evdev)" };
};\0"""

wayland = socket.socket(socket.AF_UNIX)
wayland.connect(os.path.join(os.environ["XDG_RUNTIME_DIR"], os.environ["WAYLAND_DISPLAY"]))


def send(target, request, body=b"", file=None):
    message = struct.pack("IHH", target, request, 8 + len(body)) + body
    files = [(socket.SOL_SOCKET, socket.SCM_RIGHTS, array.array("i", [file]))] if file else []
    wayland.sendmsg([message], files)


def globals_of():
    send(DISPLAY, 1, struct.pack("I", REGISTRY))
    send(DISPLAY, 0, struct.pack("I", DONE))
    found, data = {}, b""
    while True:
        data += wayland.recv(65536)
        while len(data) >= 8:
            target, event, length = struct.unpack("IHH", data[:8])
            if len(data) < length:
                break
            body, data = data[8:length], data[length:]
            if target == REGISTRY and event == 0:
                number, size = struct.unpack("II", body[:8])
                found[body[8 : 7 + size].decode()] = number
            if target == DONE:
                return found


def bind(numbers, name, new):
    text = name.encode() + b"\0"
    padded = struct.pack("I", len(text)) + text + b"\0" * (-len(text) % 4)
    send(REGISTRY, 0, struct.pack("I", numbers[name]) + padded + struct.pack("II", 1, new))


numbers = globals_of()
bind(numbers, "wl_seat", SEAT)
bind(numbers, "zwp_virtual_keyboard_manager_v1", MANAGER)
send(MANAGER, 0, struct.pack("II", SEAT, KEYBOARD))
with tempfile.TemporaryFile() as keymap:
    keymap.write(KEYMAP)
    keymap.flush()
    send(KEYBOARD, 0, struct.pack("II", 1, len(KEYMAP)), keymap.fileno())
time.sleep(0.15)
CONTROL, held = 29, 0
for keys in sys.argv[1:]:
    codes = [int(code) for code in keys.split("+")]
    for code, down in [(code, 1) for code in codes] + [(code, 0) for code in reversed(codes)]:
        now = int(time.monotonic() * 1000) & 0xFFFFFFFF
        send(KEYBOARD, 1, struct.pack("III", now, code, down))
        if code == CONTROL:
            # A keyboard like this one has to say itself which modifiers are held.
            held = 4 if down else 0
            send(KEYBOARD, 2, struct.pack("IIII", held, 0, 0, 0))
        time.sleep(0.03)
time.sleep(0.05)
