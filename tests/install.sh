#!/bin/bash
# Tests scripts/install.sh with a built ohand, in a temporary folder.
#
#   tests/install.sh <ohand>              does not touch the real home folder
#   tests/install.sh <ohand> --autostart  also registers a real autostart for the
#                                         current user and removes it. For CI.
set -euo pipefail
# In a terminal, the script would begin the real setup.
if [ -t 1 ]; then "$0" "$@" | cat; exit; fi
ohand=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
install=$(cd "$(dirname "$0")/.." && pwd)/scripts/install.sh
tmp=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$tmp"' EXIT
fail() { echo "FAILED: $*" >&2; exit 1; }
refused() { if "$@" > "$tmp/out" 2>&1; then fail "accepted: $*"; fi; }

real_home=$HOME
export OHAND_STATE_DIR="$tmp/state"
export HOME="$tmp/home dir" OHAND_INSTALL_DIR="$tmp/home dir/bin"
unset XDG_CONFIG_HOME
mkdir "$HOME"
bin="$OHAND_INSTALL_DIR/ohand"

"$install" --uninstall                      # nothing to remove yet
"$install" --from "$ohand"
"$install" --from "$ohand"                  # again
cmp "$ohand" "$bin"
[ "$(ls -A "$OHAND_INSTALL_DIR")" = ohand ] || fail "left something behind"
[ "$(cd "$HOME" && echo .[!.]* *)" = '.config bin' ] || fail "changed the home folder"

echo 'not a program' > "$tmp/bad"
refused "$install" --from "$tmp/bad"
refused "$install" --from "$tmp/missing"
refused "$install" --autostart --from "$ohand" -- --no-such-option
refused "$install" --from "$ohand" -- --fake # arguments without --autostart
refused env SUDO_USER=someone "$install" --from "$ohand"
for action in --uninstall "--from $ohand"; do
  # shellcheck disable=SC2086 # two words
  refused env OHAND_INSTALL_DIR="$tmp/other" "$install" $action
done
cmp "$ohand" "$bin"                         # the old version survived
[ "$(ls -A "$OHAND_INSTALL_DIR")" = ohand ] || fail "left something behind"

# As `ohand update` does it.
(
  unset OHAND_INSTALL_DIR
  "$install" --check --replaces "$bin"
  "$install" --no-setup --replaces "$bin" --from "$ohand"
  refused "$install" --check --replaces "$ohand"
  refused "$install" --replaces "$ohand" --from "$ohand"
  refused "$install" --has-autostart
  cp "$bin" "$tmp/kept"
  echo changed >> "$bin"
  refused "$install" --check --replaces "$bin"
  mv "$tmp/kept" "$bin"
)
cmp "$ohand" "$bin"

# The record cannot get its place once the program has.
mkdir "$tmp/no-record"
# shellcheck disable=SC2016 # for the other script
echo 'case "$3" in */installed) exit 1 ;; esac; exec /bin/mv "$@"' > "$tmp/no-record/mv"
chmod +x "$tmp/no-record/mv"
{ echo '#!/bin/sh'; echo 'echo "ohand 9"'; } > "$tmp/newer"
chmod +x "$tmp/newer"
refused env PATH="$tmp/no-record:$PATH" "$install" --from "$tmp/newer"
cmp "$ohand" "$bin"
"$install" --check --replaces "$bin"
[ "$(ls -A "$OHAND_INSTALL_DIR")" = ohand ] || fail "left something behind"
"$install" --uninstall
refused env PATH="$tmp/no-record:$PATH" "$install" --from "$ohand"
[ ! -e "$bin" ] || fail "left a program that it does not know"
"$install" --from "$ohand"

(unset OHAND_INSTALL_DIR && "$install" --uninstall) # it knows where
"$install" --uninstall                      # again
[ ! -e "$bin" ] || fail "did not remove $bin"
[ -z "$(find "$HOME" -type f)" ] || fail "left something behind"
for dir in bin ./bin ''; do
  (cd "$tmp" && refused env OHAND_INSTALL_DIR="${dir:-..}" "$install" --from "$ohand")
done

