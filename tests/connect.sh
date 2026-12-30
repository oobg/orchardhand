#!/bin/bash
# Connects to a running `ohand serve` the way an agent and its owner do, and
# prints the access token. Trusts only the certificate that ohand made.
#
#   tests/connect.sh <ohand> <https://.../mcp>
set -euo pipefail
ohand=$1 site=${2%/mcp}
back=http://127.0.0.1:50123/back
verifier=dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk # RFC 7636, appendix B
challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
"$ohand" certificate save "$tmp/ca.pem" >&2
# The certificate names no place that lists revoked ones, which curl on Windows wants.
http() { curl --ssl-revoke-best-effort -sS -m 10 --noproxy '*' --cacert "$tmp/ca.pem" "$@"; }
field() { sed -n "s/.*\"$1\":\"\([^\"]*\)\".*/\1/p"; }

client=$(http "$site/register" -H 'Content-Type: application/json' \
  -d "{\"client_name\":\"Test\",\"redirect_uris\":[\"$back\"]}" | field client_id)
page=$(http -G "$site/authorize" -d response_type=code -d "client_id=$client" \
  -d "redirect_uri=$back" -d "code_challenge=$challenge" -d code_challenge_method=S256 \
  --data-urlencode "resource=$2")
page=$(sed -n 's/.*name="page" value="\([^"]*\)".*/\1/p' <<< "$page")
# CI has no terminal. Use the one-time invitation on the same approval page.
invitation=$("$ohand" invite --text | sed -n 's/.*pre-authorized_code=//p' | tr -d '\r')
[ -n "$invitation" ]
http -o /dev/null -H "Origin: $site" -d "page=$page" --data-urlencode "invitation=$invitation" \
  "$site/authorize/invitation"
code=$(http -o /dev/null -w '%{redirect_url}' "$site/authorize/wait?page=$page" |
  sed -n 's/.*[?&]code=\([^&]*\).*/\1/p')
token=$(http "$site/token" -d grant_type=authorization_code -d "client_id=$client" \
  -d "code=$code" -d "code_verifier=$verifier" -d "redirect_uri=$back" | field access_token)
[ -n "$token" ] || { echo "could not connect" >&2; exit 1; }
echo "$token"
