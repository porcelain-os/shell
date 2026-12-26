#!/bin/bash
# The published Porcelain OS with a package of this shell, on a disk, and a newer version of it
# in a registry on this computer for `update` (10.0.2.2:5000 from inside the virtual machine).
#   sudo make-disks.sh porcelain-shell.rpm disk.raw
set -euo pipefail
rpm=$(realpath "$1")
disk=$(realpath -m "$2")
base=ghcr.io/porcelain-os/porcelain-os:latest
work=$(mktemp -d)
cp "$rpm" "$work/shell.rpm"
cat > "$work/registry.conf" <<'CONF'
[[registry]]
location = "10.0.2.2:5000"
insecure = true
[[registry]]
location = "localhost:5000"
insecure = true
CONF
cp "$work/registry.conf" /etc/containers/registries.conf.d/commands-test.conf

podman run -d --name registry --net=host docker.io/library/registry:2 > /dev/null
# git comes with the image from the version that has the commands. The other two are for a battery
# that isn't there (power.py).
# An image from before 0.17 still has the old text editor, which would open the text files.
cat > "$work/Containerfile" <<CONF
FROM $base
COPY registry.conf /etc/containers/registries.conf.d/commands-test.conf
COPY shell.rpm /tmp/shell.rpm
RUN dnf5 -y install --setopt=install_weak_deps=False git-core umockdev python3-gobject-base /tmp/shell.rpm \\
  && { ! rpm -q gnome-text-editor || dnf5 -y remove gnome-text-editor; } && dnf5 clean all && rm /tmp/shell.rpm
CONF
podman build -t localhost:5000/porcelain:old "$work"
cat > "$work/Containerfile" <<'CONF'
FROM localhost:5000/porcelain:old
RUN sed -i 's/^IMAGE_VERSION=.*/IMAGE_VERSION="99.1"/' /usr/lib/os-release && echo 99.1 > /usr/share/porcelain/version \
  && sed -i -e '1s/.*/Porcelain OS 99.1/' -e 's/^Built:.*/Built: 2099-01-01T00:00Z/' /usr/share/porcelain/release \
  && head -c 60000000 /dev/urandom > /usr/share/porcelain/new
CONF
podman push -q localhost:5000/porcelain:old
podman build -t localhost:5000/porcelain:latest "$work"
podman push -q localhost:5000/porcelain:latest

rm -f "$disk"
truncate -s 20G "$disk"
podman run --rm --privileged --pid=host --net=host --security-opt label=type:unconfined_t \
  -v /dev:/dev -v /var/lib/containers:/var/lib/containers -v "$(dirname "$disk"):/disk" \
  localhost:5000/porcelain:old \
  bootc install to-disk --generic-image --via-loopback --skip-fetch-check \
  --source-imgref docker://localhost:5000/porcelain:old --target-imgref 10.0.2.2:5000/porcelain:latest \
  --karg console=tty0 --karg console=ttyS0 "/disk/$(basename "$disk")"
