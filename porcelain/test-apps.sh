#!/bin/bash
# Installs, starts, updates and uninstalls small apps, and tries what can go wrong:
#   porcelain/test-apps.sh FOLDER
# with porcelain-apps and porcelain-package-reader in FOLDER. As root, in a computer of its own (it adds
# people, and changes newuidmap and systemd-run). Both kinds at once, each for another person. It downloads both small
# systems, about 100 MB.
set -euo pipefail
here=$(dirname "$(realpath "$0")") programs=$(realpath "$1")
work=$(mktemp -d /var/tmp/test-apps.XXXX)
chmod 755 "$work"
trap 'rm -rf "$work"' EXIT
install -m755 "$programs"/porcelain-{apps,package-reader} /usr/libexec/
install -Dm755 "$here/../data/app-room/xdg-open" -t /usr/share/porcelain/app-room
install -Dm644 "$here"/../data/app-room/{porcelain-open.desktop,mimeinfo.cache} -t /usr/share/porcelain/app-room
python3 "$here/small-packages.py" "$work/small"
# Containers lose these.
setcap cap_setuid=ep /usr/bin/newuidmap
setcap cap_setgid=ep /usr/bin/newgidmap
# What systemd does with an app: a folder while it runs.
rm -f /usr/bin/systemd-run
cat > /usr/bin/systemd-run <<'E'
#!/bin/bash
for word; do
  case $word in
    --property=RuntimeDirectory=*) folder=$XDG_RUNTIME_DIR/${word#--property=RuntimeDirectory=} ;;
    --) break ;;
  esac
  shift
done
shift
mkdir -p "$folder"
"$@" > "$XDG_RUNTIME_DIR/ran" 2>&1
rmdir "$folder"
E
chmod 755 /usr/bin/systemd-run

try() {
  local who=$1 kind=$2 ending=$3 id home data bad=0
  useradd -m "$who" 2>/dev/null || true
  id=$(id -u "$who") home=/home/$who data=/home/$who/.local/share/porcelain-apps
  mkdir -p "/run/user/$id" "$home"/{Documents,.ssh}
  echo secret > "$home/.ssh/key"
  chown -R "$who": "/run/user/$id" "$home"/{Documents,.ssh}
  as() {
    setpriv --reuid "$id" --regid "$id" --init-groups env -i HOME="$home" USER="$who" LANG=cs_CZ.UTF-8 \
      PATH=/usr/bin XDG_RUNTIME_DIR="/run/user/$id" "$@"
  }
  is() {
    if [ "$2" = "$3" ]; then echo "ok    $kind: $1"; else echo "WRONG $kind: $1: '$2' instead of '$3'"; bad=1; fi
  }
  # Its input stays open: closing it cancels.
  put() { as /usr/libexec/porcelain-apps install "$1" < <(exec sleep 300) 2>> "$work/$kind.err" | tail -1; }
  systems() { find "$data/$kind" -maxdepth 1 -name '[0-9]*' 2>/dev/null | wc -l; }
  apps() { grep -o '"package": "[^"]*' "$data/apps.json" 2>/dev/null | cut -d'"' -f4 | sort | xargs; }
  cd /
  local small=$work/small
  head -c 700 "$small/slow.$ending" > "$small/cut.$ending"
  echo hello > "$small/text.$ending"
  is "for another computer" "$(put "$small/machine.$ending")" '{"failed":"machine"}'
  is "not a package" "$(put "$small/text.$ending")" '{"failed":"broken"}'
  is "only a part of one" "$(put "$small/cut.$ending")" '{"failed":"broken"}'
  is "its own driver" "$(put "$small/driver.$ending")" '{"failed":"unfit"}'
  is "nothing was made for them" "$(systems)" 0
  is "the first app" "$(put "$small/small.$ending")" '"done"'
  is "needs what doesn't exist" "$(put "$small/unfit.$ending")" '{"failed":"unfit"}'
  [ "$ending" = rpm ] || is "its script fails" "$(put "$small/fails.$ending" | cut -c1-9)" '{"failed"'
  local start=$SECONDS
  is "cancelled" "$( (sleep 5) | as /usr/libexec/porcelain-apps install "$small/slow.$ending" 2>/dev/null | tail -1)" \
    '{"failed":"cancelled"}'
  # Its script takes a minute.
  is "at once" $((SECONDS - start < 40)) 1
  is "only the good one is there" "$(apps)/$(systems)" smallapp/1
  as /usr/libexec/porcelain-apps run "$kind/smallapp" -- sh -c \
    'smallapp hi; echo x > ~/Documents/mine; cat ~/.ssh/key; touch /usr/x && echo changed; unshare --user --map-root-user echo locked in'
  is "it runs" "$(head -1 "/run/user/$id/ran")" "hello hi"
  is "it writes a document" "$(cat "$home/Documents/mine")" x
  is "it sees no keys and changes nothing" "$(grep -cx 'secret\|changed' "/run/user/$id/ran")" 0
  # Chrome, Discord and many others do this to their own parts, or don't start.
  is "it can lock in its own parts" "$(grep -cx 'locked in' "/run/user/$id/ran")" 1
  # A link asks the desktop, though an app for it is installed in there.
  as dbus-daemon --session --address="unix:path=/run/user/$id/bus" --fork
  as DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$id/bus" python3 "$here/fake-open-uri.py" "/run/user/$id/links" &
  until [ -e "/run/user/$id/links" ]; do sleep .1; done
  as DBUS_SESSION_BUS_ADDRESS="unix:path=/run/user/$id/bus" /usr/libexec/porcelain-apps run "$kind/smallapp" -- sh -c \
    'xdg-open smallapp:hello; xdg-open https://example.org/; echo x > ~/Documents/letter.txt; xdg-open ~/Documents/letter.txt
     gio open https://example.org/2; gio open ~/Documents/letter.txt; ls /usr/share/applications'
  is "links and files open outside" "$(xargs < "/run/user/$id/links")" \
    "smallapp:hello https://example.org/ file https://example.org/2 file"
  is "it sees itself among the apps" "$(grep '\.desktop$' "/run/user/$id/ran" | xargs)" "porcelain-open.desktop smallapp.desktop"
  is "a newer one" "$(put "$small/newer.$ending")" '"done"'
  is "is newer" "$(grep -c '"version": "2.0' "$data/apps.json")" 1
  is "updates" "$(as /usr/libexec/porcelain-apps update 2>> "$work/$kind.err" && apps)" smallapp
  is "uninstalled" "$(as /usr/libexec/porcelain-apps uninstall "$kind/smallapp" < /dev/null | tail -1)" '"done"'
  is "nothing of it is left" "$(apps)$(find "$home/.local" -name '*smallapp*' | wc -l)" 0
  is "and nothing of its system" "$(ls "$data/$kind" 2>/dev/null | xargs)" ""
  is "but its document" "$(cat "$home/Documents/mine")" x
  return $bad
}
try deb-tester debian deb & one=$!
try rpm-tester fedora rpm & two=$!
bad=0
wait $one || bad=1
wait $two || bad=1
# What the programs said, if it matters.
[ $bad = 0 ] || tail -n 40 "$work"/*.err
exit $bad
