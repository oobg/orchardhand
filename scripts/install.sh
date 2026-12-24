#!/bin/bash
# Install or remove ohand on macOS or Linux, for the current user only.
#
#   scripts/install.sh                        build from this checkout and install
#   scripts/install.sh --from FILE            install an ohand that is already built
#   scripts/install.sh --autostart [-- ARGS]  also run "ohand serve ARGS" at login
#   scripts/install.sh --no-autostart         install, and stop running it at login
#   scripts/install.sh --uninstall            remove ohand and its autostart
#
# Needs no administrator rights and does not change PATH. Running it again
# updates ohand and keeps the autostart as it was. OHAND_INSTALL_DIR changes
# where it goes (default: ~/.local/bin). A file in ~/.config/orchardhand records
# what was installed, and nothing else is replaced or removed.
set -euo pipefail

CONFIG=${XDG_CONFIG_HOME:-}
[[ "$CONFIG" == /* ]] || CONFIG="$HOME/.config"
RECORD="$CONFIG/orchardhand/installed"
LABEL=io.github.oobg.orchardhand
PLIST="$HOME/Library/LaunchAgents/$LABEL.plist"
LOG="$HOME/Library/Logs/orchardhand.log"
UNIT=orchardhand.service
UNIT_FILE="$CONFIG/systemd/user/$UNIT"

die() { echo "error: $*" >&2; exit 1; }
usage() { sed -n '4,8p' "$0" | cut -c3-; exit 2; }

is_ohand() { [[ "$("$1" --version 2>/dev/null)" == "ohand "* ]]; }

# --- What this script installed: one line "KIND CHECKSUM PATH" for each ------

checksum() { cksum < "$1" | tr ' ' -; }
recorded() { if [ -f "$RECORD" ]; then sed -n "s/^$1 [^ ]* //p" "$RECORD"; fi; }

# Whether FILE is there exactly as this script left it.
is_ours() {
  [ -f "$2" ] && [ ! -L "$2" ] && [ -f "$RECORD" ] &&
    grep -qxF "$1 $(checksum "$2") $2" "$RECORD"
}

# record KIND [FILE]: remember FILE, or forget what was remembered.
record() {
  local new
  mkdir -p "$(dirname "$RECORD")"
  new=$(mktemp "$RECORD.XXXXXX")
  if [ -f "$RECORD" ]; then sed "/^$1 /d" "$RECORD" > "$new"; fi
  if [ $# -gt 1 ]; then echo "$1 $(checksum "$2") $2" >> "$new"; fi
  if [ -s "$new" ]; then
    mv -f "$new" "$RECORD"
  else
    rm -f "$new" "$RECORD"
    rmdir "$(dirname "$RECORD")" 2>/dev/null || true
  fi
}

# --- Autostart on macOS: a launchd agent ------------------------------------

macos_check() { :; }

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
macos_hint() { echo "Its messages are in $LOG"; }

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
  echo "Its messages: journalctl --user -u $UNIT"
  echo "It stops when you log out. To keep it running on a server: loginctl enable-linger"
}

# -----------------------------------------------------------------------------

case "$(uname -s)" in
  Darwin) OS=macos AUTOSTART=$PLIST ;;
  Linux) OS=linux AUTOSTART=$UNIT_FILE ;;
  *) die "this script is for macOS and Linux. On Windows use scripts/install.ps1" ;;
esac
[ -z "${SUDO_USER:-}" ] || die "run this without sudo: it installs for the current user only"

action=install from='' autostart=keep
serve_args=()
while [ $# -gt 0 ]; do
  case "$1" in
    --from) [ $# -ge 2 ] || usage; from=$2; shift ;;
    --autostart) autostart=on ;;
    --no-autostart) autostart=off ;;
    --uninstall) action=uninstall ;;
    --) shift; serve_args=("$@"); break ;;
    *) usage ;;
  esac
  shift
done
[ ${#serve_args[@]} -eq 0 ] || [ "$autostart" = on ] || usage
for arg in ${serve_args[@]+"${serve_args[@]}"}; do
  [[ "$arg" != *$'\n'* ]] || die "an argument contains a line break"
done

installed=$(recorded program)
BIN_DIR=${OHAND_INSTALL_DIR:-}
if [ -z "$BIN_DIR" ]; then
  if [ -n "$installed" ]; then BIN_DIR=$(dirname "$installed"); else BIN_DIR="$HOME/.local/bin"; fi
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

if [ "$autostart" = on ]; then
  ! foreign_autostart ||
    die "$AUTOSTART was not made by this script, or was changed since. Move it away first"
  "${OS}_check"
fi
if [ -z "$from" ]; then
  repo=$(cd "$(dirname "$0")/.." && pwd)
  command -v cargo >/dev/null ||
    die "building needs Rust (https://rustup.rs). To install a built ohand use --from FILE"
  cargo build --release --locked --manifest-path "$repo/Cargo.toml" --target-dir "$repo/target"
  from="$repo/target/release/ohand"
fi
[ -f "$from" ] || die "there is no file $from"

# Copy, check, then swap in one step: a running ohand keeps its old file, and a
# failure leaves the old version in place.
mkdir -p "$BIN_DIR"
new=$(mktemp "$BIN_DIR/.ohand.XXXXXX")
trap 'rm -f "$new"' EXIT
cp "$from" "$new"
chmod 755 "$new"
is_ohand "$new" || die "$from does not run on this computer"
if [ "$autostart" = on ]; then
  # Finds mistakes now instead of in a log at the next login.
  "$new" serve ${serve_args[@]+"${serve_args[@]}"} --help >/dev/null ||
    die "ohand serve does not accept these arguments"
fi
mv -f "$new" "$BIN"
record program "$BIN"
echo "Installed $("$BIN" --version) as $BIN"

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
  echo "ohand serve starts at login and is starting now."
  "${OS}_hint"
fi
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "To run it by name, add $BIN_DIR to your PATH." ;;
esac
