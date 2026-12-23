#!/usr/bin/env bash
# Runs a real Caddy against the Portal Caddyfile template and checks the
# routes with curl: what a missing file does, what a client-side route does,
# what is cached, and that every answer (error pages too) carries the security
# headers. Only the host names, the TLS lines and the paths are changed to run
# on loopback without certificates; the routing is the template's own. A second
# run puts a stub daemon behind it, to see what reaches the browser.
#
#   deploy/caddy/test-routes.sh /path/to/caddy [Caddyfile.template]
#
# Needs GNU sed and curl (CI runs it on ubuntu). The caddy binary does not need
# the DNS module: the one line that uses it is removed.
set -euo pipefail

caddy=$(realpath "$1")
template=${2:-$(dirname "$0")/Caddyfile.template}
work=$(mktemp -d)
pid=""
cleanup() {
  [ -z "$pid" ] || kill "$pid" 2> /dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

# a small root, laid out like /srv/flynnos-portal
root="$work/srv"
mkdir -p "$root/current/_app"
echo '<!doctype html><title>app-index</title>' > "$root/current/index.html"
echo 'console.log(1)' > "$root/current/_app/real.js"
echo '{"build_id":"0123456789ab"}' > "$root/current/build.json"
echo '{"name":"app"}' > "$root/current/manifest.webmanifest"

# the template, on loopback with no certificates; `admin off` is the template's
# own, so it is not added here
sed -e '/^[[:space:]]*import tls_dns$/d' \
  -e "s#/srv/flynnos-portal/#$root/#g" \
  -e 's#auto_https disable_redirects#auto_https off#' \
  "$template" > "$work/Caddyfile"

export PORTAL_HOST=http://127.0.0.1:18088 FILES_HOST=http://127.0.0.1:18089
export VAULT_HOST=http://127.0.0.1:18090 PORTAL_UPSTREAM=127.0.0.1:9 VAULT_UPSTREAM=127.0.0.1:9
export PERISCOPE_HOOK_UPSTREAM=127.0.0.1:9
export CF_API_TOKEN=unused
"$caddy" validate --config "$work/Caddyfile" --adapter caddyfile > "$work/validate.log" 2>&1 \
  || { cat "$work/validate.log"; exit 1; }
"$caddy" run --config "$work/Caddyfile" --adapter caddyfile > "$work/caddy.log" 2>&1 &
pid=$!

base=$PORTAL_HOST
up=0
for _ in $(seq 1 50); do
  if curl -s -o /dev/null "$base/"; then up=1; break; fi
  sleep 0.2
done
[ "$up" = 1 ] || { echo "caddy did not start"; cat "$work/caddy.log"; exit 1; }

fails=0
fail() { echo "FAIL: $*"; fails=$((fails + 1)); }
pass() { echo "ok:   $*"; }
status() { curl -s -o /dev/null -w '%{http_code}' "$base$1"; }
head_of() { curl -s -D - -o /dev/null "$base$1"; }
body_of() { curl -s "$base$1"; }
# count of a header (case-insensitive), so a duplicate shows up as 2
count() { printf '%s\n' "$1" | grep -ic "^$2:" || true; }

expect_status() { # path code
  s=$(status "$1")
  if [ "$s" = "$2" ]; then pass "$1 is $2"; else fail "$1 is $s, wanted $2"; fi
}
expect_body() { # path text yes|no
  b=$(body_of "$1")
  if grep -q "$2" <<< "$b"; then got=yes; else got=no; fi
  if [ "$got" = "$3" ]; then pass "$1 body contains '$2': $3"; else fail "$1 body contains '$2': $got, wanted $3"; fi
}
expect_header() { # path header-regex yes|no
  h=$(head_of "$1")
  if grep -qi "$2" <<< "$h"; then got=yes; else got=no; fi
  if [ "$got" = "$3" ]; then pass "$1 header /$2/: $3"; else fail "$1 header /$2/: $got, wanted $3"; fi
}

# a missing file is a 404, never the app
expect_status /missing.js 404
expect_body /missing.js app-index no
expect_status /_app/missing 404
expect_status /_app/missing.js 404
expect_body /_app/missing app-index no
expect_header /_app/missing.js immutable no
# a client-side route is the app
expect_status /some/route 200
expect_body /some/route app-index yes
expect_status / 200
expect_header / 'cache-control: no-cache' yes
# a real hashed file is immutable
expect_status /_app/real.js 200
expect_header /_app/real.js 'cache-control:.*immutable' yes
# the web app manifest has its own type (FT-478), and is not the app's page
expect_status /manifest.webmanifest 200
expect_header /manifest.webmanifest 'content-type: application/manifest+json' yes
expect_body /manifest.webmanifest '"name"' yes
expect_body /manifest.webmanifest app-index no
# the Svelte trial is gone from this host (FT-453): /trial/ is just a client
# route of the app, never a separate folder with its own page rules
expect_body /trial/ app-index yes
expect_header /trial/ "content-security-policy:.*blob:" no
expect_header / "content-security-policy:.*blob:" no

# the approval page (Portal stage 11): the app, under its own stricter rules,
# never framed or cached
expect_status /approve/0a0b0c0d.0e0f1011.12131415.16171819 200
expect_body /approve/0a0b0c0d.0e0f1011.12131415.16171819 app-index yes
expect_header /approve/0a0b0c0d.0e0f1011.12131415.16171819 "content-security-policy:.*worker-src 'none'" yes
expect_header /approve/0a0b0c0d.0e0f1011.12131415.16171819 "content-security-policy:.*frame-ancestors 'none'" yes
expect_header /approve/0a0b0c0d.0e0f1011.12131415.16171819 'x-frame-options: DENY' yes
expect_header /approve/0a0b0c0d.0e0f1011.12131415.16171819 'cache-control: no-store' yes
expect_header / "content-security-policy:.*worker-src 'none'" no

# the security headers, once each, on pages and on errors
for p in / /_app/real.js /missing.js /_app/missing /manifest.webmanifest /approve/x; do
  h=$(head_of "$p")
  for name in content-security-policy x-content-type-options strict-transport-security; do
    n=$(count "$h" "$name")
    if [ "$n" = 1 ]; then pass "$p has one $name"; else fail "$p has $n $name headers"; fi
  done
done

# the proxied routes: the upstream is a closed port, so these are Caddy's own
# 502 error pages, which must carry the headers too and never be cached
for p in /api/v1/health /events; do
  expect_status "$p" 502
  h=$(head_of "$p")
  for name in content-security-policy x-content-type-options strict-transport-security; do
    n=$(count "$h" "$name")
    if [ "$n" = 1 ]; then pass "$p has one $name"; else fail "$p has $n $name headers"; fi
  done
  expect_header "$p" 'cache-control: no-store' yes
done

# the PERISCOPE webhook: the one exact path, every method, goes to its
# upstream (a closed port here, so Caddy's own 502), never to the app; a
# longer or different path is not proxied
for m in POST GET PUT DELETE; do
  s=$(curl -s -o /dev/null -w '%{http_code}' -X "$m" "$base/hooks/github")
  if [ "$s" = 502 ]; then pass "$m /hooks/github is proxied"; else fail "$m /hooks/github is $s, wanted 502"; fi
done
expect_body /hooks/github app-index no
expect_header /hooks/github 'cache-control: no-store' yes
h=$(head_of /hooks/github)
for name in content-security-policy x-content-type-options strict-transport-security; do
  n=$(count "$h" "$name")
  if [ "$n" = 1 ]; then pass "/hooks/github has one $name"; else fail "/hooks/github has $n $name headers"; fi
done
for p in /hooks/github/ /hooks/github/x /hooks/githubx /hooks; do
  s=$(status "$p")
  if [ "$s" != 502 ]; then pass "$p is not proxied ($s)"; else fail "$p is proxied"; fi
done

# no admin API (FT-1625): nothing answers on Caddy's default admin address
# while Caddy runs
if curl -s -o /dev/null http://localhost:2019/config/; then
  fail "the admin API answers"
else
  pass "the admin API is off"
fi

# the daemon's own page rules reach the browser (FT-1473). Caddy again, with a
# stub daemon behind it that sends the two policies the real one sends
blob_csp="default-src 'none'; sandbox"
approvals_csp="default-src 'none'; frame-ancestors 'none'"
app_csp=$(sed -n 's/^\theader >Content-Security-Policy "\(.*\)"$/\1/p' "$template" | head -n 1)
[ -n "$app_csp" ] || fail "no policy found under (portal_csp)"

kill "$pid"
wait "$pid" || true
pid=""
cat >> "$work/Caddyfile" << STUB

http://127.0.0.1:18091 {
	header /api/v1/blob/* Content-Security-Policy "$blob_csp"
	header /api/v1/approvals* Content-Security-Policy "$approvals_csp"
	header /api/v1/blob/thumb Cache-Control "private, max-age=3600"
	header /api/v1/health Cache-Control "max-age=60"
	respond "stub-daemon"
}
STUB
export PORTAL_UPSTREAM=127.0.0.1:18091
"$caddy" run --config "$work/Caddyfile" --adapter caddyfile > "$work/caddy.log" 2>&1 &
pid=$!
up=0
for _ in $(seq 1 50); do
  if curl -sf -o /dev/null "$base/api/v1/health"; then up=1; break; fi
  sleep 0.2
done
[ "$up" = 1 ] || { echo "caddy with the stub did not start"; cat "$work/caddy.log"; exit 1; }

# exactly this one policy: a second header or a changed value fails
expect_csp() { # path policy
  got=$(head_of "$1" | tr -d '\r' | sed -n 's/^content-security-policy: //Ip')
  if [ "$got" = "$2" ]; then pass "$1 policy is: $2"; else fail "$1 policy is '$got', wanted '$2'"; fi
}
expect_body /api/v1/blob/x stub-daemon yes
expect_csp /api/v1/blob/x "$blob_csp"
expect_csp /api/v1/approvals "$approvals_csp"
expect_csp /api/v1/approvals/x "$approvals_csp"
# where the daemon sends none, Caddy's own still applies
for p in /api/v1 /api/v1/health /api/ext/v1/x /events; do
  expect_body "$p" stub-daemon yes
  expect_csp "$p" "$app_csp"
done

# a thumbnail or PDF page keeps the daemon's own cache header (FT-1476);
# everywhere else under the API is no-store, whatever the daemon says
expect_cache() { # path value
  got=$(head_of "$1" | tr -d '\r' | sed -n 's/^cache-control: //Ip')
  if [ "$got" = "$2" ]; then pass "$1 cache is: $2"; else fail "$1 cache is '$got', wanted '$2'"; fi
}
expect_cache /api/v1/blob/thumb "private, max-age=3600"
expect_cache /api/v1/blob/x no-store
expect_cache /api/v1/health no-store
expect_cache /api/v1 no-store

if [ "$fails" -ne 0 ]; then
  echo "$fails check(s) failed"
  cat "$work/caddy.log"
  exit 1
fi
echo "all route checks passed"
