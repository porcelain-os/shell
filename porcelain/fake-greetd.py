#!/usr/bin/python3
"""A greetd for tests: it checks one made-up password and starts nothing.

    fake-greetd.py SOCKET LOG PASSWORD

The log gets a line for each login: the person, and "asked again", "in", "wrong" or "canceled". Who is called "eva" has
a second password, the same with a 2 behind it, that is asked for in the same words."""

import json
import socket
import struct
import sys
import time

path, log, password = sys.argv[1:]
door = socket.socket(socket.AF_UNIX)
door.bind(path)
door.listen()


def receive(line):
    size = line.recv(4, socket.MSG_WAITALL)
    if len(size) < 4:
        return None
    return json.loads(line.recv(struct.unpack("=I", size)[0], socket.MSG_WAITALL))


def send(line, **what):
    text = json.dumps(what).encode()
    line.sendall(struct.pack("=I", len(text)) + text)


def note(who, what):
    with open(log, "a", encoding="utf-8") as file:
        file.write(f"{who} {what}\n")


while True:
    line, _ = door.accept()
    who = None
    while (message := receive(line)) is not None:
        kind = message["type"]
        if kind == "create_session":
            who = message["username"]
            wants = [password, f"{password}2"] if who == "eva" else [password]
            send(line, type="auth_message", auth_message_type="secret", auth_message="Password:")
        elif kind == "post_auth_message_response":
            # As PAM takes its time, so that the dots can be seen.
            time.sleep(0.7)
            if message["response"] == wants.pop(0):
                if wants:
                    note(who, "asked again")
                    send(line, type="auth_message", auth_message_type="secret", auth_message="Password:")
                else:
                    send(line, type="success")
            else:
                note(who, "wrong")
                send(line, type="error", error_type="auth_error", description="AUTH_ERR")
        elif kind == "start_session":
            note(who, "in")
            send(line, type="success")
        else:
            note(who, "canceled")
            send(line, type="success")
