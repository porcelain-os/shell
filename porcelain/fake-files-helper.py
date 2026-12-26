#!/usr/bin/python3
"""Stands in for the root program behind sudo mode in Files, for test-settings-pages.sh:

    fake-files-helper.py SOCKET

The first time someone asks for the permission, the answer is that they closed the password window.
After that it is given, a moment later."""

import json
import os
import socket
import sys
import time

allowed, asked = False, 0
listens = socket.socket(socket.AF_UNIX)
listens.bind(sys.argv[1])
listens.listen()
while True:
    line, _ = listens.accept()
    ask = json.loads(line.makefile().readline())
    answer = None
    if ask == "Allow":
        time.sleep(1)
        asked += 1
        allowed = asked > 1
        if not allowed:
            answer = {"Refused": "Dismissed"}
    elif ask == "TakeBack":
        allowed = False
    answer = answer or {"State": {"allowed": allowed, "administrator": True}}
    line.sendall(json.dumps(answer).encode() + b"\n")
    line.close()
