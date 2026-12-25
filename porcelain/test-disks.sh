#!/bin/bash
# Formats and partitions made-up disks with the real UDisks2 (crates/porcelain-disks/tests).
#   test-disks.sh path/to/the/test [names of tests]
# In a container that can only open loop devices, so that nothing in here can reach a real disk:
#   docker run --cap-add ALL --security-opt seccomp=unconfined --security-opt apparmor=unconfined \
#     --device-cgroup-rule 'b 7:* rmw' --device-cgroup-rule 'b 259:* rmw' ...
# On a computer that is thrown away afterwards, THROWAWAY=1 leaves out that check.
# Needs udisks2, udev, dbus-daemon, python3 and the tools for all formats. Never with --privileged.
set -euo pipefail
test=$(realpath "$1"); shift
dir=$(mktemp -d)

# Whoever changes the lines above finds out here: a disk of this computer has to be out of reach.
while read -r major minor _ name; do
  [ "${THROWAWAY:-}" != 1 ] || break
  case "$major:$name" in :*|major:*|7:*|259:loop*) continue ;; esac
  mknod "$dir/real" b "$major" "$minor"
  if head -c 1 "$dir/real" > /dev/null 2>&1; then
    echo "$name can be opened from here: not without the rules at the top of this file"
    exit 1
  fi
  rm "$dir/real"
done < /proc/partitions

mount -o remount,rw /sys
mkdir -p /run/dbus /run/udev /run/media /etc/udev/rules.d "$dir/images"
# The kernel's own list of devices, for partitions that appear in a moment.
mkdir -p "$dir/kernel"
mount -t devtmpfs none "$dir/kernel"
# udev doesn't follow links, so a partition gets a node of its own as soon as udev hears of it.
cat > /usr/local/bin/disk-node <<N
#!/bin/bash
if [ "\$1" = remove ]; then ln -sfn "$dir/kernel/\$2" "/dev/\$2"; exit; fi
mknod "/dev/.\$2.\$\$" b "\$3" "\$4" && mv -T "/dev/.\$2.\$\$" "/dev/\$2"
N
chmod +x /usr/local/bin/disk-node
for n in $(seq 0 60); do
  [ -e "/dev/loop$n" ] || mknod "/dev/loop$n" b 7 "$n"
  for part in 1 2 3 4 5; do ln -sfn "$dir/kernel/loop${n}p$part" "/dev/loop${n}p$part"; done
done
# To UDisks2 they look like sticks.
cat > /etc/udev/rules.d/00-test-disks.rules <<'R'
SUBSYSTEM=="block", KERNEL=="loop*", ENV{DEVTYPE}=="partition", PROGRAM="/usr/local/bin/disk-node $env{ACTION} %k %M %m"
SUBSYSTEM=="block", KERNEL=="loop*", ACTION!="remove", ENV{UDISKS_SYSTEM}="0", ENV{UDISKS_AUTO}="1"
R

ours() { losetup -nO NAME,BACK-FILE -a | grep " $dir/" | cut -d' ' -f1; }
clean() {
  for loop in $(ours); do
    grep "^$loop" /proc/mounts | cut -d' ' -f1 | sort -u | xargs -r umount -Al || true
    losetup -d "$loop" || true
  done
  jobs -p | xargs -r kill 2>/dev/null || true
  umount -l "$dir/kernel" || true
}
trap clean EXIT

dbus-daemon --system --fork
/usr/lib/systemd/systemd-udevd > "$dir/udev.log" 2>&1 &
/usr/libexec/udisks2/udisksd > "$dir/udisks.log" 2>&1 &
# Some kernels don't tell containers about loop devices, so this does.
python3 - <<'P' &
import glob, os, time
seen = {}
def tell(name, what):
    try: open(f"/sys/class/block/{name}/uevent", "w").write(what)
    except OSError: pass
while True:
    now = {}
    for path in glob.glob("/sys/class/block/loop*"):
        name = os.path.basename(path)
        part = "p" in name[4:]
        try:
            read = lambda what: open(f"{path}/{what}").read().strip()
            if read("size") == "0" and name not in seen: continue
            now[name] = [read("dev"), read("size"), read("start" if part else "diskseq")]
        except OSError: continue
    for name in now:
        if seen.get(name) != now[name]:
            tell(name, "add" if "p" in name[4:] and name not in seen else "change")
    for name in seen.keys() - now.keys():
        tell("loop" + name[4:].split("p")[0], "change")
    seen = now
    time.sleep(0.02)
P
for _ in $(seq 100); do
  busctl --system status org.freedesktop.UDisks2 > /dev/null 2>&1 && break
  sleep 0.1
done
sleep 1

export DISKS_TEST_IMAGES=$dir/images
if ! "$test" --ignored --nocapture --test-threads "${THREADS:-3}" --skip breaks_off_here "$@"; then
  tail -n 20 "$dir/udisks.log"
  exit 1
fi
