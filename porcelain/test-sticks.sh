#!/bin/bash
# Plugs pretended USB sticks into the kernel (fake-stick.py) and checks with the real UDisks2 that
# they open by themselves, are let go, and that the ones that can't be opened say why.
#   test-sticks.sh path/to/sticks        (cargo build -p porcelain-disks --example sticks)
# Needs root, the kernel's vhci_hcd, udisks2, udev and python3. Without systemd, as in a
# container, it starts the services itself.
#
# Only on a computer that is thrown away afterwards, like GitHub's: pulling out a pretended stick
# can crash the whole kernel (6.10 on arm64 did, in vhci_urb_dequeue), and a container shares its
# kernel with everything else that runs there. THROWAWAY=1 says that it is one.
set -euo pipefail
[ "${THROWAWAY:-}" = 1 ] || { echo "Only on a throwaway computer, with THROWAWAY=1"; exit 1; }
here=$(dirname "$(realpath "$0")")
sticks=$(realpath "$1")
dir=$(mktemp -d)
trap 'jobs -p | xargs -r kill 2>/dev/null; wait 2>/dev/null; umount -l "$dir/look" 2>/dev/null || true' EXIT

modprobe vhci_hcd 2>/dev/null || true
[ -e /sys/devices/platform/vhci_hcd.0 ] || { echo "Linux $(uname -r) has no vhci_hcd"; exit 1; }
if [ ! -d /run/systemd/system ]; then
  mkdir -p /run/dbus /run/udev /run/media
  for number in 0 1 2 3 4 5 6 7; do
    disk=/dev/sd$(printf "\\x$((61 + number))")
    for part in 0 1 2 3; do
      name=$disk; [ $part = 0 ] || name=$disk$part
      [ -e "$name" ] || mknod "$name" b 8 $((number * 16 + part))
    done
  done
  [ -S /run/dbus/system_bus_socket ] || dbus-daemon --system --fork
  /usr/lib/systemd/systemd-udevd --daemon 2>/dev/null
  /usr/libexec/udisks2/udisksd > "$dir/udisks.log" 2>&1 &
fi

