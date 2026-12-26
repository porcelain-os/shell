#!/bin/bash
# Downloads the newest video decoder of our series from Flathub, for the tests.
#   porcelain/get-video-decoder.sh folder
# Needs flatpak. Never put it into anything that is published.
set -euo pipefail
name=runtime/org.freedesktop.Platform.codecs-extra/$(uname -m)/25.08-extra
FLATPAK_USER_DIR=$(mktemp -d)
export FLATPAK_USER_DIR
trap 'rm -rf "$FLATPAK_USER_DIR"' EXIT
again() { for wait in 5 20 60 0; do "$@" && return; sleep "$wait"; done; return 1; }
again flatpak --user remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
again flatpak --user install --noninteractive --no-related --no-deps flathub "$name"
mkdir -p "$1"
cp -a "$FLATPAK_USER_DIR/$name/active/files/lib/." "$1/"
find "$1" -name 'libavcodec.so.*' | grep -q . || { echo "there is no FFmpeg in $name"; exit 1; }
