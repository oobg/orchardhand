#!/bin/bash
# Logs in the way an agent with an invitation does: runs the command of the text
# as it is, and then connects with each program that this computer has. All of
# them trust only the certificate from the text.
#
#   tests/invited.sh <ohand> <https://.../mcp>
set -euo pipefail
export url=$2 token
fail() { echo "FAILED: $*" >&2; exit 1; }
text=$("$1" invite --name Invited --only see)
tmp=$(mktemp -d)
login=
trap 'rm -rf "$tmp" ${login:+"$(dirname "$login")"}' EXIT
cd "$tmp"
sed -n '/^-----BEGIN/,/^-----END/p' <<< "$text" > ohand-ca.pem
sed -n '/^(umask/,/^)/p' <<< "$text" > login.sh
export NO_PROXY='*'
said=$(sh login.sh)
login=${said#* }
[ "${said%% *}" = 200 ] || fail "the login got $said"
token=$(sed -n 's/.*"access_token":"\([^"]*\)".*/\1/p' "$login")
[ -n "$token" ] || fail "no token"
echo "ok: curl"

cat > try.py <<'END'
import json, os, ssl, sys, urllib.request
trust = ssl.create_default_context(cafile="ohand-ca.pem" if sys.argv[1] == "yes" else None)
ask = urllib.request.Request(
    os.environ["url"],
    json.dumps({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}).encode(),
    {
        "Authorization": "Bearer " + os.environ["token"],
        "Content-Type": "application/json",
        "Accept": "application/json, text/event-stream",
    },
)
try:
    print(urllib.request.urlopen(ask, context=trust, timeout=10).status)
except urllib.error.URLError as error:
    print(error)
END
cat > try.mjs <<'END'
const { url, token } = process.env;
try {
  const answer = await fetch(url, {
    method: "POST",
    headers: {
      Authorization: `Bearer ${token}`,
      "Content-Type": "application/json",
      Accept: "application/json, text/event-stream",
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
  });
  console.log(answer.status);
} catch (error) {
  console.log(`${error.cause}`);
}
END
check() { # <program> <answer with the certificate> <answer without it>
  [ "$(tr -d '\r' <<< "$2")" = 200 ] || fail "$1 got $2"
  grep -qi certificate <<< "$3" || fail "$1 without the certificate got $3"
  echo "ok: $1"
}
python=
for name in python3 python; do
  if "$name" -c '' 2>/dev/null; then python=$name; break; fi
done
if [ -n "$python" ]; then
  check "$("$python" --version)" "$("$python" try.py yes)" "$("$python" try.py no)"
else
  echo "skipped: no Python"
fi
if command -v node > /dev/null; then
  check "Node $(node --version)" "$(NODE_EXTRA_CA_CERTS=ohand-ca.pem node try.mjs)" "$(node try.mjs)"
else
  echo "skipped: no Node"
fi
