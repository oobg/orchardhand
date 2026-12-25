#!/bin/bash
# Install or remove ohand on macOS or Linux, for the current user only.
#
#   scripts/install.sh                        build from this checkout and install
#   scripts/install.sh --download             install the newest release instead
#   scripts/install.sh --from FILE            install an ohand that is already built
#   scripts/install.sh --autostart [-- ARGS]  also run "ohand serve ARGS" at login.
#                                             Without "--", earlier ARGS stay
#   scripts/install.sh --no-autostart         install, and stop running it at login
#   scripts/install.sh --remove-autostart     only stop running it at login
#   scripts/install.sh --uninstall            remove ohand and its autostart
#   scripts/install.sh --no-setup             never begin "ohand setup" afterwards
#   scripts/install.sh --check ...            only say why the rest would not work
#
# After the first installation in a terminal, "ohand setup" begins by itself.
# Needs no administrator rights and does not change PATH. Running it again
# updates ohand and keeps the autostart as it was. It goes to ~/.local/bin, ~/bin or
# ~/.cargo/bin, whichever is in PATH already and only yours to change, and otherwise
# to ~/.local/bin.
# OHAND_INSTALL_DIR names another folder. A file in ~/.config/orchardhand records
# what was installed, and nothing else is replaced or removed.
#
# Without a checkout around it, it downloads too:
#   curl -fsSL https://raw.githubusercontent.com/oobg/orchardhand/main/scripts/install.sh | bash
# OHAND_DOWNLOADS can name a folder that already has the files of a release.
# shellcheck disable=SC2329 # some functions are called as "${OS}_…"
{ # Bash reads up to the last line before it begins, so half a download does nothing.
set -euo pipefail

SCRIPT=${BASH_SOURCE[0]:-}
DOWNLOADS=${OHAND_DOWNLOADS:-https://github.com/oobg/orchardhand/releases/latest/download}

CONFIG=${XDG_CONFIG_HOME:-}
[[ "$CONFIG" == /* ]] || CONFIG="$HOME/.config"
RECORD="$CONFIG/orchardhand/installed"
LABEL=io.github.oobg.orchardhand
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG="$HOME/Library/Logs/orchardhand.log"
UNIT=orchardhand.service
UNIT_FILE="$CONFIG/systemd/user/$UNIT"

# Only the owner of a Korean computer hears Korean, and only in a terminal. Everyone
# else, such as `ohand update`, gets English. The same as in src/cli/setup/words.rs.
is_korean() {
  local name
  [ -t 1 ] && [ -t 2 ] || return 1
  name=${LC_ALL:-${LC_MESSAGES:-${LANG:-}}}
  if [ -z "$name" ] && [ -x /usr/bin/defaults ]; then
    name=$(/usr/bin/defaults read -g AppleLanguages 2>/dev/null | awk -F'"' 'NF > 1 && !n++ { print $2 }') || true
  fi
  [[ "$name" == [Kk][Oo] || "$name" == [Kk][Oo][-_.@]* ]]
}
if is_korean; then KOREAN=yes; else KOREAN=no; fi
# say ENGLISH KOREAN
say() { if [ "$KOREAN" = yes ]; then echo "$2"; else echo "$1"; fi; }
# die ENGLISH [KOREAN]
die() {
  if [ "$KOREAN" = yes ] && [ $# -gt 1 ]; then echo "오류: $2" >&2; else echo "error: $1" >&2; fi
  exit 1
}
usage() {
  if [ -f "$SCRIPT" ]; then
    sed -n '4,13p' "$SCRIPT" | cut -c3-
  else
    echo "options: --download, --from FILE, --autostart [-- ARGS], --no-autostart, --remove-autostart, --uninstall, --no-setup, --check"
  fi
  exit 2
}

is_ohand() { [[ "$("$1" --version 2>/dev/null)" == "ohand "* ]]; }

# --- What this script installed: one line "KIND CHECKSUM PATH" for each ------

checksum() { cksum < "$1" | tr ' ' -; }
recorded() { if [ -f "$RECORD" ]; then sed -n "s/^$1 [^ ]* //p" "$RECORD"; fi; }

# Whether FILE is there exactly as this script left it.
is_ours() {
  [ -f "$2" ] && [ ! -L "$2" ] && [ -f "$RECORD" ] &&
    grep -qxF "$1 $(checksum "$2") $2" "$RECORD"
}

# Writes everything that is recorded except for KIND into a new file, and prints its name.
others() {
  local new
  set -e # not inherited where the output is used
  mkdir -p "$(dirname "$RECORD")"
  new=$(mktemp "$RECORD.XXXXXX")
  if [ -f "$RECORD" ]; then sed "/^$1 /d" "$RECORD" > "$new"; fi
  echo "$new"
}

# record KIND [FILE]: remember FILE, or forget what was remembered.
record() {
  local new
  new=$(others "$1")
  if [ $# -gt 1 ]; then echo "$1 $(checksum "$2") $2" >> "$new"; fi
  if [ -s "$new" ]; then
    mv -f "$new" "$RECORD"
  else
    rm -f "$new" "$RECORD"
    rmdir "$(dirname "$RECORD")" 2>/dev/null || true
  fi
}

# --- Calling it by name -----------------------------------------------------

in_path() { [[ ":$PATH:" == *":$1:"* || ":$PATH:" == *":$1/:"* ]]; }

# Whether the access list of this folder on macOS lets someone else change it.
is_listed() {
  [ "$OS" = macos ] || return 1
  /bin/ls -lde "$1/." | awk -v me="user:$(id -un)" -v place="$2" '
    NR > 1 && sub(/^ [0-9]+: /, "") && match($0, / allow [a-z_,]+$/) {
      can = "," substr($0, RSTART + 7) ","
      who = substr($0, 1, RSTART - 1)
      sub(/ inherited$/, "", who)
      if (who == me || who == "user:root") next
      # Some are only for what is made in it later.
      if (place == "above" && can ~ /,only_inherit,/) next
      if (can ~ /,(write|add_file|append|add_subdirectory|delete|delete_child|writesecurity|chown),/) found = 1
    }
    END { exit !found }'
}

# Whether other users can change what is in this folder, also through a folder above it
# or where a link points. What is above the home folder is not looked at.
is_shared() {
  local dir=$1 place=${2:-last} mode uid gid target
  while :; do
    # With a slash at the end, a link does not look like one.
    while [[ "$dir" == ?*/ ]]; do dir=${dir%/}; done
    if [ -d "$dir" ]; then
      # shellcheck disable=SC2012 # the name is not read
      read -r mode _ uid gid _ < <(ls -ldn "$dir/.")
      [ "$uid" = 0 ] || [ "$uid" = "$(id -u)" ] || return 0
      # In a folder like /tmp, nobody can replace the folder of someone else.
      if [ "$place" = last ] || [[ "$mode" != ?????????[tT]* ]]; then
        [[ "$mode" != ????????w* ]] || return 0
        # On some systems every user has a group of their own.
        [[ "$mode" != ?????w* ]] ||
          { [ "$gid" = "$(id -g)" ] && [ "$(id -gn)" = "$(id -un)" ]; } || return 0
      fi
      ! is_listed "$dir" "$place" || return 0
      if [ "$dir" -ef "$HOME" ] || [ "$dir" -ef / ]; then return 1; fi
      if [ -L "$dir" ]; then
        target=$(readlink "$dir")
        [[ "$target" == /* ]] || target="$(dirname "$dir")/$target"
        ! is_shared "$target" "$place" || return 0
      fi
    fi
    place=above
    dir=$(dirname "$dir")
  done
}
not_shared() {
  ! is_shared "$1" ||
    die "other users can change $1 or a folder above it, so ohand is not safe there. Look at it with: $LOOK"
}

# Folders of tools that come and go with a version or a project are not for this.
usual_folder() {
  local dir
  for dir in "$HOME/.local/bin" "$HOME/bin" "$HOME/.cargo/bin"; do
    if in_path "$dir" && [ -d "$dir" ] && [ -w "$dir" ] && [ -O "$dir" ] && ! is_shared "$dir"; then
      echo "$dir"
      return
    fi
  done
  dir="$HOME/.local/bin"
  not_shared "$dir"
  echo "$dir"
}

# One line for the shell of the owner, who decides whether to run it.
path_hint() {
  local dir file
  dir=$(printf %q "$BIN_DIR")
  # shellcheck disable=SC2088 # to be read, and for the shell of the owner
  case "${SHELL##*/}" in
    fish) say "To run it by name, copy this line:" "이름만으로 실행하려면 이 줄을 복사해서 실행하세요."; echo "  fish_add_path $dir"; return ;;
    zsh) file='~/.zshrc' ;;
    bash)
      file='~/.bashrc'
      # The terminal of macOS opens login shells, which read only the first of these.
      if [ "$OS" = macos ]; then
        file='~/.bash_profile'
        if [ ! -e "$HOME/.bash_profile" ] && [ -e "$HOME/.profile" ]; then file='~/.profile'; fi
      fi
      ;;
    *) say "To run it by name, add $BIN_DIR to your PATH." "이름만으로 실행하려면 PATH에 이 폴더를 넣으세요. $BIN_DIR"; return ;;
  esac
  say "To run it by name, copy this line, and then open a new terminal:" \
    "이름만으로 실행하려면 이 줄을 복사해서 실행하고 터미널을 새로 여세요."
  # Begins with an empty line, because the file may not end with one.
  # shellcheck disable=SC2016 # $PATH is for later
  printf "  printf '\\\\n%%s\\\\n' %s >> %s\n" "$(quoted "export PATH=$dir:\"\$PATH\"")" "$file"
}

