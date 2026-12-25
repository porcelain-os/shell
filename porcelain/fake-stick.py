#!/usr/bin/python3
"""A USB stick that is only a file, plugged into this computer's kernel (usbip's vhci_hcd) like a
real one. It is in for as long as this runs; ending it is pulling the stick out.

    fake-stick.py IMAGE [--name NAME] [--read-only] [--slow] [--fixed] [--stays]

--slow writes 4 MB a second. --fixed is a hard disk, in one piece. --stays doesn't
listen when it is ejected. SIGUSR1 takes the card out or puts it back, as in a reader, which looks
the same as a stick. Needs root, and a throwaway computer: see test-sticks.sh."""

import argparse
import os
import signal
import socket
import struct
import sys
import time
from pathlib import Path

VHCI = Path("/sys/devices/platform/vhci_hcd.0")
SECTOR = 512
HIGH_SPEED = 3
STALL, UNLINKED = -32, -104


class Stick:
    def __init__(self, options):
        self.image = open(options.image, "rb" if options.read_only else "r+b", buffering=0)
        self.sectors = os.fstat(self.image.fileno()).st_size // SECTOR
        self.options = options
        self.strings = ["", "Porcelain", options.name, f"TEST{os.getpid():08}"]
        self.has_card, self.changed = True, False
        self.sense = (0, 0)
        self.phase = "command"

    # ---- USB

    def control(self, setup):
        kind, request, value, _index, length = struct.unpack("<BBHHH", setup)
        if request == 6 and kind == 0x80:
            data = self.descriptor(value >> 8, value & 255)
            return data[:length] if data else None
        if (kind, request) == (0xA1, 0xFE):  # how many slots
            return b"\0"
        if request == 0:
            return b"\0\0"
        if request in (1, 3, 9, 11) or (kind, request) == (0x21, 0xFF):
            self.phase = "command" if request == 0xFF else self.phase
            return b""
        return None

    def descriptor(self, kind, index):
        if kind == 1:
            return struct.pack("<BBHBBBBHHHBBBB", 18, 1, 0x200, 0, 0, 0, 64, 0x1209, 1, 0x100, 1, 2, 3, 1)
        if kind == 2:
            ends = b"".join(struct.pack("<BBBBHB", 7, 5, end, 2, 512, 0) for end in (0x81, 0x02))
            face = struct.pack("<BBBBBBBBB", 9, 4, 0, 0, 2, 8, 6, 0x50, 0)
            return struct.pack("<BBHBBBBB", 9, 2, 32, 1, 1, 0, 0x80, 50) + face + ends
        if kind == 3:
            text = self.strings[index].encode("utf-16le") if index else b"\x09\x04"
            return bytes([2 + len(text), 3]) + text
        return None

    def bulk_out(self, data):
        if self.phase == "out":
            self.write(data)
            self.left -= len(data)
            if self.left <= 0:
                self.phase = "status"
        else:
            _, self.tag, self.left, way, _slot, size = struct.unpack("<4sIIBBB", data[:15])
            self.reply, self.ok = b"", True
            self.command(data[15:15 + size])
            if not self.left:
                self.phase = "status"
            else:
                self.phase = "in" if way & 0x80 else "out"

    def bulk_in(self, length):
        if self.phase == "in":
            data, self.reply = self.reply[:length], self.reply[length:]
            self.left -= length
            if self.left <= 0 or len(data) < length:
                self.phase = "status"
            return data
        self.phase = "command"
        return struct.pack("<4sIIB", b"USBS", self.tag, 0, 0 if self.ok else 1)

    # ---- The disk

    def fail(self, key, code):
        self.ok, self.sense = False, (key, code)

    def command(self, words):
        code = words[0]
        if code == 0x12:
            name = self.options.name.encode()[:16].ljust(16)
            self.reply = bytes([0, 0 if self.options.fixed else 0x80, 4, 2, 31, 0, 0, 0]) + b"Test    " + name + b"1.00"
        elif code == 0x03:
            key, extra = self.sense
            self.reply = bytes([0x70, 0, key, 0, 0, 0, 0, 10, 0, 0, 0, 0, extra, 0, 0, 0, 0, 0])
            self.sense = (0, 0)
        elif code == 0x1B:
            if words[4] & 3 == 2 and not (self.options.fixed or self.options.stays):
                self.has_card = False
        elif not self.has_card:
            self.fail(2, 0x3A)
        elif self.changed:
            self.changed = False
            self.fail(6, 0x28)
        elif code == 0x25:
            self.reply = struct.pack(">II", self.sectors - 1, SECTOR)
        elif code == 0x1A:
            self.reply = bytes([3, 0, 0x80 if self.options.read_only else 0, 0])
        elif code == 0x28:
            at, size = struct.unpack(">I", words[2:6])[0], struct.unpack(">H", words[7:9])[0]
            self.reply = os.pread(self.image.fileno(), size * SECTOR, at * SECTOR)
        elif code == 0x2A:
            self.at = struct.unpack(">I", words[2:6])[0] * SECTOR
            if self.options.read_only:
                self.fail(7, 0x27)
        elif code not in (0x00, 0x1E, 0x35, 0x2F):
            self.fail(5, 0x20)

    def write(self, data):
        if self.ok:
            if self.options.slow:
                time.sleep(len(data) / (4 << 20))
            os.pwrite(self.image.fileno(), data, self.at)
            self.at += len(data)

    def swap(self, *_):
        self.has_card = not self.has_card
        self.changed = self.has_card


def plug_in(theirs):
    for line in (VHCI / "status").read_text().splitlines()[1:]:
        hub, port, state = line.split()[:3]
        if hub == "hs" and int(state) == 4:
            try:
                (VHCI / "attach").write_text(f"{int(port)} {theirs.fileno()} {0x10000 + os.getpid() % 0xFFFF} {HIGH_SPEED}")
                return
            except OSError:
                continue  # someone else was faster
    sys.exit("no free port")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("image")
    parser.add_argument("--name", default="Test Stick")
    parser.add_argument("--read-only", action="store_true")
    parser.add_argument("--slow", action="store_true")
    parser.add_argument("--fixed", action="store_true")
    parser.add_argument("--stays", action="store_true")
    stick = Stick(parser.parse_args())
    signal.signal(signal.SIGUSR1, stick.swap)
    signal.signal(signal.SIGTERM, lambda *_: os._exit(0))
    ours, theirs = socket.socketpair()
    plug_in(theirs)
    theirs.close()
    stream = ours.makefile("rb")
    while head := stream.read(48):
        command, number, _device, way, end = struct.unpack(">IIIII", head[:20])
        if command == 2:  # Everything was answered already.
            ours.sendall(struct.pack(">IIIIIi24x", 4, number, 0, 0, 0, 0))
            continue
        _flags, length = struct.unpack(">Ii", head[20:28])
        data = stream.read(length) if way == 0 and length else b""
        status, reply = 0, b""
        if end == 0:
            reply = stick.control(head[40:48])
            if reply is None:
                status, reply = STALL, b""
        elif way:
            reply = stick.bulk_in(length)
        else:
            stick.bulk_out(data)
        done = len(reply) if way else (0 if status else length)
        ours.sendall(struct.pack(">IIIIIiiiii8x", 3, number, 0, 0, 0, status, done, 0, 0, 0) + (reply if way else b""))


if __name__ == "__main__":
    main()
