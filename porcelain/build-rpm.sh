#!/bin/bash
# Build glue: pack the committed source and its vendored crates, then build
# the RPM. Run inside a Fedora container (see .github/workflows/rpm.yml).
# Usage: porcelain/build-rpm.sh [release]   (release defaults to 0.dev)
set -euo pipefail

cd "$(dirname "$0")/.."
release="${1:-0.dev}"
spec=porcelain/porcelain-shell.spec
version=$(rpmspec -q --srpm --qf '%{version}' "$spec")
commit=$(git rev-parse --short=12 HEAD)
top="$PWD/porcelain/rpmbuild"

rm -rf "$top" vendor
mkdir -p "$top/SOURCES"
git archive --format=tar.gz --prefix="porcelain-shell-$version/" \
  -o "$top/SOURCES/porcelain-shell-$version.tar.gz" HEAD
cargo vendor --locked --versioned-dirs vendor > "$top/SOURCES/vendor.toml"
tar -Jcf "$top/SOURCES/porcelain-shell-$version-vendor.tar.xz" vendor
rm -rf vendor

rpmbuild -bb \
  --define "_topdir $top" \
  --define "porcelain_release $release" \
  --define "commit $commit" \
  "$spec"

find "$top/RPMS" -name '*.rpm' -print