quoted() {
  local quote="'\\''"
  printf "'%s'" "${1//\'/$quote}"
}

# --- Downloading ------------------------------------------------------------

target() {
  local cpu
  cpu=$(uname -m)
  # A shell for Intel says x86_64 on an Apple computer too.
  if [ "$OS" = macos ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null)" = 1 ]; then cpu=arm64; fi
  case "$cpu" in
    arm64 | aarch64) cpu=aarch64 ;;
    x86_64 | amd64) cpu=x86_64 ;;
    *) die "there is no download for $cpu. Build it from a checkout" \
      "이 컴퓨터($cpu)에서 쓸 수 있는 파일이 없습니다. 소스 코드를 받아서 직접 빌드하세요." ;;
  esac
  if [ "$OS" = macos ]; then echo "$cpu-apple-darwin"; else echo "$cpu-unknown-linux-gnu"; fi
}

# fetch NAME: into the folder $work.
fetch() {
  if [[ "$DOWNLOADS" == /* ]]; then
    cp "$DOWNLOADS/$1" "$work/$1" ||
      die "there is no $1 in $DOWNLOADS" "$DOWNLOADS 폴더에 $1 파일이 없습니다."
  else
    curl -fsSL --proto '=https' --tlsv1.2 --retry 2 -o "$work/$1" "$DOWNLOADS/$1" ||
      die "could not download $DOWNLOADS/$1. There may be no release yet" \
        "내려받지 못했습니다. 인터넷 연결을 확인하고 다시 하세요. 아직 나온 버전이 없을 수도 있습니다. 주소: $DOWNLOADS/$1"
  fi
}

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum < "$1"; else shasum -a 256 < "$1"; fi | cut -d' ' -f1
}

# Leaves the checked program in $work/ohand.
download() {
  local file
  [[ "$DOWNLOADS" == /* || "$DOWNLOADS" == https://* ]] ||
    die "OHAND_DOWNLOADS must be a full path or begin with https://"
  file="ohand-$(target).tar.gz"
  say "Getting $file" "ohand를 내려받고 있습니다."
  fetch SHA256SUMS
  fetch "$file"
  grep -qxF "$(sha256 "$work/$file")  $file" "$work/SHA256SUMS" ||
    die "$file does not have the checksum of the release, so it was not used" \
      "내려받은 파일의 체크섬이 맞지 않아서 쓰지 않았고, 아무것도 설치하지 않았습니다. 다시 하세요."
  tar -xzf "$work/$file" -C "$work" ohand
}

# --- Building ---------------------------------------------------------------

# Runs next to the build, and ends with this script however that ends.
still_building() {
  local seconds=0 clear=''
  # The line of cargo about its progress stands there.
  [ "${TERM:-dumb}" = dumb ] || clear=$'\r\033[K'
  while sleep 1 && kill -0 $$ 2>/dev/null; do
    seconds=$((seconds + 1))
    if [ $((seconds % 30)) = 0 ]; then
      printf %s "$clear"
      say "Still building." "아직 빌드하고 있습니다."
    fi
  done
}

# --- Autostart on macOS: a launchd agent ------------------------------------

macos_check() {
  launchctl print "gui/$(id -u)" >/dev/null 2>&1 ||
    die "autostart needs you to be logged in at the screen of this computer"
}

macos_write() {
  local new arg
  mkdir -p "$(dirname "$PLIST")" "$(dirname "$LOG")"
  new=$(mktemp "$PLIST.XXXXXX")
  plutil -create xml1 "$new"
  plutil -insert Label -string "$LABEL" "$new"
  plutil -insert ProgramArguments -array "$new"
  for arg in "$BIN" serve "$@"; do
    plutil -insert ProgramArguments -string "$arg" -append "$new"
  done
  # Try again when it fails, for example until Tailscale is on.
  plutil -insert KeepAlive -dictionary "$new"
  plutil -insert KeepAlive.SuccessfulExit -bool false "$new"
  plutil -insert ThrottleInterval -integer 30 "$new"
  plutil -insert StandardOutPath -string "$LOG" "$new"
  plutil -insert StandardErrorPath -string "$LOG" "$new"
  chmod 600 "$new"
  mv -f "$new" "$PLIST"
}

macos_stop() {
  launchctl bootout "gui/$(id -u)/$LABEL" 2>/dev/null || true
}

macos_start() {
  local try
  # A stopped agent can take a moment to disappear.
  for try in 1 2 3 4 5; do
    launchctl bootstrap "gui/$(id -u)" "$PLIST" 2>/dev/null && return
    sleep "$try"
  done
  die "launchd did not accept $PLIST"
}

macos_remove() { rm -f "$PLIST"; }
macos_hint() { say "Its messages are in $LOG" "남긴 말은 이 파일에 있습니다. $LOG"; }

# --- Autostart on Linux: a systemd user service -----------------------------

linux_check() {
  systemctl --user show-environment >/dev/null 2>&1 ||
    die "autostart needs a systemd user session, which is not running here"
}

systemd_quote() {
  local s=$1
  s=${s//\\/\\\\}; s=${s//\"/\\\"}; s=${s//%/%%}; s=${s//\$/\$\$}
  printf '"%s"' "$s"
}

linux_write() {
  local new arg command
  command=$(systemd_quote "$BIN")
  for arg in serve "$@"; do command+=" $(systemd_quote "$arg")"; done
  mkdir -p "$(dirname "$UNIT_FILE")"
  new=$(mktemp "$UNIT_FILE.XXXXXX")
  cat > "$new" <<EOF
[Unit]
Description=orchardhand: lets AI agents control an iPhone
# Keep trying, for example until Tailscale is on.
StartLimitIntervalSec=0

[Service]
ExecStart=$command
Restart=on-failure
RestartSec=30
NoNewPrivileges=yes

[Install]
WantedBy=default.target
EOF
  chmod 600 "$new"
  mv -f "$new" "$UNIT_FILE"
}

linux_stop() { systemctl --user stop "$UNIT" 2>/dev/null || true; }

linux_start() {
  systemctl --user daemon-reload
  systemctl --user enable --quiet "$UNIT"
  systemctl --user restart "$UNIT"
}

linux_remove() {
  systemctl --user disable --quiet "$UNIT" 2>/dev/null || true
  rm -f "$UNIT_FILE"
  systemctl --user daemon-reload 2>/dev/null || true
}

linux_hint() {
  say "Its messages: journalctl --user -u $UNIT" \
    "남긴 말은 이 명령으로 볼 수 있습니다. journalctl --user -u $UNIT"
  say "It stops when you log out. To keep it running on a server: loginctl enable-linger" \
    "로그아웃하면 멈춥니다. 서버에서 계속 실행하려면 이 명령을 실행하세요. loginctl enable-linger"
}

# -----------------------------------------------------------------------------

case "$(uname -s)" in
  Darwin) OS=macos AUTOSTART=$PLIST LOOK='ls -lde' ;;
  Linux) OS=linux AUTOSTART=$UNIT_FILE LOOK='ls -ld' ;;
  *) die "this script is for macOS and Linux. On Windows use scripts/install.ps1" \
    "이 스크립트는 macOS와 Linux에서만 쓸 수 있습니다. Windows에서는 scripts/install.ps1을 쓰세요." ;;
esac
[ -z "${SUDO_USER:-}" ] || die "run this without sudo: it installs for the current user only"

# What `ohand update` uses: --replaces FILE goes on only when this script installed that
# program, and --has-autostart fails when it does not start at login.
action=install replaces='' from='' autostart=keep download=no given=no setup=yes check=no
serve_args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --from) [ $# -ge 2 ] || usage; from=$2; shift ;;
    --replaces) [ $# -ge 2 ] || usage; replaces=$2; shift ;;
    --has-autostart) action=has_autostart ;;
    --download) download=yes ;;
    --autostart) autostart=on ;;
    --no-autostart) autostart=off ;;
    --remove-autostart) action=remove_autostart ;;
    --uninstall) action=uninstall ;;
    --check) check=yes ;;
    --no-setup) setup=no ;;
    --) shift; given=yes serve_args=("$@"); break ;;
    *) usage ;;
  esac
  shift
done
[ "$download" = no ] || [ -z "$from" ] || usage
[ ${#serve_args[@]} -eq 0 ] || [ "$autostart" = on ] || usage
for arg in ${serve_args[@]+"${serve_args[@]}"}; do
  [[ "$arg" != *$'\n'* ]] || die "an argument contains a line break"
done

if [ "$action" = has_autostart ]; then
  is_ours autostart "$AUTOSTART" || die "ohand does not start at login"
  exit
fi

if [ "$action" = remove_autostart ]; then
  [ "$check" = no ] || usage
  if is_ours autostart "$AUTOSTART"; then
    "${OS}_stop"
    "${OS}_remove"
    record autostart
    echo "ohand does not start at login any more."
  elif [ -e "$AUTOSTART" ] || [ -L "$AUTOSTART" ]; then
    die "$AUTOSTART was not made by this script, or was changed since. Remove it yourself if it is not needed"
  else
    echo "ohand does not start at login."
  fi
  exit
fi

installed=$(recorded program)
if [ -n "$replaces" ]; then
  [ -n "$installed" ] && [ "$installed" -ef "$replaces" ] ||
    die "$replaces was not installed by this script"
fi
BIN_DIR=${OHAND_INSTALL_DIR:-}
if [ -z "$BIN_DIR" ]; then
  if [ -n "$installed" ]; then BIN_DIR=$(dirname "$installed"); else BIN_DIR=$(usual_folder); fi
fi
[[ "$BIN_DIR" == /* && "$BIN_DIR" != *$'\n'* ]] ||
  die "OHAND_INSTALL_DIR must be a full path that starts with /"
BIN="${BIN_DIR%/}/ohand"
if [ -n "$installed" ] && [ "$installed" != "$BIN" ] && [ -e "$installed" ]; then
  die "ohand is installed as $installed. Leave OHAND_INSTALL_DIR out to use that one"
fi

# Never run, replace or remove something else that happens to have this name.
if [ -e "$BIN" ] || [ -L "$BIN" ]; then
  is_ours program "$BIN" ||
    die "$BIN was not installed by this script, or was changed since. Move it away first"
fi
foreign_autostart() { { [ -e "$AUTOSTART" ] || [ -L "$AUTOSTART" ]; } && ! is_ours autostart "$AUTOSTART"; }
remove_autostart() {
  if is_ours autostart "$AUTOSTART"; then
    "${OS}_stop"
    "${OS}_remove"
  elif foreign_autostart; then
    echo "Left $AUTOSTART alone: this script did not make it, or it was changed since."
  fi
  record autostart
}

if [ "$action" = uninstall ]; then
  [ "$check" = no ] || usage
  remove_autostart
  if [ -e "$BIN" ]; then
    rm -f "$BIN"
    echo "Removed ohand. Pairing files and downloads were not touched."
  else
    echo "There is no ohand in $BIN_DIR."
  fi
  record program
  exit
fi

runs_at_login=$autostart
if [ "$autostart" = on ]; then
  # Also when it was installed there before, or the owner named the folder.
  not_shared "$BIN_DIR"
  ! foreign_autostart ||
    die "$AUTOSTART was not made by this script, or was changed since. Move it away first"
  "${OS}_check"
  if [ "$given" = no ] && is_ours autostart "$AUTOSTART"; then
    [ "$installed" = "$BIN" ] ||
      die "the autostart is for ${installed:-a program} that is gone. Give its arguments again after --autostart --"
    autostart=keep
    echo "Keeping the arguments of the autostart that is there."
  fi
elif [ "$autostart" = keep ] && is_ours autostart "$AUTOSTART" && is_shared "$BIN_DIR"; then
  echo "warning: ohand starts by itself from $BIN_DIR, but other users can change that folder or one above it. Look at it with: $LOOK" >&2
fi
# Whether this user can make FILE.
can_make() {
  local dir
  dir=$(dirname "$1")
  while [ ! -e "$dir" ]; do dir=$(dirname "$dir"); done
  [ -d "$dir" ] && [ -w "$dir" ] || die "you cannot write to $dir"
}
if [ "$check" = yes ]; then
  can_make "$BIN"
  can_make "$RECORD"
  [ "$autostart" = keep ] || can_make "$AUTOSTART"
  exit
fi
new='' work='' old='' noted=''
trap 'rm -rf "$new" "$work" "$old" "$noted"' EXIT
repo=''
if [ -f "$SCRIPT" ]; then repo=$(cd "$(dirname "$SCRIPT")/.." && pwd); fi
grep -qsxF 'name = "orchardhand"' "$repo/Cargo.toml" || download=yes
if [ -z "$from" ] && [ "$download" = yes ]; then
  work=$(mktemp -d)
  download
  from="$work/ohand"
elif [ -z "$from" ]; then
  command -v cargo >/dev/null ||
    die "building needs Rust (https://rustup.rs). To install a built ohand use --download" \
      "빌드에 필요한 Rust가 없습니다. https://rustup.rs 에서 받아 설치한 뒤 다시 하세요. 이미 빌드된 ohand를 받으려면 --download를 붙이세요."
  still=''
  if [ -t 1 ]; then
    say "Building ohand. This can take several minutes." "ohand를 빌드합니다. 몇 분 걸릴 수 있습니다."
    still_building &
    still=$!
    disown "$still" # or Bash says that it was ended
  fi
  # With a target in the settings of cargo, it goes to a folder of its own.
  built=$(cargo build --release --locked --manifest-path "$repo/Cargo.toml" --target-dir "$repo/target" \
    --message-format=json-render-diagnostics |
    sed -nE 's|.*"executable":".*/target/(([^/"]+/)?release/ohand)".*|\1|p')
  [ -z "$still" ] || kill "$still" 2>/dev/null || true
  [ -n "$built" ] || die "cargo did not say where it put ohand"
  from="$repo/target/$built"
fi
[ -f "$from" ] || die "there is no file $from"

# Copy, check, then swap in one step: a running ohand keeps its old file, and a
# failure leaves the old version in place.
mkdir -p "$BIN_DIR"
[ "$runs_at_login" != on ] || not_shared "$BIN_DIR"
new=$(mktemp "$BIN_DIR/.ohand.XXXXXX")
cp "$from" "$new"
chmod 755 "$new"
is_ohand "$new" || die "$(basename "$from") does not run on this computer. Build it from a checkout instead" \
  "$(basename "$from") 파일은 이 컴퓨터에서 실행되지 않습니다. 소스 코드를 받아서 직접 빌드하세요."
if [ "$autostart" = on ]; then
  # Finds mistakes now instead of in a log at the next login.
  "$new" serve ${serve_args[@]+"${serve_args[@]}"} --help >/dev/null ||
    die "ohand serve does not accept these arguments"
fi
# Without a record nothing could replace or remove it later. So that is written before, and
# when it cannot get its place, the old version comes back.
noted=$(others program)
echo "program $(checksum "$new") $BIN" >> "$noted"
if [ -e "$BIN" ]; then
  old=$(mktemp "$BIN_DIR/.ohand.XXXXXX")
  cp -p "$BIN" "$old"
fi
mv -f "$new" "$BIN"
if ! mv -f "$noted" "$RECORD"; then
  if [ -z "$old" ]; then
    rm -f "$BIN"
  elif ! mv -f "$old" "$BIN"; then
    kept=$old old=''
    die "cannot write $RECORD. The version before is in $kept"
  fi
  die "nothing was installed, because this cannot write $RECORD"
fi
version=$("$BIN" --version)
say "Installed $version as $BIN" "$version 버전을 설치했습니다. 파일은 여기에 있습니다. $BIN"

case "$autostart" in
  on)
    "${OS}_write" ${serve_args[@]+"${serve_args[@]}"}
    record autostart "$AUTOSTART"
    ;;
  off) remove_autostart ;;
esac
if is_ours autostart "$AUTOSTART"; then
  "${OS}_stop"
  "${OS}_start"
  say "ohand serve starts at login and is starting now." \
    "ohand serve를 지금 시작합니다. 앞으로는 로그인할 때마다 저절로 시작합니다."
  "${OS}_hint"
fi

# An update leaves everything as it is, and whoever wants the autostart has an iPhone.
if [ "$setup" = no ] || [ -n "$installed" ] || is_ours autostart "$AUTOSTART"; then
  :
# The input can be this script itself, so the keyboard is asked for by its own name.
elif [ -t 1 ] && { : < /dev/tty; } 2>/dev/null; then
  rm -rf "$work"
  # The installation is done, however this ends, also with Control-C. A program that
  # this starts does not get the trap.
  trap : INT
  "$BIN" setup < /dev/tty || true
else
  echo "To connect your iPhone, run: $(printf %q "$BIN") setup"
fi
# Last, where it is still seen after a long setup.
in_path "${BIN_DIR%/}" || path_hint
exit
}
