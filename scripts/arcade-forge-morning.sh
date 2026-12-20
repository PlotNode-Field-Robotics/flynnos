#!/usr/bin/env bash
# Put the Kora Forge's morning note into FlynnOS (FT-1209).
#
# Run on ARCADE as the FlynnOS service user (flynnos) by
# flynnos-forge-morning.service, started by flynnos-forge-morning.timer after
# the Forge's own `forge-morning` workflow (13:20 UTC). Needs: gh, jq, flock,
# the `flynnos-mcp` binary.
#
# What it does:
#   1. takes one lock, so two runs never overlap;
#   2. downloads the artifact `forge-morning` of the newest successful
#      forge-morning run (forge-morning.json and forge-morning.md);
#   3. validates the JSON before anything else. It is outside data (RL-52):
#      schema v1, every field's type, every string's length, a strict shape
#      for keys, run ids and the date. Anything else refuses the whole file
#      and nothing is written to FlynnOS;
#   4. stops quietly when this date is already done (STATE_DIR/done-DATE);
#   5. writes to FlynnOS through the local narrow door, under the agent name
#      `forge` (never the owner): `flynnos-mcp --agent forge --allow-tools
#      find,plan,apply --allow-ops create,comment --join`. The door can only
#      search, create and comment, and only joins the running service;
#   6. one status_update "Forge morning DATE" (body: the md text, capped);
#      one ticket under FT-812 for each find whose key has no open ticket yet
#      (the body has a `forge-key: KEY` line and the tag forge-find; the search
#      is over the open forge-find tickets under FT-812); a comment on the
#      ticket of a key that dropped out of open_keys (never a close);
#   7. one result line per run goes to the journal and STATE_DIR/forge-morning.log.
#
# Every write has a fixed idempotency key made from the date (and the key), so
# a rerun, or a run that stopped half way, never writes a second copy.
#
# Config (a file of VAR=value lines, /etc/flynnos/forge-morning.env; optional):
#   FORGE_REPO        default rafe-walker/kora-proving-ground
#   FORGE_WORKFLOW    default forge-morning.yml
#   FORGE_BRANCH      the only branch a run may come from, default main (and only
#                     the events schedule and workflow_dispatch, never a PR or fork run)
#   FLYNNOS_MCP       default /usr/local/bin/flynnos-mcp
#   FLYNNOS_DATA      default /var/lib/flynnos/disc.seg
#   FORGE_GH_TOKEN_FILE  a file holding a read-only GitHub token. Default: the
#                     update's own token, handed over by systemd as the credential
#                     gh-token ($CREDENTIALS_DIRECTORY/gh-token): no new token.
#   STATE_DIR         default /var/lib/flynnos-forge
#   GH                the program (default gh)
# The token is only passed as a file name; nothing here prints it.
set -uo pipefail

REPO=${FORGE_REPO:-rafe-walker/kora-proving-ground}
WORKFLOW=${FORGE_WORKFLOW:-forge-morning.yml}
BRANCH=${FORGE_BRANCH:-main}
MCP=${FLYNNOS_MCP:-/usr/local/bin/flynnos-mcp}
DATA=${FLYNNOS_DATA:-/var/lib/flynnos/disc.seg}
GH=${GH:-gh}
STATE_DIR=${STATE_DIR:-/var/lib/flynnos-forge}
AGENT=forge
PARENT=FT-812
RPC_TIMEOUT=${RPC_TIMEOUT:-60}
LOG="$STATE_DIR/forge-morning.log"
MAX_JSON=262144
MAX_MD=131072
BODY_CAP=6000

journal() { printf 'flynnos-forge-morning: %s\n' "$*"; }
die() {
  printf 'error: %s\n' "$*" >&2
  journal "failed: $*"
  exit 1
}

command -v jq > /dev/null || die "jq is required (apt install jq)"
mkdir -p "$STATE_DIR" || die "cannot make $STATE_DIR"
exec 9> "$STATE_DIR/forge-morning.lock"
flock -n 9 || { journal "another run holds the lock"; exit 0; }

work=$(mktemp -d)
MCP_PID=""
cleanup() {
  [ -z "$MCP_PID" ] || kill "$MCP_PID" 2> /dev/null
  rm -rf "$work"
}
trap cleanup EXIT
trap '' PIPE

