#!/usr/bin/env python3
"""UPower with a charger and a battery that aren't there, for check.py. The file `charger` next to
this one, 1 or 0, says whether the charger is in. Runs as upower.service, in umockdev-wrapper."""

import subprocess
import sys
import time
from pathlib import Path

import gi

gi.require_version("UMockdev", "1.0")
from gi.repository import UMockdev  # noqa: E402

CHARGER = Path(__file__).with_name("charger")
STATUS = {"1": "Charging", "0": "Discharging"}

said = CHARGER.read_text().strip()
devices = UMockdev.Testbed.new()
charger = devices.add_device("power_supply", "AC", None, ["type", "Mains", "online", said], [])
battery = devices.add_device("power_supply", "BAT0", None, [
    "type", "Battery", "present", "1", "status", STATUS[said], "energy_full", "60000000", "energy_full_design", "60000000",
    "energy_now", "30000000", "power_now", "5000000", "voltage_now", "12000000"], [])
upower = subprocess.Popen(sys.argv[1:])
while upower.poll() is None:
    time.sleep(0.05)
    now = CHARGER.read_text().strip()
    if now in STATUS and now != said:
        said = now
        devices.set_attribute(charger, "online", said)
        devices.set_attribute(battery, "status", STATUS[said])
        devices.uevent(charger, "change")
        devices.uevent(battery, "change")
sys.exit(upower.returncode)
