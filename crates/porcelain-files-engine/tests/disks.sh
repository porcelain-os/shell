#!/bin/bash
# Tries the engine on every kind of disk people have, on full ones, and on one that breaks off.
#
#   disks.sh [kind...]    kinds: ext4 xfs btrfs vfat exfat ntfs3
#
# Needs root, loop devices and device-mapper, so run it in a container:
#   docker run --privileged --shm-size=2g ... crates/porcelain-files-engine/tests/disks.sh
# The usual tests run as the user in $FILES_TEST_USER (nobody, unless set).
set -euo pipefail

root=/tmp/porcelain-disks
# All containers on a computer share these names.
me=$$-$RANDOM
user=${FILES_TEST_USER:-nobody}
uid=$(id -u "$user") gid=$(id -g "$user")
kinds=("$@")
[ $# -gt 0 ] || kinds=(ext4 xfs btrfs vfat exfat ntfs3)

# Lets go of all of it, also when stopped halfway: disks that stay would fill the memory.
clean() {
  trap - EXIT
  pkill -P $$ || true
  mount | grep -o "$root/[^ ]*" | sort -r | xargs -r -n1 umount -l || true
  dmsetup ls | grep -o "^porcelain-[a-z0-9]*-$me" | xargs -r -n1 dmsetup --noudevsync remove -f || true
  losetup -nO NAME,BACK-FILE | grep -E "/(breaks|disk|small)\.img" | cut -d' ' -f1 |
    xargs -r -n1 losetup -d || true
  umount -l "$root" || true
}
trap 'clean 2>/dev/null' EXIT
trap 'exit 130' INT TERM

format() { # kind disk
  local how said
  case $1 in
    ext4) how=(mkfs.ext4 -qF) ;;
    xfs) how=(mkfs.xfs -qf) ;;
    btrfs) how=(mkfs.btrfs -qf) ;;
    vfat) how=(mkfs.vfat -I -F 32 ${sectors_each:+-s $sectors_each}) ;;
    exfat) how=(mkfs.exfat) ;;
    # Without Q it writes all of the disk, and all of these are in memory.
    ntfs3) how=(mkfs.ntfs -qQF) ;;
  esac
  said=$("${how[@]}" "$2" 2>&1) || { echo "${how[*]} failed: $said"; return 1; }
}

make() { # kind size-in-MB file
  truncate -s "${2}M" "$3"
  format "$1" "$3"
}

options() { # as desktops mount them; sticks have no owners, so the one who mounts them owns all
  case $1 in
    vfat) echo "uid=$uid,gid=$gid,utf8=1,shortname=mixed" ;;
    exfat) echo "uid=$uid,gid=$gid" ;;
    ntfs3) echo "uid=$uid,gid=$gid,force" ;;
    *) echo defaults ;;
  esac
}

# Desktops also mount FAT with this. Linux then waits 0.1 s after every file it wrote, which would
# take minutes in the random tests, so only the disks that break off have it.
flush() { [ "$1" != vfat ] || echo ,flush; }

# One that waits forever is cut off while there is still time to say which.
as_user() {
  timeout 600 setpriv --reuid "$uid" --regid "$gid" --clear-groups -- "$@" || {
    local why=$?
    [ $why != 124 ] || echo "panicked at the time limit: 10 minutes for $*"
    return $why
  }
}

# Where cargo put the tests.
binary() {
  cargo test ${CARGO_ARGS:-} -p porcelain-files-engine --no-run --message-format=json 2>/dev/null |
    sed -n 's/.*"name":"'"$1"'".*"executable":"\([^"]*\)".*/\1/p' | tail -1
}

# Something may still be on its way out, or a test on another disk is looking at all trashes.
unmount() {
  # With what a failed test left open in it.
  for _ in $(seq 50); do umount -R "$1" 2>/dev/null && return; sleep 0.1; done
  umount -R "$1"
}