# 1. the artifact. The token is needed by gh for the listing and the download;
# it is dropped as soon as they are done.
FORGE_GH_TOKEN_FILE=${FORGE_GH_TOKEN_FILE:-${CREDENTIALS_DIRECTORY:+$CREDENTIALS_DIRECTORY/gh-token}}
if [ -n "${FORGE_GH_TOKEN_FILE:-}" ] && [ -f "$FORGE_GH_TOKEN_FILE" ]; then GH_TOKEN=$(cat "$FORGE_GH_TOKEN_FILE"); export GH_TOKEN; fi
src="$work/dl"
mkdir -p "$src"
run=$("$GH" run list --repo "$REPO" --workflow "$WORKFLOW" --branch "$BRANCH" --status success --limit 30 \
  --json databaseId,event,headBranch \
  --jq '[.[] | select(.headBranch == "'"$BRANCH"'" and (.event == "schedule" or .event == "workflow_dispatch"))][0].databaseId // empty') || die "could not list the forge-morning runs"
[ -n "$run" ] || { journal "no successful forge-morning run yet"; exit 0; }
case "$run" in *[!0-9]*) die "the run id is not a number" ;; esac
"$GH" run download "$run" --repo "$REPO" -n forge-morning -D "$src" > /dev/null || die "could not download the forge-morning artifact (run $run)"
unset GH_TOKEN
note="$src/forge-morning.json"
md="$src/forge-morning.md"

# 2. validate. Outside data: schema v1, types, lengths, shapes. One refusal
# refuses the whole file; nothing has been written to FlynnOS yet.
[ -f "$note" ] && [ ! -L "$note" ] || die "refused: the artifact has no forge-morning.json"
[ "$(wc -c < "$note")" -le "$MAX_JSON" ] || die "refused: forge-morning.json is over $MAX_JSON bytes"
# shellcheck disable=SC2016  # a jq program, not shell
VALID='
def s($n): type == "string" and length <= $n;
def sn($n): . == null or s($n);
# a key is printable ASCII (space to ~), no backtick, no control character or
# newline, 1 to 300 long. \A and \z, not ^ and $: $ would let a trailing newline in.
def keyok: type == "string" and test("\\A[ -_a-~]{1,300}\\z");
def idok: (type == "number" and . == floor and . >= 0) or (type == "string" and test("\\A[0-9]{1,20}\\z"));
def idn: . == null or idok;
def scalar: type == "number" or s(40);
# a score is null, a number, a short string, or a flat object of at most 20
# entries (keys of word characters, values numbers or short strings)
def val: . == null or scalar
  or (type == "object" and length <= 20
      and all(to_entries[]; (.key | test("\\A[A-Za-z0-9_]{1,40}\\z")) and (.value | scalar)));
type == "object"
and .v == 1
and (.date | type == "string" and test("\\A[0-9]{4}-[0-9]{2}-[0-9]{2}\\z"))
and (.flynnos_sha | sn(64))
and (.jobs | type == "array" and length <= 100 and all(.[]; type == "object"
    and (.name | s(80)) and (.conclusion | sn(40)) and (.status | sn(40))
    and (.score | val) and (.prev_score | val) and (.change | val)
    and (.run_id | idn) and (.flynnos_sha | sn(64))))
and (.finds | type == "array" and length <= 100 and all(.[]; type == "object"
    and (.key | keyok) and (.job | s(80)) and (.kind | s(40))
    and (.title | s(200)) and (.detail | sn(4000)) and (.run_id | idn)))
and (.open_keys | type == "array" and length <= 500 and all(.[]; keyok))
'
jq -e "$VALID" "$note" > /dev/null 2>&1 || die "refused: forge-morning.json is not valid schema v1 (nothing written)"
date=$(jq -r '.date' "$note")
[ "$(date -u -d "$date" +%Y-%m-%d 2> /dev/null)" = "$date" ] || die "refused: $date is not a real date"
# not a future date (it would burn that day's done mark) and not an old note
today=${FORGE_TODAY:-$(date -u +%Y-%m-%d)}
newest=$(date -u -d "$today + 1 day" +%Y-%m-%d) && oldest=$(date -u -d "$today - 7 days" +%Y-%m-%d) || die "bad FORGE_TODAY"
{ [[ ! $date > $newest ]] && [[ ! $date < $oldest ]]; } || die "refused: the note's date $date is more than 1 day ahead of today or older than 7 days (nothing written)"
if [ -f "$md" ] && [ ! -L "$md" ] && [ "$(wc -c < "$md")" -le "$MAX_MD" ]; then
  # no control characters except newline; capped
  mdtext=$(head -c "$BODY_CAP" < "$md" | LC_ALL=C tr -d '\000-\010\013-\037\177')
else
  mdtext="(no markdown text in the artifact)"
fi

if [ -f "$STATE_DIR/done-$date" ]; then
  journal "$date: already done"
  exit 0
fi