# Another program and another autostart with the same names.
printf '#!/bin/sh\ntouch "%s/ran"\necho "ohand 9"\n' "$tmp" > "$bin"
chmod +x "$bin"
cp "$bin" "$tmp/theirs"
refused "$install" --from "$ohand"
refused "$install" --uninstall
cmp "$bin" "$tmp/theirs"
[ ! -e "$tmp/ran" ] || fail "ran a program it does not own"
rm "$bin"
for file in "$HOME/Library/LaunchAgents/io.github.oobg.orchardhand.plist" \
  "$HOME/.config/systemd/user/orchardhand.service"; do
  mkdir -p "$(dirname "$file")"
  echo 'someone else' > "$file"
done
refused "$install" --from "$ohand" --autostart -- --fake
[ ! -e "$bin" ] || fail "installed only a part"
"$install" --from "$ohand"
"$install" --from "$ohand" --no-autostart
"$install" --uninstall
for file in "$HOME/Library/LaunchAgents/io.github.oobg.orchardhand.plist" \
  "$HOME/.config/systemd/user/orchardhand.service"; do
  [ "$(cat "$file")" = 'someone else' ] || fail "touched $file"
done
unset OHAND_INSTALL_DIR
"$install" --from "$ohand"
[ -e "$HOME/.local/bin/ohand" ] || fail "did not use the default folder"
"$install" --uninstall
# In a folder of the home folder that is in PATH already.
mkdir -p "$HOME/bin" "$HOME/.cargo/bin" "$tmp/tools"
for found in "$HOME/bin" "$HOME/.cargo/bin/"; do
  PATH="$tmp/tools:$HOME/some tool/bin:$found:$PATH" "$install" --from "$ohand" > "$tmp/out"
  [ -e "${found%/}/ohand" ] || fail "did not use $found"
  if grep -q PATH "$tmp/out"; then fail "it is in PATH already: $(cat "$tmp/out")"; fi
  "$install" --from "$ohand"                # stays there, whatever PATH is now
  [ ! -e "$HOME/.local/bin/ohand" ] || fail "installed it twice"
  "$install" --uninstall
done
# Not where other users could put another program.
for shared in "$HOME/bin" "$HOME/.cargo"; do
  chmod 777 "$shared"
  PATH="$HOME/bin:$HOME/.cargo/bin:$PATH" "$install" --from "$ohand" > "$tmp/out"
  [ ! -e "$shared/ohand" ] && [ ! -e "$shared/bin/ohand" ] || fail "used $shared, which everyone can change"
  "$install" --uninstall
done
mkdir -p "$HOME/.local/bin"
chmod 777 "$HOME/.local"
refused "$install" --from "$ohand"
grep -q 'other users' "$tmp/out" || fail "another reason: $(cat "$tmp/out")"
chmod 755 "$HOME/bin" "$HOME/.cargo" "$HOME/.local"
# Nothing starts by itself from such a folder, whoever chose it. Also when it is a folder
# above it, or one where a link points.
mkdir -p "$tmp/far/tools/bin" "$HOME/links" "$HOME/chosen"
ln -s "$tmp/far/tools/bin" "$HOME/links/one"
ln -s links/one "$HOME/linked"
finds_shared() {
  OHAND_INSTALL_DIR="$1" "$install" --check --autostart --from "$ohand" > "$tmp/out" 2>&1 || true
  grep -q 'other users' "$tmp/out"
}
for dir in "$HOME/chosen" "$HOME/linked" "$HOME/chosen/new"; do
  if finds_shared "$dir"; then fail "$dir is only for this user"; fi
done
chmod 777 "$HOME/chosen"
for dir in "$HOME/chosen" "$HOME/chosen/new"; do
  finds_shared "$dir" || fail "would start from $dir, which everyone can change"
done
for shared in "$tmp/far/tools/bin" "$tmp/far/tools" "$tmp/far" "$HOME/links"; do
  chmod 777 "$shared"
  finds_shared "$HOME/linked" || fail "would start from a link through $shared"
  PATH="$HOME/linked:$PATH" OHAND_INSTALL_DIR="$HOME/linked" "$install" --from "$ohand" # without a login
  OHAND_INSTALL_DIR="$HOME/linked" "$install" --uninstall
  chmod 755 "$shared"
