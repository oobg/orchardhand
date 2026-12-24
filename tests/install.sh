#!/bin/bash
# Tests scripts/install.sh with a built ohand, in a temporary folder.
#
#   tests/install.sh <ohand>              does not touch the real home folder
#   tests/install.sh <ohand> --autostart  also registers a real autostart for the
#                                         current user and removes it. For CI.
set -euo pipefail
ohand=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
install=$(cd "$(dirname "$0")/.." && pwd)/scripts/install.sh
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAILED: $*" >&2; exit 1; }
refused() { if "$@" > "$tmp/out" 2>&1; then fail "accepted: $*"; fi; }

real_home=$HOME
export HOME="$tmp/home dir" OHAND_INSTALL_DIR="$tmp/home dir/bin"
unset XDG_CONFIG_HOME
mkdir "$HOME"
bin="$OHAND_INSTALL_DIR/ohand"

"$install" --uninstall                      # nothing to remove yet
"$install" --from "$ohand"
"$install" --from "$ohand"                  # again
cmp "$ohand" "$bin"
[ "$(ls -A "$OHAND_INSTALL_DIR")" = ohand ] || fail "left something behind"
[ "$(ls -A "$HOME")" = bin ] || fail "changed the home folder"

echo 'not a program' > "$tmp/bad"
refused "$install" --from "$tmp/bad"
refused "$install" --from "$tmp/missing"
refused "$install" --autostart --from "$ohand" -- --no-such-option
refused "$install" --from "$ohand" -- --fake # arguments without --autostart
refused env SUDO_USER=someone "$install" --from "$ohand"
cmp "$ohand" "$bin"                         # the old version survived
[ "$(ls -A "$OHAND_INSTALL_DIR")" = ohand ] || fail "left something behind"

"$install" --uninstall
"$install" --uninstall                      # again
[ ! -e "$bin" ] || fail "did not remove $bin"
echo 'someone else' > "$bin"
refused "$install" --from "$ohand"
refused "$install" --uninstall
[ "$(cat "$bin")" = 'someone else' ] || fail "touched a file it does not own"
rm "$bin"
echo "ok: install, update, refuse, remove"

[ "${2:-}" = --autostart ] || exit 0
export HOME=$real_home
# Characters that launchd or systemd could misread. The name is only an extra
# allowed host, which ohand would refuse, so it goes into a path instead.
odd="$tmp/a \"b\" %h \$HOME & <c>"
args=(--fake --port 17718 --pairing-file "$odd")
case "$(uname -s)" in
  Darwin)
    file="$HOME/Library/LaunchAgents/io.github.oobg.orchardhand.plist"
    registered() { launchctl print "gui/$(id -u)/io.github.oobg.orchardhand" > "$tmp/service" 2>&1; }
    ;;
  *)
    file="$HOME/.config/systemd/user/orchardhand.service"
    registered() { systemctl --user show orchardhand -p ExecStart > "$tmp/service" && systemctl --user is-enabled --quiet orchardhand; }
    ;;
esac
[ ! -e "$file" ] || fail "an autostart is already installed for this user"
trap '"$install" --uninstall; rm -rf "$tmp"' EXIT
"$install" --from "$ohand" --autostart -- "${args[@]}"
registered || fail "autostart is not registered"
grep -qF "$odd" "$tmp/service" || { cat "$tmp/service"; fail "arguments were changed"; }
cp "$file" "$tmp/before"
"$install" --from "$ohand"                  # keeps the autostart
registered || fail "an update lost the autostart"
cmp "$file" "$tmp/before"
if [ -n "${OHAND_EXPECT_URL:-}" ]; then
  for _ in $(seq 20); do
    code=$(curl -s -o /dev/null -w '%{http_code}' "$OHAND_EXPECT_URL" || true)
    [ "$code" = 000 ] || break
    sleep 0.5
  done
  [ "$code" = 405 ] || fail "the autostarted server answered $code"
  echo "ok: the autostarted server answers"
fi
"$install" --from "$ohand" --no-autostart
[ ! -e "$file" ] || fail "left $file"
if registered; then fail "still registered"; fi
"$install" --from "$ohand" --autostart -- "${args[@]}"
"$install" --uninstall
[ ! -e "$file" ] && [ ! -e "$bin" ] || fail "uninstall left files"
if registered; then fail "still registered after uninstall"; fi
trap 'rm -rf "$tmp"' EXIT
echo "ok: autostart"