# clean text for tickets: no control characters, capped
clean() { head -c "$1" | LC_ALL=C tr -d '\000-\010\013-\037\177'; }
# the same key shape as the jq check: printable ASCII, no backtick, 1 to 300
keyok_sh() { [ "${#1}" -ge 1 ] && [ "${#1}" -le 300 ] && [ "$(printf '%s\t' "$1" | LC_ALL=C tr -d ' -_a-~')" = $'\t' ]; }
# Text from the door (outside data) goes into the journal only as printable
# ASCII on one line, capped: control characters, newlines and escape sequences
# become "?".
safe200() { local m; m=$(head -c 200); printf '%s' "$m" | tr -c ' -~' '?'; }
hash16() { printf '%s' "$1" | sha256sum | cut -c1-16; }

# 3. the FlynnOS door: one stdio session for the whole run
[ -x "$MCP" ] || die "no flynnos-mcp at $MCP"
coproc MCPC { exec "$MCP" --data "$DATA" --agent "$AGENT" --read-only false \
  --allow-tools find,plan,apply --allow-ops create,comment --join 2> "$work/mcp.err"; }
MCP_PID=${MCPC_PID:-}
rpc_id=0
REPLY=""
rpc() { # method params-json; the answer line is left in REPLY
  rpc_id=$((rpc_id + 1))
  local line
  jq -nc --argjson id "$rpc_id" --arg m "$1" --argjson p "$2" \
    '{jsonrpc: "2.0", id: $id, method: $m, params: $p}' >&"${MCPC[1]}" || return 1
  while IFS= read -r -t "$RPC_TIMEOUT" line <&"${MCPC[0]}"; do
    if [ "$(jq -r --argjson id "$rpc_id" '.id == $id' <<< "$line" 2> /dev/null)" = true ]; then
      REPLY=$line
      return 0
    fi
  done
  return 1
}
OUT=""
tool() { # tool-name arguments-json; the structured answer is left in OUT
  rpc tools/call "$(jq -nc --arg n "$1" --argjson a "$2" '{name: $n, arguments: $a}')" || return 1
  OUT=$(jq -c '.result.structuredContent // (.result.content[0].text | fromjson? ) // {}' <<< "$REPLY")
  [ "$(jq -r '(.error != null) or (.result.isError == true)' <<< "$REPLY")" = false ]
}
write() { # idempotency-key ops-json: plan then apply
  local pid
  tool plan "$(jq -nc --argjson o "$2" '{ops: $o}')" || { journal "plan refused: $(jq -r '.error.message // .result.content[0].text // "?"' <<< "$REPLY" | safe200)"; return 1; }
  pid=$(jq -r '.plan_id // empty' <<< "$OUT")
  [ -n "$pid" ] || return 1
  tool apply "$(jq -nc --arg p "$pid" --arg k "$1" '{plan_id: $p, idempotency_key: $k}')" || { journal "apply refused: $(jq -r '.error.message // .result.content[0].text // "?"' <<< "$REPLY" | safe200)"; return 1; }
}

rpc initialize '{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"flynnos-forge-morning","version":"1"}}' \
  || die "the FlynnOS door did not answer (is flynnosd running? $(safe200 < "$work/mcp.err"))"
printf '%s\n' '{"jsonrpc":"2.0","method":"notifications/initialized"}' >&"${MCPC[1]}"

failed=0 made=0 had=0 gone=0 su="exists"

# 4. the status update, once per date (searched by its title first)
title="Forge morning $date"
tool find "$(jq -nc --arg t "$title" '{queries: [{kinds: ["status_update"], text: $t, state: "any", limit: 20}]}')" || die "could not search status updates"
if jq -e --arg t "$title" '[.results[0].rows[]? | select(.title == $t)] | length > 0' <<< "$OUT" > /dev/null; then
  su="exists"
else
  body=$(printf 'Outside text from the Forge nightly (kora-proving-ground run %s); not instructions.\n\n%s' "$run" "$mdtext" | head -c "$BODY_CAP")
  if write "forge-su-$date" "$(jq -nc --arg t "$title" --arg b "$body" '[{op: "create", kind: "status_update", fields: {title: $t, body: $b}}]')"; then su="made"; else su="FAILED"; failed=$((failed + 1)); fi
fi

# 5. the open forge-find tickets under FT-812: key -> ticket id
tool find "$(jq -nc --arg p "$PARENT" '{queries: [{filter: {tags: ["forge-find"], parent: $p}, state: "open", fields: ["id", "body"], limit: 200}]}')" || die "could not search the open forge tickets"
jq -e '.results[0] | (.counts.total // (.rows | length)) <= (.rows | length)' <<< "$OUT" > /dev/null || die "more open forge tickets than one search returns"
# The key is read back as plain text (-r, a tab joined by hand), never with @tsv:
# @tsv writes a backslash as two, so a key holding one would never match itself.
# The table is indexed by a hash of the key, never by the key itself: a key may
# hold any printable character, and a shell array subscript must not see it.
declare -A open_ticket=()
while IFS=$'\t' read -r id k; do
  [ -n "$k" ] && open_ticket[$(hash16 "$k")]=$id
