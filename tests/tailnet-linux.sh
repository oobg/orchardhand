#!/bin/bash
# Runs the real `ohand serve` on a stand-in Tailscale interface, and tries to
# reach it from a separate "LAN computer". Changes this computer's network with
# sudo, so it is meant for CI.
set -euo pipefail
ohand=$1
ip=100.101.102.103 port=17717
url="https://$ip:$port/mcp"
log=$(mktemp)
OHAND_STATE_DIR=$(mktemp -d)
export OHAND_STATE_DIR
fail() { echo "FAILED: $*" >&2; cat "$log" >&2; exit 1; }
[ ! -e /sys/class/net/tailscale0 ] || fail "this computer has a real Tailscale"

cleanup() {
  [ -z "${server:-}" ] || kill "$server" 2>/dev/null || true
  sudo ip netns del lan 2>/dev/null || true
  sudo ip link del tailscale0 2>/dev/null || true
  rm -rf "$log" "$OHAND_STATE_DIR"
}
trap cleanup EXIT
sudo ip link add tailscale0 type dummy
sudo ip addr add "$ip/32" dev tailscale0
sudo ip link set tailscale0 up
# The LAN computer knows that this one also has the Tailscale address.
sudo ip netns add lan
sudo ip link add lan0 type veth peer name eth0 netns lan
sudo ip addr add 10.77.0.1/24 dev lan0
sudo ip link set lan0 up
sudo ip netns exec lan ip addr add 10.77.0.2/24 dev eth0
sudo ip netns exec lan ip link set eth0 up
sudo ip netns exec lan ip route add "$ip/32" via 10.77.0.1

"$ohand" serve --fake --port "$port" > "$log" 2>&1 &
server=$!
# Until it answers, which a slow computer can take a while for.
end=$((SECONDS + 30))
until [ "$(curl -sk --noproxy '*' -m 5 -o /dev/null -w '%{http_code}' "$url" || true)" = 401 ]; do
  kill -0 "$server" 2>/dev/null || fail "the server ended"
  [ "$SECONDS" -lt "$end" ] || fail "the server did not answer within 30 seconds"
  sleep 0.2
done

"$ohand" certificate save "$OHAND_STATE_DIR/ca.pem"
export CURL_CA_BUNDLE="$OHAND_STATE_DIR/ca.pem"
"$(dirname "$0")/invited.sh" "$ohand" "$url" || fail "an invited agent could not connect"
token=$("$(dirname "$0")/connect.sh" "$ohand" "$url")
call() {
  curl -s -m 5 "$url" -H "Authorization: Bearer $token" -H 'Accept: application/json, text/event-stream' \
    -H 'Content-Type: application/json' \
    -d '{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"iphone_open_app","arguments":{"app":"com.example.app"}}}' "$@"
}
code() { call -o /dev/null -w '%{http_code}' "$@" || true; }

# Read the whole response so pipefail cannot mistake an early grep exit for a failed call.
call | grep '"outcome":"sent"' > /dev/null || fail "a tailnet request did not work"
[ "$(curl -s -m 5 -o /dev/null -w '%{http_code}' "$url")" = 401 ] || fail "let someone in without a login"
[ "$(code -H 'Host: evil.example')" = 403 ] || fail "accepted a wrong Host"
[ "$(code -H 'Origin: http://evil.example')" = 403 ] || fail "accepted a wrong Origin"
for other in 127.0.0.1 10.77.0.1; do
  if curl -sk -m 5 -o /dev/null "https://$other:$port/mcp"; then fail "answers on $other"; fi
done

"$ohand" take | grep "nothing is held down" > /dev/null || fail "taking control was not confirmed"
call | grep '"outcome":"not_sent","reason":"taken_over"' > /dev/null || fail "worked while the owner had control"
if "$ohand" give <<< y; then fail "expected a terminal confirmation"; fi
"$ohand" disconnect --all
[ "$(code)" = 401 ] || fail "worked after disconnecting"
"$ohand" activity | grep 'iphone_open_app  sent' > /dev/null || fail "the activity log is wrong"
if grep -qF "$token" "$log" "$OHAND_STATE_DIR"/*; then fail "a token was written down"; fi

# 35: connected, but the server hung up before it showed a certificate. Any other
# error could mean that this test never reached the server.
result=0
sudo ip netns exec lan curl -s -m 5 -o /dev/null "$url" || result=$?
[ "$result" = 35 ] || fail "a LAN computer got result $result"
grep -q 'outside the tailnet' "$log" || fail "the refusal is not in the log"

# Losing the address ends the server.
sudo ip link del tailscale0
for _ in $(seq 45); do kill -0 "$server" 2>/dev/null || break; sleep 1; done
if kill -0 "$server" 2>/dev/null; then fail "still running without Tailscale"; fi
if wait "$server"; then fail "ended as if nothing was wrong"; fi
server=
grep -q 'lost its Tailscale address' "$log" || fail "did not say why it stopped"
echo "ok: tailnet only"