done
# In a folder like /tmp, only the owner of a folder can replace it.
chmod 1777 "$tmp/far"
if finds_shared "$HOME/linked"; then fail "nobody else can change it"; fi
# A link to a link, with a slash at the end.
ln -s one/ "$HOME/links/two"
chmod 777 "$tmp/far/tools"
finds_shared "$HOME/links/two/" || fail "did not follow a link that ends with a slash"
chmod 755 "$tmp/far/tools"
if finds_shared "$HOME/links/two/"; then fail "nobody else can change it"; fi
if [ "$(uname -s)" = Darwin ]; then
  for shared in "$tmp/far/tools/bin" "$tmp/far/tools"; do
    for mine in 'group:everyone deny delete' 'group:everyone allow list,search' "user:$(id -un) allow add_file,delete_child"; do
      /bin/chmod +a "$mine" "$shared"
      if finds_shared "$HOME/linked"; then fail "refused $mine"; fi
    done
    for theirs in 'group:everyone allow add_file,delete_child' 'group:everyone allow writesecurity'; do
      /bin/chmod +a "$theirs" "$shared"
      finds_shared "$HOME/linked" || fail "accepted $theirs"
      /bin/chmod -a "$theirs" "$shared"
    done
    /bin/chmod -N "$shared"
  done
fi
# An update goes on where others can change the folder of an autostart, but says so. The
# programs that would register it are pretended.
mkdir -p "$tmp/stubs" "$tmp/other home/chosen"
for name in launchctl systemctl; do
  printf '#!/bin/sh\nexit 0\n' > "$tmp/stubs/$name"
  chmod +x "$tmp/stubs/$name"
done
elsewhere() {
  HOME="$tmp/other home" OHAND_INSTALL_DIR="$tmp/other home/chosen" PATH="$tmp/stubs:$PATH" \
    "$install" "$@" > "$tmp/out" 2>&1 || fail "$* failed: $(cat "$tmp/out")"
}
warned() { [ "$(grep -c '^warning: .*other users' "$tmp/out")" = 1 ]; }
elsewhere --from "$ohand" --autostart -- --fake
elsewhere --from "$ohand"
if warned; then fail "warned about a safe folder"; fi
chmod 777 "$tmp/other home/chosen"
for option in --check --no-setup; do
  elsewhere "$option" --from "$ohand"
  warned || fail "no warning with $option: $(cat "$tmp/out")"
done
elsewhere --from "$ohand" --no-autostart
if warned; then fail "warned without an autostart"; fi
elsewhere --uninstall
rm "$HOME/linked"
rm -r "$tmp/far" "$HOME/links" "$HOME/chosen"
# Looking first changes nothing.
before=$(find "$HOME" | sort)
"$install" --check --from "$ohand"
"$install" --remove-autostart && fail "removed the autostart of someone else"
echo 'cargo put it there' > "$HOME/bin/ohand"
refused env PATH="$HOME/bin:$PATH" "$install" --check --autostart --from "$ohand"
grep -q 'was not installed by this script' "$tmp/out" || fail "another reason: $(cat "$tmp/out")"
rm "$HOME/bin/ohand"
[ "$(find "$HOME" | sort)" = "$before" ] || fail "looking changed something"
# The line to copy works, also after a file that does not end with a line break.
printf 'before=1' > "$HOME/.bashrc"
printf 'before=1' > "$HOME/.profile"
SHELL=/bin/bash "$install" --from "$ohand" > "$tmp/out"
[ "$(cat "$HOME/.bashrc")" = 'before=1' ] || fail "changed the settings of the shell"
line=$(tail -n 1 "$tmp/out")
[[ "$line" == *'>> ~/'* ]] || fail "no line to copy: $line"
bash -c "$line"
# shellcheck disable=SC2016 # for the other bash
[ "$(bash -c '. "$1"; echo "$before"; command -v ohand' - "$HOME/${line##*~/}")" = "1
$HOME/.local/bin/ohand" ] || fail "the line does not work: $line"
SHELL=/usr/bin/fish "$install" --from "$ohand" > "$tmp/out"
grep -q '^  fish_add_path /' "$tmp/out" || fail "no line for fish: $(cat "$tmp/out")"
"$install" --uninstall
rm "$HOME/.bashrc" "$HOME/.profile"
export OHAND_INSTALL_DIR="$tmp/home dir/bin"
echo "ok: install, update, refuse, remove"

# From a release, here a folder. Without a checkout around it, the script needs
# no option for that.
case "$(uname -sm)" in
  "Darwin arm64") file="ohand-aarch64-apple-darwin.tar.gz" ;;
  "Darwin x86_64") file="ohand-x86_64-apple-darwin.tar.gz" ;;
  "Linux aarch64") file="ohand-aarch64-unknown-linux-gnu.tar.gz" ;;
  *) file="ohand-x86_64-unknown-linux-gnu.tar.gz" ;;
