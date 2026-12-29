#!/bin/bash
# The boot menu is hidden on a system whose /boot is a disk of its own, mounted read-only as the
# installer does it: test-splash.sh PROGRAM. Needs root; it mounts in a room of its own.
set -euo pipefail
program=$(realpath "$1")
export program
unshare --mount --propagation private bash -euc '
  mount -t tmpfs none /boot
  mkdir /boot/grub2
  touch /boot/grub2/grub.cfg
  # Named in full, or the options of /boot in fstab would be mixed in.
  mount -t tmpfs -o remount,ro none /boot
  if touch /boot/x 2>/dev/null; then echo "/boot is not read-only" >&2; exit 1; fi
  "$program" --hide-menu
  grep -q "^# Porcelain OS" /boot/grub2/custom.cfg
'
echo "the boot menu is hidden, with /boot read-only"