# `discard` gives the memory of deleted files back: all kinds at once take a lot of it.
usual() { # kind name tests
  local at=$root/$1/$2
  mkdir -p "$at"/{disk,home}
  chown "$uid:$gid" "$at/home"
  make "$1" 400 "$at/disk.img"
  mount -t "$1" -o "loop,discard,$(options "$1")" "$at/disk.img" "$at/disk"
  chown "$uid:$gid" "$at/disk" 2>/dev/null || true
  FILES_TEST_DISK=$at/disk FILES_TEST_HOME=$at/home FILES_TEST_ROUNDS=30 FILES_TEST_KILLS=12 \
    HOME=$at/home as_user "$3" >>"$root/$1/log" 2>&1
  unmount "$at/disk"
  rm "$at/disk.img"
}

one_kind() { # kind
  local kind=$1 at=$root/$1
  mkdir -p "$at"/{disk,small,home}
  chown "$uid:$gid" "$at/home"

  # All at once, each with a disk and a home of its own.
  usual "$kind" copy_move "$copy_move" &
  local first=$!
  # The second looks for what was cut off on all disks, so it is alone with its kind of work.
  (
    usual "$kind" trash_undo "$trash_undo"
    exec 9>"$root/deleting"
    flock 9
    usual "$kind" delete "$delete"
  ) &
  local second=$!
  (
    usual "$kind" follow "$follow"
    usual "$kind" about "$about"
  ) &
  local third=$!
  usual "$kind" open_files "$open_files" &
  local fourth=$!

  # As small as that kind can be.
  local size=40
  case $kind in xfs) size=300 ;; btrfs) size=110 ;; esac
  if [ "$size" = 40 ]; then
    # FAT looks through all of a folder for every new file. With 4 KB for each, as sticks have it,
    # the disk is full after 10,000 of them and not 80,000: seconds, not 14 minutes.
    sectors_each=8 make "$kind" $size "$at/small.img"
    mount -t "$kind" -o "loop,discard,$(options "$kind")" "$at/small.img" "$at/small"
    chown "$uid:$gid" "$at/small" 2>/dev/null || true
    FILES_TEST_DISK=$at/small FILES_TEST_HOME=$at/home HOME=$at/home \
      as_user "$bad_disks" --exact a_full_disk --ignored >>"$at/log" 2>&1
    if [ "$kind" = ext4 ]; then
      FILES_TEST_DISK=/dev/shm FILES_TEST_HOME=$at/small HOME=$at/small \
        as_user "$bad_disks" --exact the_systems_disk_keeps_some_room --ignored >>"$at/log" 2>&1
    fi
    unmount "$at/small"
  fi

  # A disk with a switch.
  local name=porcelain-$kind-$me loop sectors
  make "$kind" 400 "$at/breaks.img"
  loop=$(losetup -f --show "$at/breaks.img")
  sectors=$(blockdev --getsz "$loop")
  cat >"$at/switch.sh" <<END
set -e
$(declare -f format unmount)
table() {
  dmsetup --noudevsync suspend --noflush --nolockfs $name
  dmsetup --noudevsync load $name --table "\$1"
  dmsetup --noudevsync resume $name
}
case \$1 in
  break) table "0 $sectors error" ;;
  leave) unmount "$at/disk" ;;
  inside) mount -t tmpfs none "\$2" ;;
  bind) mount --bind "\$2" "\$3" ;;
  outside) umount "\$2" ;;
  subvolume) btrfs subvolume create "\$2" >/dev/null ;;
  forget) sync; mount -o remount "$at/disk" ;;
  back) mount -t $kind -o "$(options "$kind")" /dev/mapper/$name "$at/disk" ;;
  fresh)
    unmount "$at/disk"
    # Linux keeps the last write error of a disk for the next one who asks, which would be the
    # formatting: it would fail over the break of the round before.
    sync /dev/mapper/$name 2>/dev/null || true
    format $kind /dev/mapper/$name
    mount -t $kind -o "$(options "$kind")$(flush "$kind")" /dev/mapper/$name "$at/disk"
    ;;
  mend)
    table "0 $sectors linear $loop 0"
    unmount "$at/disk"
    mount -t $kind -o "$(options "$kind")$(flush "$kind")" /dev/mapper/$name "$at/disk"
    ;;