esac
export OHAND_DOWNLOADS="$tmp/a release" TMPDIR="$tmp/temporary"
mkdir "$OHAND_DOWNLOADS" "$TMPDIR" "$tmp/packed"
cp "$ohand" "$tmp/packed/ohand"
touch "$tmp/packed/LICENSE"
tar -czf "$OHAND_DOWNLOADS/$file" -C "$tmp/packed" ohand LICENSE
refused "$install" --download               # no checksums
(cd "$OHAND_DOWNLOADS" && shasum -a 256 "$file" > SHA256SUMS)
"$install" --download
cmp "$ohand" "$bin"
"$install" --uninstall
bash < "$install"
cmp "$ohand" "$bin"
bash -s -- --uninstall < "$install"
[ ! -e "$bin" ] || fail "did not remove $bin"
# Half of the script does nothing.
head -c 9000 "$install" > "$tmp/half"
refused bash < "$tmp/half"
echo x >> "$OHAND_DOWNLOADS/$file"
refused "$install" --download
grep -q checksum "$tmp/out" || fail "another reason: $(cat "$tmp/out")"
refused "$install" --download --from "$ohand"
for from in http://a.example downloads "$tmp/missing"; do
  refused env OHAND_DOWNLOADS="$from" "$install" --download
done
[ ! -e "$bin" ] || fail "installed something that was not checked"
[ -z "$(ls -A "$TMPDIR")" ] || fail "left something in the temporary folder"
unset OHAND_DOWNLOADS TMPDIR
echo "ok: download"

# In a terminal of a Korean computer, and nowhere else, it speaks Korean. The build is
# pretended, and so are the seconds between two signs of life.
unset OHAND_INSTALL_DIR
place="$tmp/checkout"
mkdir -p "$place/scripts" "$tmp/slow" "$tmp/none"
cp "$install" "$place/scripts"
echo 'name = "orchardhand"' > "$place/Cargo.toml"
cat > "$tmp/slow/cargo" <<EOF
#!/bin/sh
/bin/sleep 3
mkdir -p "$place/target/release" && cp "$ohand" "$place/target/release/ohand"
echo '{"executable":"/x/target/release/ohand"}'
EOF
printf '#!/bin/sh\nexec /bin/sleep 0.01\n' > "$tmp/slow/sleep"
chmod +x "$tmp/slow/cargo" "$tmp/slow/sleep"
in_terminal() {
  if [ "$(uname -s)" = Darwin ]; then
    script -q /dev/null "$@" < /dev/null > "$tmp/out" 2>&1 || true
  else
    script -qec "$(printf '%q ' "$@")" /dev/null < /dev/null > "$tmp/out" 2>&1 || true
  fi
}
says() { grep -qF -- "$1" "$tmp/out" || fail "does not say $1: $(cat "$tmp/out")"; }
built=(env LC_ALL=ko_KR.UTF-8 PATH="$tmp/slow:$PATH" "$place/scripts/install.sh" --no-setup)
in_terminal "${built[@]}"
says 'ohand를 빌드합니다.'
says '아직 빌드하고 있습니다.'
says '버전을 설치했습니다.'
[ -e "$HOME/.local/bin/ohand" ] || fail "did not install what was built"
"${built[@]}" > "$tmp/out"
says 'Installed ohand '
if grep -q 'uilding' "$tmp/out"; then fail "more than before for a pipe: $(cat "$tmp/out")"; fi
in_terminal env LC_ALL=C "$place/scripts/install.sh" --no-setup --from "$ohand"
says 'Installed ohand '
if [ ! -e /usr/bin/cargo ]; then
  in_terminal env LC_ALL=ko_KR.UTF-8 PATH=/usr/bin:/bin:/usr/sbin:/sbin "$place/scripts/install.sh" --no-setup
  says '오류: 빌드에 필요한 Rust가 없습니다.'
