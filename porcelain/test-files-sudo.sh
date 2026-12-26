#!/bin/bash
# Tests sudo mode in Files with the real units: systemd starts the helper, polkit is asked, and the
# window is driven as an administrator who isn't root. It changes /etc and makes people, so it only
# runs in a container that is thrown away, as root, with systemd as its first program.
#   porcelain/test-files-sudo.sh [helper|window]
set -euo pipefail
cd "$(dirname "$0")/.."
[ "$(id -u)" = 0 ] && [ -e /run/.containerenv -o -e /.dockerenv ] && [ "$(cat /proc/1/comm)" = systemd ] ||
  { echo "Only as root in a container with systemd"; exit 1; }
target=${CARGO_TARGET_DIR:-target}
parts=${*:-helper window}

# On the computer /home is a link, and the helper follows none.
if [ ! -L /home ]; then
  mv /home /var/home
  ln -s var/home /home
fi
groupadd -f wheel
id anna >/dev/null 2>&1 || { useradd -m -u 1501 -U anna; useradd -m -u 1502 -U kid; }
gpasswd -a anna wheel >/dev/null
# As on the computer: its own mount, so that nothing can just move there and back.
mountpoint -q /etc || mount --bind /etc /etc

cargo build ${CARGO_ARGS:-} -p porcelain-files-helper
install -Dm0755 "$target/debug/porcelain-files-helper" -t /usr/libexec
install -Dm0644 data/systemd/porcelain-files-helper.socket "data/systemd/porcelain-files-helper@.service" data/systemd/porcelainfiles.slice -t /usr/lib/systemd/system
install -Dm0644 data/polkit/org.porcelain.files.policy -t /usr/share/polkit-1/actions
systemd-analyze verify porcelain-files-helper.socket
systemctl daemon-reload
systemctl start polkit porcelain-files-helper.socket

if [[ $parts = *helper* ]]; then
  FILES_HELPER_TESTS=1 FILES_HELPER_SYSTEM=1 timeout 300 \
    cargo test ${CARGO_ARGS:-} -p porcelain-files-helper --test helper -- --test-threads=1
fi
if [[ $parts = *window* ]]; then
  rm -rf /home/anna /run/user/1501 /var/lib/porcelain-files /etc/files-sudo /etc/polkit-1/rules.d/00-files-test.rules
  install -d -o anna -g anna -m 0700 /home/anna /run/user/1501
  install -d -o anna -g anna -m 0755 /run/files-test
  mkdir -p /etc/files-sudo/{mixed/closed/deep,old/inside}
  for file in old.conf mixed/{free.txt,closed/secret,closed/deep/bottom} old/inside/x; do
    echo "$file" > "/etc/files-sudo/$file"
  done
  chmod 700 /etc/files-sudo/mixed/closed
  mkdir -p /etc/files-sudo/busy/many/{1..240}
  for i in {1..5}; do echo "$i" > "/etc/files-sudo/busy/$i"; done
  for i in {1..240}; do (cd "/etc/files-sudo/busy/many/$i" && touch {1..500}); done
  # polkit says yes while this file is there. Otherwise it asks, and there is no window for that.
  cat > /etc/polkit-1/rules.d/00-files-test.rules <<'RULE'
polkit.addRule(function (action, subject) {
  if (action.id != "org.porcelain.files.allow") return null;
  try { polkit.spawn(["/usr/bin/test", "-e", "/run/files-test/yes"]); } catch (error) { return polkit.Result.AUTH_ADMIN; }
  return polkit.Result.YES;
});
RULE
  # Stand-ins: the password window's service runs, and programs are opened by running them.
  mkdir -p /tmp/bin
  printf '#!/bin/sh\nexit 0\n' > /tmp/bin/systemctl
  printf '#!/bin/sh\n[ "$1" = open ] || exit 1\necho "$2" >> /run/files-test/opened\ncase "$2" in *.sh) exec "$2";; esac\n' > /tmp/bin/gio
  chmod 755 /tmp/bin/*
  sleep 1.5
  test=$(cargo test ${CARGO_ARGS:-} -p porcelain-files --test sudo --no-run 2>&1 | sed -n 's/.*Executable.*(\(.*\))$/\1/p')
  cp "$test" /tmp/files-sudo-test
  timeout 300 runuser -u anna -- env HOME=/home/anna XDG_RUNTIME_DIR=/run/user/1501 PATH=/tmp/bin:$PATH \
    FILES_SUDO_TESTS=1 ${FILES_PICTURES:+FILES_PICTURES=$FILES_PICTURES} RUST_BACKTRACE=${RUST_BACKTRACE:-0} \
    /tmp/files-sudo-test --nocapture
  # On a disk that is formatted or pulled out: only root can mount one here.
  timeout 300 cargo test ${CARGO_ARGS:-} -p porcelain-files --test properties -- --ignored --exact on_a_stick
fi