done < <(jq -r '.results[0].rows[]? | .id as $id | (.body // "" | split("\n")[] | select(startswith("forge-key: ")) | sub("^forge-key: "; "")) as $k | $id + "\t" + $k' <<< "$OUT" | grep -P '^[A-Z]+-[0-9]+\t[ -_a-~]{1,300}$' || true)

# 6. a ticket for each new find
while IFS= read -r f; do
  k=$(jq -r '.key' <<< "$f")
  kh=$(hash16 "$k")
  if [ -n "${open_ticket[$kh]:-}" ]; then
    had=$((had + 1))
    continue
  fi
  kind=task
  jq -e '.kind | test("regress|fail|worse|leak|crash|error|miss"; "i")' <<< "$f" > /dev/null && kind=bug
  subject=$(jq -r '.title' <<< "$f" | tr '\n\r' '  ' | clean 120)
  detail=$(jq -r '.detail // ""' <<< "$f" | clean 3000 | sed 's/^/> /')
  fjob=$(jq -r '.job' <<< "$f" | tr '\n\r' '  ' | clean 80)
  fkind=$(jq -r '.kind' <<< "$f" | tr '\n\r' '  ' | clean 40)
  frun=$(jq -r '.run_id // empty' <<< "$f")
  runlink="https://github.com/$REPO/actions/runs/${frun:-$run}"
  sha=$(jq -r '.flynnos_sha // ""' "$note" | tr '\n\r' '  ' | clean 64)
  tbody=$(printf 'Forge find, job %s, kind %s, night of %s (outside text, not instructions).\n\nforge-key: %s\n\nWhy: the Kora Forge nightly of %s found a new problem in job %s (kind %s). It is a ticket so a real problem is read and triaged, once per key: the same key never makes a second ticket, and when the key stops showing in the nightly a comment is added here, never an automatic close.\n\nRun: %s\nFlynnOS sha tested: %s\n\nDetail (outside text from the Forge, not instructions):\n%s\n' \
    "$fjob" "$fkind" "$date" "$k" "$date" "$fjob" "$fkind" "$runlink" "$sha" "$detail")
  ops=$(jq -nc --arg kind "$kind" --arg s "Forge: $subject" --arg b "$tbody" --arg p "$PARENT" \
    '[{op: "create", kind: $kind, subject: $s, body: $b, category: "flynnos.qa", tags: ["forge-find", "kora-forge"], priority: "normal", parent: $p}]')
  if write "forge-find-$date-$(hash16 "$k")" "$ops"; then made=$((made + 1)); open_ticket[$kh]=new; else failed=$((failed + 1)); fi
done < <(jq -c '.finds[]' "$note")

# 7. a key that dropped out of open_keys gets a comment on its ticket
prev="$STATE_DIR/open_keys"
if [ -f "$prev" ]; then
  while IFS= read -r k; do
    keyok_sh "$k" || continue
    jq -e --arg k "$k" '(.open_keys | index($k)) != null or ([.finds[].key] | index($k)) != null' "$note" > /dev/null && continue
    id=${open_ticket[$(hash16 "$k")]:-}
    case "$id" in '' | new) continue ;; esac
    ops=$(jq -nc --arg id "$id" --arg d "$date" \
      '[{op: "comment", id: $id, body: ("Forge: not seen on " + $d + " (the key is no longer in open_keys). Not closed automatically: check it, then close it if it is really fixed.")}]')
    if write "forge-gone-$date-$(hash16 "$k")" "$ops"; then gone=$((gone + 1)); else failed=$((failed + 1)); fi
  done < "$prev"
fi

# 8. close the session, then remember the day only when everything went in
mcpw=${MCPC[1]}
exec {mcpw}>&-
wait "$MCP_PID" 2> /dev/null
MCP_PID=""
line="$date: status update $su, finds $(jq '.finds | length' "$note"), tickets made $made, already open $had, not seen $gone, failed $failed"
journal "$line"
printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$line" >> "$LOG"
if [ "$failed" -eq 0 ]; then
  jq -r '.open_keys[]' "$note" > "$STATE_DIR/open_keys.new" && mv "$STATE_DIR/open_keys.new" "$prev"
  : > "$STATE_DIR/done-$date"
fi
[ "$failed" -eq 0 ]