fi
in_terminal env LC_ALL=ko_KR.UTF-8 OHAND_DOWNLOADS="$tmp/none" "$install" --download
says '파일이 없습니다.'
echo wrong | tee "$tmp/none/SHA256SUMS" > "$tmp/none/$file"
in_terminal env LC_ALL=ko_KR.UTF-8 OHAND_DOWNLOADS="$tmp/none" "$install" --download
says '체크섬이 맞지 않아서'
# shellcheck disable=SC2016 # for the other script
printf '#!/bin/sh\ncase $1 in -m) echo riscv64 ;; *) echo Linux ;; esac\n' > "$tmp/slow/uname"
chmod +x "$tmp/slow/uname"
in_terminal env LC_ALL=ko_KR.UTF-8 PATH="$tmp/slow:$PATH" "$install" --download
says '이 컴퓨터(riscv64)에서 쓸 수 있는 파일이 없습니다.'
"$install" --uninstall
export OHAND_INSTALL_DIR="$tmp/home dir/bin"
echo "ok: Korean"

# From a checkout, here with a cargo that has built already. An older ohand is where
# cargo puts it without a target.
checkout="$tmp/a \"checkout\""
mkdir -p "$checkout/scripts" "$checkout/target/release" "$checkout/target/some-target/release" "$tmp/cargo"
cp "$install" "$checkout/scripts/"
echo 'name = "orchardhand"' > "$checkout/Cargo.toml"
printf '#!/bin/sh\necho "ohand 1"\n' > "$checkout/target/release/ohand"
chmod +x "$checkout/target/release/ohand"
cp "$ohand" "$checkout/target/some-target/release/ohand"
printf '#!/bin/sh\ncat "%s/said"\n' "$tmp/cargo" > "$tmp/cargo/cargo"
chmod +x "$tmp/cargo/cargo"
from_checkout() { PATH="$tmp/cargo:$PATH" "$checkout/scripts/install.sh" --no-setup; }
says() {
  printf '%s\n' '{"reason":"compiler-artifact","target":{"name":"dep"},"executable":null,"fresh":true}' \
    "{\"reason\":\"compiler-artifact\",\"target\":{\"name\":\"ohand\"},\"executable\":\"$tmp/a \\\"checkout\\\"/target/$1/ohand\",\"fresh\":true}" \
    '{"reason":"build-finished","success":true}' > "$tmp/cargo/said"
}
says some-target/release
from_checkout
cmp "$ohand" "$bin"
says release
from_checkout
[ "$("$bin" --version)" = "ohand 1" ] || fail "did not install what was built without a target"
echo '{"reason":"build-finished","success":true}' > "$tmp/cargo/said"
refused from_checkout
"$install" --uninstall
echo "ok: checkout"

# A program that writes down what begins it and what it is told.
# shellcheck disable=SC2016 # for the program, not for here
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "ohand 9"; exit; }\nread -r said\necho "$* $said" >> "%s/began"\nexit 1\n' \
  "$tmp" > "$tmp/pretend"
