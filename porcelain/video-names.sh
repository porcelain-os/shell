#!/bin/bash
# Which libraries FFmpeg from Flathub wants that a video doesn't need, and what it asks them for: the lists
# of crates/porcelain-video-nothing. Only needed for another series of FFmpeg, whose version numbers
# (and src/ff.rs of porcelain-video, from its headers) are others, too.
#   porcelain/video-names.sh folder... (one for each kind of processor)
# Writes libraries.txt, and prints the names for src/lib.rs. Needs readelf and nm, and the real libraries.
set -euo pipefail
names=$(realpath "$(dirname "$0")/../crates/porcelain-video-nothing/libraries.txt")
real=(libc.so.6 libm.so.6 libmvec.so.1 libgcc_s.so.1 libstdc++.so.6 libz.so.1 libbz2.so.1 liblzma.so.5
  libdav1d.so.7 ld-linux-aarch64.so.1 ld-linux-x86-64.so.2)
parts=(libavformat libavcodec libswscale libswresample libavutil)
own=() all=()
for folder in "$@"; do
  for part in "${parts[@]}"; do own+=("$(ls "$folder/$part".so.* | head -1)"); done
  all+=("$folder"/*.so*)
done
bare() { awk '{ print $NF }' | sed 's/@.*//' | sort -u; }

readelf -dW "${own[@]}" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | sort -u |
  grep -vxF -f <(printf '%s\n' "${real[@]}"; basename -a "${all[@]}") > "$names"

there=()
for file in "${real[@]/#//usr/lib64/}" "${real[@]/#//usr/lib/}"; do [ ! -e "$file" ] || there+=("$file"); done
comm -23 <(nm -D --undefined-only "${own[@]}" | awk 'NF > 1 && $(NF - 1) != "w"' | bare) \
  <(nm -D --defined-only "${all[@]}" "${there[@]}" | awk 'NF > 1' | bare)
