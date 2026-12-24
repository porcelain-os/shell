#!/bin/bash
# Checks that the icons here are the published ones, unchanged. With names, like `feather/heart`,
# it gets those first. It downloads both releases and reads the drawings; it runs nothing in them.
set -euo pipefail
cd "$(dirname "$0")"

FEATHER=https://registry.npmjs.org/feather-icons/-/feather-icons-4.29.2.tgz
FEATHER_SHA512=0TaCFTnBTVCz6U+baY2UJNKne5ifGh7sMG4ZC2LoBWCZdIyPa+y6UiR4lEYGws1JOFWdee8KAsAIvu0VcXqiqA==
LUCIDE=https://registry.npmjs.org/lucide-static/-/lucide-static-1.96.0.tgz
LUCIDE_SHA512=xjj8LLed8VFbH0iG45D7SCUkA/kZbGWP0vCwsufIeZE2TaGMJ4b8yKMY6dguauvTaNpliK1ofjAfiIuHY0USzQ==

all=$(mktemp -d)
trap 'rm -rf "$all"' EXIT

get() { # name, address, checksum, the folder with the icons
    curl -sSfL --retry 3 -o "$all/$1.tgz" "$2"
    [ "$(openssl dgst -sha512 -binary "$all/$1.tgz" | base64 | tr -d '\n')" = "$3" ] ||
        { echo "$2 isn't the release we know"; exit 1; }
    mkdir "$all/$1"
    tar xzf "$all/$1.tgz" -C "$all/$1" --strip-components="$(tr -cd / <<< "$4/" | wc -c)" "$4"
}
get feather "$FEATHER" "$FEATHER_SHA512" package/dist/icons
get lucide "$LUCIDE" "$LUCIDE_SHA512" package/icons

for name in "$@"; do
    cp "$all/$name.svg" "$name.svg"
done

wrong=0
for icon in feather/*.svg lucide/*.svg; do
    cmp -s "$icon" "$all/$icon" || { echo "$icon isn't the published one"; wrong=1; }
done
for icon in lucide/*.svg; do
    [ ! -e "$all/feather/${icon#lucide/}" ] || { echo "Feather has its own ${icon#lucide/}"; wrong=1; }
done
[ $wrong = 0 ] && echo "$(ls feather lucide | grep -c svg) icons are as published"
exit $wrong