fail() {
  echo "FAILED: $1"
  "$sticks" list || true
  tail -n 15 "$dir"/*.log
  exit 1
}
ok() { echo "$1: ok"; }
wait_for() { # what, command...
  for _ in $(seq 100); do "${@:2}" > /dev/null 2>&1 && return; sleep 0.1; done
  fail "$1, not after 10 s"
}
listed() { "$sticks" list | grep -qE "$1"; }
unlisted() { ! listed "$1"; }
open_at() { "$sticks" list | sed -n "s/.*\"$1\" .* Open(\"\(.*\)\").*/\1/p" | head -1; }
is_open() { [ -n "$(open_at "$1")" ]; }
device() { "$sticks" list | grep -E "$1" | cut -d' ' -f1 | head -1; }
plug() { # name, image, options...
  python3 "$here/fake-stick.py" "$dir/$2" --name "$1" "${@:3}" &
  stick=$!
}
pull() { kill "$1"; wait "$1" 2>/dev/null || true; }
image() { # file, MB, command to make it...
  truncate -s "${2}M" "$dir/$1"
  "${@:3}" "$dir/$1" > /dev/null 2>&1
}
wait_for "UDisks2 answers" "$sticks" list
fat() { mkfs.vfat -n "$1" "$2"; }

# ---- It is in before anyone logged in, and opens by itself

image a.img 100 fat HOLIDAY
plug "One" a.img; one=$stick
wait_for "a stick is seen" listed 'HOLIDAY.*Closed'
"$sticks" open > "$dir/open.log" 2>&1 & opener=$!
wait_for "one that was in before opens" is_open HOLIDAY
ok "one that was in before opens"

image b.img 100 fat HOLIDAY
plug "Two" b.img; two=$stick
two_open() { [ "$("$sticks" list | grep -c 'HOLIDAY.*Open')" = 2 ]; }
wait_for "a second one with the same name" two_open
[ "$("$sticks" list | grep -o 'Open(.*' | sort -u | wc -l)" = 2 ] || fail "both have the same place"
ok "two with the same name have two places"

# ---- Letting go

at=$(open_at HOLIDAY)
which=$(device 'HOLIDAY.*Open')
head -c 20M /dev/urandom > "$dir/data"
cp "$dir/data" "$at/data"
said=$("$sticks" eject "$which")
[ "$said" = "safe to take out" ] || fail "eject said $said"
wait_for "an ejected one is gone" unlisted "^$which "
mkdir -p "$dir/look"
# Whichever of the two it was, all is on it before it is pulled out.
found=0
for file in a.img b.img; do
  mount -o loop,ro "$dir/$file" "$dir/look"
  cmp -s "$dir/data" "$dir/look/data" && found=1
  umount "$dir/look"
done
[ $found = 1 ] || fail "not all was written"
ok "after ejecting, all is on it"
is_open HOLIDAY || fail "the other one was let go, too"
ok "the other one stays"

at=$(open_at HOLIDAY)
which=$(device 'HOLIDAY.*Open')
tail -f /dev/null 9> "$at/open.txt" & user=$!
said=$("$sticks" eject "$which" || true)
[ "$said" = 'InUse(["tail"])' ] || fail "eject of one in use said $said"
is_open HOLIDAY || fail "one in use was let go"
kill $user; wait $user 2>/dev/null || true
ok "one in use stays, and it is said who uses it"
"$sticks" eject "$which" > /dev/null || fail "it can't be let go after that"
pull $one; pull $two

# ---- Pulled out, and back in

plug "One" a.img; one=$stick
wait_for "it opens" is_open HOLIDAY
at=$(open_at HOLIDAY)
echo late > "$at/late.txt" || true
pull $one
wait_for "a pulled out one is gone" unlisted HOLIDAY
gone() { ! grep -q " $at " /proc/mounts && [ ! -e "$at" ]; }
wait_for "its folder is gone" gone
ok "pulled out: it is gone, and its folder"
plug "One" a.img; one=$stick
wait_for "it opens again" is_open HOLIDAY
ok "back in: it opens again"
pull $one
wait_for "it is gone" unlisted HOLIDAY

# ---- A slow one: ejecting waits until all is there

image slow.img 100 mkfs.ntfs -qFL SLOW
plug "Slow" slow.img --slow; one=$stick
wait_for "a slow one opens" is_open SLOW
cp "$dir/data" "$(open_at SLOW)/data"
start=$(date +%s)
"$sticks" eject "$(device SLOW)" > /dev/null || fail "a slow one can't be let go"
took=$(($(date +%s) - start))
mount -o loop,ro "$dir/slow.img" "$dir/look"
cmp "$dir/data" "$dir/look/data" || fail "not all is on the slow one"
umount "$dir/look"
ok "a slow one: all is on it, after $took s"
pull $one

# ---- With several parts

image parts.img 200 true
sfdisk -q "$dir/parts.img" <<< $'label: gpt\nsize=80M\nsize=80M\n'
loop=$(losetup -f --show -o $((1 << 20)) --sizelimit $((80 << 20)) "$dir/parts.img"); mkfs.vfat -n FIRST "$loop" > /dev/null; losetup -d "$loop"
loop=$(losetup -f --show -o $((81 << 20)) --sizelimit $((80 << 20)) "$dir/parts.img"); mkfs.ext4 -qL SECOND "$loop"; losetup -d "$loop"
plug "Parts" parts.img; one=$stick
wait_for "the first part opens" is_open FIRST
# ext4's makers don't want theirs opened before someone asks, which older ones didn't say yet.
wait_for "the second part is seen" listed SECOND
sleep 1
is_open SECOND || "$sticks" mount "$(device SECOND)" > /dev/null || fail "the second part doesn't open"
is_open SECOND || fail "the second part isn't open"
[ "$("$sticks" list | wc -l)" = 2 ] || fail "there should be two, not the disk around them"
ok "several parts: each opens, ext4 when it is asked for"
"$sticks" eject "$(device FIRST)" > /dev/null || fail "it can't be let go"
wait_for "both are gone" unlisted 'FIRST|SECOND'
ok "ejecting one lets go of the whole stick"
pull $one

# ---- For reading only

plug "Locked" a.img --read-only; one=$stick
wait_for "a write-protected one opens" is_open HOLIDAY
listed 'read-only' || fail "it doesn't say that it is read-only"
! touch "$(open_at HOLIDAY)/x" 2>/dev/null || fail "it can be written to"
ok "a write-protected one opens for reading"
"$sticks" eject "$(device HOLIDAY)" > /dev/null || fail "it can't be let go"
pull $one

# ---- From Windows, which didn't let go of it

image ntfs.img 100 mkfs.ntfs -qFL WINDOWS
plug "Windows" ntfs.img; one=$stick
wait_for "one from Windows opens" is_open WINDOWS
grep -q "$(open_at WINDOWS) ntfs3 rw" /proc/mounts || fail "not with ntfs3: $(grep "$(open_at WINDOWS)" /proc/mounts)"
echo hi > "$(open_at WINDOWS)/hi.txt"; sync -f "$(open_at WINDOWS)"
ok "one from Windows opens with our driver"
pull $one
wait_for "it is gone" unlisted WINDOWS
plug "Windows" ntfs.img; one=$stick
wait_for "it opens after it was pulled out" is_open WINDOWS
ok "pulled out, it still opens: $(grep "$(open_at WINDOWS)" /proc/mounts | grep -oE 'ntfs3 r[ow]')"
pull $one
wait_for "it is gone" unlisted WINDOWS

# ---- A card in a reader

plug "USB SD Reader" a.img; one=$stick
wait_for "a card opens" is_open HOLIDAY
which=$(device HOLIDAY)
echo 500 > "/sys/block/${which#/dev/}/events_poll_msecs"
"$sticks" eject "$which" > /dev/null || fail "a card can't be let go"
wait_for "the card is gone" unlisted HOLIDAY
[ -e "/sys/block/${which#/dev/}" ] || fail "the reader was turned off"
ok "a card is let go, and the reader stays on"
kill -USR1 $one
wait_for "a card that is put in opens" is_open HOLIDAY
ok "the next card opens"
kill -USR1 $one
wait_for "a card that is taken out is gone" unlisted HOLIDAY
ok "a card that is just taken out is gone"
pull $one

# ---- A hard disk, and a stick that doesn't listen

plug "Hard Disk" a.img --fixed; one=$stick
wait_for "a hard disk opens" is_open HOLIDAY
which=$(device HOLIDAY)
"$sticks" eject "$which" > /dev/null || fail "a hard disk can't be let go"
off() { [ ! -e "/sys/block/${which#/dev/}" ]; }
wait_for "a hard disk is turned off" off
ok "a hard disk is turned off"
pull $one
wait_for "it is gone" unlisted HOLIDAY

plug "Stubborn" a.img --stays; one=$stick
wait_for "it opens" is_open HOLIDAY
"$sticks" eject "$(device HOLIDAY)" > /dev/null || fail "it can't be let go"
sleep 3
! is_open HOLIDAY || fail "one that was let go opened by itself"
ok "one that doesn't listen stays closed"
pull $one
wait_for "it is gone" unlisted HOLIDAY

# ---- Formatting

plug "Format" a.img; one=$stick
wait_for "it opens" is_open HOLIDAY
which=$(device HOLIDAY)
said=$("$sticks" format "${which%1}" "Photos" || true)
[ "$said" = formatted ] || fail "formatting said $said"
wait_for "a formatted one opens" is_open Photos
listed 'Photos.*exfat' || fail "it isn't exFAT"
echo new > "$(open_at Photos)/new.txt" || fail "it isn't the user's"
ok "a formatted one opens by itself"

# The system runs from it, though it is a stick: it is open as part of the system.
mount "$(device Photos)" "$dir/look"
said=$("$sticks" format "${which%1}" "NO" || true)
umount "$dir/look"
[ "$said" = NotAllowed ] || fail "one of the system said $said"
ok "one that the system runs from can't be formatted"

# Another one is in its place when the answer comes.
image other.img 100 fat OTHER
before=$(sha256sum < "$dir/other.img")
mkfifo "$dir/answer"
"$sticks" format-later "${which%1}" "NO" < "$dir/answer" > "$dir/later" 2>> "$dir/later.log" & later=$!
exec 8> "$dir/answer"
wait_for "it is asked" grep -q asked "$dir/later"
pull $one
wait_for "it is gone" unlisted Photos
plug "Format" other.img --read-only; one=$stick
wait_for "the other one is seen" listed OTHER
[ "$(device OTHER)" = "$which" ] || echo "(it got another name, $(device OTHER))"
echo yes >&8; exec 8>&-
wait $later || true
grep -qx Gone "$dir/later" || fail "for another stick it said $(cat "$dir/later")"
pull $one
wait_for "it is gone" unlisted OTHER
[ "$(sha256sum < "$dir/other.img")" = "$before" ] || fail "the other one was touched"
ok "another one in its place is left alone"

plug "Pulled" a.img --slow; one=$stick
wait_for "it opens" is_open Photos
which=$(device Photos)
"$sticks" overwrite "${which%1}" "NO" > "$dir/pulled" 2>> "$dir/pulled.log" & later=$!
sleep 5
kill -0 $later || fail "overwriting ended too soon: $(cat "$dir/pulled")"
pull $one
for _ in $(seq 300); do kill -0 $later 2>/dev/null || break; sleep 0.1; done
! kill -0 $later 2>/dev/null || fail "pulled out, and it still waits after 30 s"
wait $later || true
grep -qx Gone "$dir/pulled" || fail "pulled out while it was overwritten: $(cat "$dir/pulled")"
ok "pulled out in the middle: it says that it is gone"
plug "Pulled" a.img; one=$stick
pulled() { for one in /sys/block/sd*; do grep -q Pulled "$one/device/model" 2>/dev/null && echo "/dev/${one##*/}"; done; }
half() { "$sticks" format "$(pulled)" HOLIDAY; }
wait_for "one that was pulled out can be formatted" half
wait_for "it opens" is_open HOLIDAY
ok "after that it can be formatted again"
pull $one
wait_for "it is gone" unlisted HOLIDAY

# ---- Those that can't be opened

image empty.img 50 true
plug "Empty" empty.img; one=$stick
wait_for "an empty one is seen" listed 'Unknown'
ok "an empty one is there, unknown"
pull $one
wait_for "it is gone" unlisted Unknown

image secret.img 50 true
{ printf 'LUKS\xba\xbe\x00\x01'; head -c 160 /dev/zero; printf '11111111-2222-3333-4444-555555555555'; } |
  dd of="$dir/secret.img" conv=notrunc status=none
plug "Secret" secret.img; one=$stick
wait_for "one with a password is seen" listed 'Locked'
ok "one with a password is there, locked"
pull $one
wait_for "it is gone" unlisted Locked

image broken.img 50 mkfs.ext4 -qL BROKEN
# What says where everything is.
dd if=/dev/urandom of="$dir/broken.img" bs=1k seek=2 count=60 conv=notrunc status=none
plug "Broken" broken.img; one=$stick
wait_for "a damaged one is seen" listed 'BROKEN.*Closed'
said=$("$sticks" mount "$(device BROKEN)" || true)
[ "$said" = Damaged ] || fail "a damaged one said $said"
ok "a damaged one is there, and says so"
pull $one

kill -0 $opener || fail "what opens them has stopped"
threads=$(ls "/proc/$opener/task" | wc -l)
[ "$threads" = 2 ] || fail "$threads threads are left"
woken() { cat /proc/$opener/task/*/status | awk '/ctxt/ {n += $2} END {print n}'; }
wait_for "it is gone" unlisted BROKEN
sleep 2; before=$(woken); sleep 5
[ "$(woken)" = "$before" ] || fail "it wakes up at rest"
ok "at rest it sleeps"