esac
END
  dmsetup --noudevsync create "$name" --table "0 $sectors linear $loop 0"
  dmsetup --noudevsync mknodes "$name"
  mount -t "$kind" -o "$(options "$kind")$(flush "$kind")" "/dev/mapper/$name" "$at/disk"
  for one in a_followed_disk_is_taken_out another_case_is_no_second_file another_disk_inside \
    a_disk_that_opens_meanwhile     a_disk_that_breaks_off \
    an_original_on_a_disk_that_breaks_off; do
    FILES_TEST_DISK=$at/disk FILES_TEST_HOME=$at/home FILES_TEST_SCRIPT=$at/switch.sh HOME=$at/home \
      FILES_TEST_KIND=$kind timeout 100 "$bad_disks" --exact $one --ignored --show-output \
      >>"$at/log" 2>&1
  done
  unmount "$at/disk"
  dmsetup --noudevsync remove "$name"
  losetup -d "$loop"
  wait $first
  wait $second
  wait $third
  wait $fourth
}

copy_move=$(binary copy_move) trash_undo=$(binary trash_undo) follow=$(binary follow) open_files=$(binary open_files)
delete=$(binary delete) about=$(binary about)
bad_disks=$(binary bad_disks)
for test in "$copy_move" "$trash_undo" "$follow" "$open_files" "$delete" "$about" "$bad_disks"; do
  [ -x "$test" ] || { echo "The tests can't be built: cargo test -p porcelain-files-engine --no-run"; exit 1; }
done
mkdir -p "$root"
mountpoint -q "$root" || mount -t tmpfs tmpfs "$root"
chmod 755 "$root"

# No kind is left out: one that this kernel doesn't know is a failure.
missing=0
for kind in "${kinds[@]}"; do
  try=$root/try/$kind
  mkdir -p "$try/disk"
  # `mount` may take another driver for a kind it doesn't know, such as the old one for NTFS.
  if why=$({ make "$kind" 300 "$try/small.img" &&
    mount -t "$kind" -o "loop,$(options "$kind")" "$try/small.img" "$try/disk" &&
    is=$(findmnt -nro FSTYPE "$try/disk") && { [ "$is" = "$kind" ] || { echo "it became $is"; false; }; }; } 2>&1); then
    unmount "$try/disk"
    rm "$try/small.img"
  else
    missing=1
    echo "$kind: can't be made or mounted with Linux $(uname -r): $why"
  fi
done
if ! why=$(dmsetup version 2>&1); then
  missing=1
  echo "No disk can break off, because device-mapper is missing: $why"
fi
[ "$missing" = 0 ] || exit 1

declare -A running
for kind in "${kinds[@]}"; do
  (set -e; one_kind "$kind") &
  running[$kind]=$!
done
failed=0
for kind in "${kinds[@]}"; do
  if wait "${running[$kind]}"; then
    echo "$kind: ok, $(grep -c '^test .* ok$' "$root/$kind/log") tests"
    # What this kind can't do is known, and said. And how often a disk opened in the middle.
    grep -E '^(KNOWN:|opened in|safe before) ' "$root/$kind/log" || true
  else
    failed=1
    echo "$kind: FAILED"
    # What failed comes first: all of it can be long.
    grep -E '^test .* FAILED$|panicked at' -A3 "$root/$kind/log" | cut -c1-500 | head -40 || true
    grep -vE '^test .* (ok|ignored)$|^test result: ok|^running|^$' "$root/$kind/log" | cut -c1-500 | head -${LOG_LINES:-30}
  fi
done
exit $failed
