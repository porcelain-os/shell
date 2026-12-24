#!/usr/bin/python3
"""Whether a banner really gets on the screen, and for how long.

    on-screen.py X Y WIDTH HEIGHT COMMAND...

Runs the command and takes pictures of that part of $WAYLAND_DISPLAY's screen, as many as grim
can. Fails if it doesn't look different soon, or not for as long as a banner stays."""

import subprocess
import sys
import time

SOON = 0.8  # seconds; generous, for slow machines that draw in software
STAY = 1.15  # a banner stays 1.2 s; less the time between two pictures
WATCH = 3.0


def look():
    x, y, width, height = sys.argv[1:5]
    grim = ["grim", "-t", "ppm", "-g", f"{x},{y} {width}x{height}", "-"]
    return subprocess.run(grim, stdout=subprocess.PIPE, check=True).stdout


def differ(a, b):
    """More than 2% of the picture changed."""
    return sum(abs(p - q) > 6 for p, q in zip(a, b)) > len(a) * 0.02


before = look()
start = time.monotonic()
subprocess.run(sys.argv[5:], check=True)
seen = []
while (now := time.monotonic() - start) < WATCH:
    if differ(look(), before):
        seen.append(now)
if not seen:
    sys.exit("never on screen")
first, last = seen[0], seen[-1]
print(f"on screen after {first * 1000:.0f} ms, for {(last - first) * 1000:.0f} ms")
sys.exit(first > SOON or last - first < STAY)