chmod +x "$tmp/pretend"
began() { cat "$tmp/began" 2>/dev/null || true; }
in_terminal() {
  python3 - "$@" <<'PY'
import os, pty, sys
pid, terminal = pty.fork()
if pid == 0:
    os.execvp(sys.argv[1], sys.argv[1:])
os.write(terminal, b"hello\n")
while True:
    try:
        said = os.read(terminal, 4096)
    except OSError:
        break
    if not said:
        break
    sys.stdout.write(said.decode())
sys.exit(os.waitpid(pid, 0)[1] >> 8)
PY
}
"$install" --from "$tmp/pretend" > "$tmp/out"
grep -qF "To connect your iPhone, run: $(printf %q "$bin") setup" "$tmp/out" || fail "did not say what is next"
"$install" --uninstall
[ -z "$(began)" ] || fail "began setup without a terminal"
in_terminal "$install" --from "$tmp/pretend"   # works although setup fails
[ "$(began)" = 'setup hello' ] || fail "setup did not begin, or without the keyboard: $(began)"
in_terminal "$install" --from "$tmp/pretend"   # an update
"$install" --uninstall
in_terminal "$install" --no-setup --from "$tmp/pretend"
"$install" --uninstall
[ "$(began)" = 'setup hello' ] || fail "began setup again: $(began)"
# As from the web, where the script itself is the input.
# shellcheck disable=SC2016 # for the other bash
in_terminal bash -c 'cat "$1" | bash -s -- --from "$2"' - "$install" "$tmp/pretend"
"$install" --uninstall
[ "$(began)" = 'setup hello
setup hello' ] || fail "setup did not begin from a pipe: $(began)"
# Control-C ends only setup. This one dies of it, unlike the real one.
# shellcheck disable=SC2016 # for the program, not for here
printf '#!/bin/sh\n[ "$1" = --version ] && { echo "ohand 9"; exit; }\necho stop me\nexec sleep 20\n' > "$tmp/stopped"
chmod +x "$tmp/stopped"
python3 - "$install" "$tmp/stopped" <<'PY' || fail "Control-C in setup made the installation fail"
import os, pty, signal, sys
pid, terminal = pty.fork()
if pid == 0:
    # It is ignored in what a shell runs in the background.
    signal.signal(signal.SIGINT, signal.SIG_DFL)
    os.execvp(sys.argv[1], [sys.argv[1], "--from", sys.argv[2]])
said = b""
while True:
    try:
        new = os.read(terminal, 4096)
    except OSError:
        break
    if not new:
        break
    said += new
    if b"stop me" in new:
        os.write(terminal, b"\x03")
sys.exit(b"stop me" not in said or os.waitpid(pid, 0)[1])
PY
"$install" --uninstall
echo "ok: setup"

[ "${2:-}" = --autostart ] || exit 0
export HOME=$real_home
# Characters that launchd or systemd could misread.
odd="$tmp/a \"b\" %h \$HOME & <c>"
args=(--fake --port 17718 --pairing-file "$odd")
case "$(uname -s)" in
  Darwin)
    file="$HOME/Library/LaunchAgents/io.github.oobg.orchardhand.plist"
    registered() { launchctl print "gui/$(id -u)/io.github.oobg.orchardhand" > "$tmp/service" 2>&1; }
    ;;
  *)
    file="$HOME/.config/systemd/user/orchardhand.service"
    # The arguments of the running program: "systemctl show" prints them escaped.
    registered() {
      systemctl --user is-enabled --quiet orchardhand 2>/dev/null || return 1
      # systemd can take a moment to start the program.
      for _ in $(seq 60); do
        pid=$(systemctl --user show orchardhand -p MainPID --value)
        { tr '\0' '\n' < "/proc/$pid/cmdline"; } > "$tmp/service" 2>/dev/null || true
        case $(head -n 1 "$tmp/service") in */ohand) return 0 ;; esac
        sleep 0.5
      done
      systemctl --user status orchardhand >&2 || true
      return 1
    }
    ;;
esac
[ ! -e "$file" ] || fail "an autostart is already installed for this user"
trap '"$install" --uninstall; rm -rf "$tmp"' EXIT
"$install" --from "$ohand" --autostart -- "${args[@]}"
registered || fail "autostart is not registered"
"$install" --has-autostart
grep -qF "$odd" "$tmp/service" || { cat "$tmp/service"; fail "arguments were changed"; }
cp "$file" "$tmp/before"
"$install" --from "$ohand"                  # keeps the autostart
registered || fail "an update lost the autostart"
cmp "$file" "$tmp/before"
"$install" --from "$ohand" --autostart      # keeps its arguments
registered || fail "turning it on again lost the autostart"
cmp "$file" "$tmp/before"
if [ -n "${OHAND_EXPECT_URL:-}" ]; then
  # The server at login uses the usual settings folder.
  for _ in $(seq 60); do
    [ -e "$tmp/ca.pem" ] || env -u OHAND_STATE_DIR "$bin" certificate save "$tmp/ca.pem" || true
    code=$(curl -s --cacert "$tmp/ca.pem" -o /dev/null -w '%{http_code}' "$OHAND_EXPECT_URL" || true)
    [ "$code" = 000 ] || break
    sleep 0.5
  done
  [ "$code" = 401 ] || fail "the autostarted server answered $code"
  echo "ok: the autostarted server answers"
fi
gone() {
  # launchd can take a moment to forget an agent.
  for _ in $(seq 20); do registered || return 0; sleep 0.5; done
  fail "still registered"
}
"$install" --from "$ohand" --no-autostart
[ ! -e "$file" ] || fail "left $file"
gone
"$install" --from "$ohand" --autostart -- "${args[@]}"
"$install" --uninstall
[ ! -e "$file" ] && [ ! -e "$bin" ] || fail "uninstall left files"
gone
trap 'rm -rf "$tmp"' EXIT
echo "ok: autostart"
