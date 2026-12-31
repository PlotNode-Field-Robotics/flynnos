#!/usr/bin/env bash
# Put the Kora Forge's digest into FlynnOS (FT-1209, FT-1254).
#
# Run on ARCADE as the FlynnOS service user (flynnos) by
# flynnos-forge-morning.service, started every hour by flynnos-forge-morning.timer.
# The Forge (kora-proving-ground) now runs rounds back to back and writes a digest
# after each one. Needs: gh, jq, flock, the `flynnos-mcp` binary.
#
# What it does:
#   1. takes one lock, so two runs never overlap;
#   2. downloads the artifact `forge-digest` of the newest successful forge-round
#      run (forge-digest.json, forge-digest.md and forge-daily.md);
#   3. validates the JSON before anything else. It is outside data (RL-52):
#      schema v2, every field's type, every string's length, a strict shape
#      for keys, run ids, round ids and the date. Anything else refuses the whole
#      file and nothing is written to FlynnOS;
#   4. stops quietly when this digest (its round id) is already imported and no
#      daily status update is due (STATE_DIR/done-ROUNDID);
#   5. writes to FlynnOS through the local narrow door, under the agent name
#      `forge` (never the owner): `flynnos-mcp --agent forge --allow-tools
#      brief,find,plan,apply --allow-ops create,comment --join`. The door can only
#      search, create and comment, and only joins the running service. It sends
#      the session `brief` gave on every call;
#   6. ONE status update a day, "Forge daily LOCALDATE", made by the first run at or
#      after FORGE_DAILY_HOUR local time (default 6) and never twice; never one per
#      round. Its body is a short summary built here (FT-1441): counts, the finds
#      that are new since the last status update (at most SU_LIST_MAX, then "and N more
#      (see the digest link)"), the digest link, all clamped to SU_BODY_MAX
#      characters, so it can never grow past the door's 4000-character limit as
#      finds pile up. The full detail stays in the digest. If the status update
#      cannot be written, that is logged loudly and the run still exits 0 when the
#      tickets and comments went in (the status update is retried next hour);
#   7. one ticket under FT-812 for each find whose key has never had a ticket (the
#      body has a `forge-key: KEY` line and the tag forge-find; a key is "had a
#      ticket" if any forge-find ticket under FT-812, open or closed, carries it, or
#      STATE_DIR/filed_keys lists it, so a key never makes a second ticket, even
#      after its ticket is closed). The body says how many rounds it was seen in; a
#      find seen in one round only is marked "flaky" there, and an open ticket whose
#      find turns flaky later gets one comment saying so. Never a close;
#   8. a comment on the ticket of a key that dropped out of open_keys (never a close);
#   9. one result line per run goes to the journal and STATE_DIR/forge-morning.log.
#
# The ticket searches are paged with the cursor until none is left and must add
# up to counts.total, or the run stops. The daily status update's key is
# forge-daily-LOCALDATE (not su-...: the old nightly script took those); a
# key-reused refusal counts as done when today's status update exists.
#
# Every write has a fixed idempotency key made from the round id and the key (a
# ticket's from the key alone), so a rerun, or a run that stopped half way, never
# writes a second copy.
#
# Config (a file of VAR=value lines, /etc/flynnos/forge-morning.env; optional):
#   FORGE_REPO        default rafe-walker/kora-proving-ground
#   FORGE_WORKFLOW    default forge-round.yml
#   FORGE_BRANCH      the only branch a run may come from, default main (and only
#                     the events schedule and workflow_dispatch, never a PR or fork run)
#   FORGE_DAILY_HOUR  the local hour (0-23) from which the daily status update is
#                     made, default 6
#   FLYNNOS_MCP       default /usr/local/bin/flynnos-mcp
#   FLYNNOS_DATA      default /var/lib/flynnos/disc.seg
#   FORGE_GH_TOKEN_FILE  a file holding a read-only GitHub token. Default: the
#                     update's own token, handed over by systemd as the credential
#                     gh-token ($CREDENTIALS_DIRECTORY/gh-token): no new token.
#   FORGE_JOIN_WAIT   how many seconds a FlynnOS service that restarts is waited
#                     for, default and at most 300: the unit stops a run after 10
#                     minutes. A second long wait may fail the run; a rerun is safe
#   STATE_DIR         default /var/lib/flynnos-forge
#   GH                the program (default gh)
# The token is only passed as a file name; nothing here prints it.
set -uo pipefail

REPO=${FORGE_REPO:-rafe-walker/kora-proving-ground}
WORKFLOW=${FORGE_WORKFLOW:-forge-round.yml}
BRANCH=${FORGE_BRANCH:-main}
MCP=${FLYNNOS_MCP:-/usr/local/bin/flynnos-mcp}
DATA=${FLYNNOS_DATA:-/var/lib/flynnos/disc.seg}
GH=${GH:-gh}
STATE_DIR=${STATE_DIR:-/var/lib/flynnos-forge}
AGENT=forge
PARENT=FT-812
RPC_TIMEOUT=${RPC_TIMEOUT:-60}
JOIN_WAIT=${FORGE_JOIN_WAIT:-300}
LOG="$STATE_DIR/forge-morning.log"
MAX_JSON=262144
SU_BODY_MAX=3900     # the status update body is built to at most this many characters (the door refuses over 4000)
SU_LIST_MAX=10       # the most new finds the status update lists; the rest become "and N more"
SUBJECT_MAX=80      # the most characters a ticket subject may have
TICKET_BODY_MAX=3800 # a ticket body is clamped to this many characters
FIND_PAGE=25 # the most rows one FlynnOS find page gives
DAILY_HOUR=${FORGE_DAILY_HOUR:-6}
LOCAL_DATE=${FORGE_LOCAL_DATE:-$(date +%Y-%m-%d)}
LOCAL_HOUR=${FORGE_LOCAL_HOUR:-$(date +%H)}

journal() { printf 'flynnos-forge-morning: %s\n' "$*"; }
die() {
  printf 'error: %s\n' "$*" >&2
  journal "failed: $*"
  exit 1
}

command -v jq > /dev/null || die "jq is required (apt install jq)"
[[ "$DAILY_HOUR" =~ ^[0-9]{1,2}$ ]] || die "FORGE_DAILY_HOUR must be a number 0 to 23"
[[ "$LOCAL_DATE" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}$ ]] || die "bad local date"
[[ "$LOCAL_HOUR" =~ ^[0-9]{1,2}$ ]] || die "bad local hour"
{ [[ "$JOIN_WAIT" =~ ^[0-9]{1,3}$ ]] && [ "$((10#$JOIN_WAIT))" -le 300 ]; } || die "FORGE_JOIN_WAIT must be a number of seconds, 0 to 300"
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
  --jq '[.[] | select(.headBranch == "'"$BRANCH"'" and (.event == "schedule" or .event == "workflow_dispatch"))][0].databaseId // empty') || die "could not list the forge-round runs"
[ -n "$run" ] || { journal "no successful forge-round run yet"; exit 0; }
case "$run" in *[!0-9]*) die "the run id is not a number" ;; esac
"$GH" run download "$run" --repo "$REPO" -n forge-digest -D "$src" > /dev/null || die "could not download the forge-digest artifact (run $run)"
unset GH_TOKEN
note="$src/forge-digest.json"

# 2. validate. Outside data: schema v1, types, lengths, shapes. One refusal
# refuses the whole file; nothing has been written to FlynnOS yet.
[ -f "$note" ] && [ ! -L "$note" ] || die "refused: the artifact has no forge-digest.json"
[ "$(wc -c < "$note")" -le "$MAX_JSON" ] || die "refused: forge-digest.json is over $MAX_JSON bytes"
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
def cnt: type == "number" and . == floor and . >= 0 and . <= 100000;
def ridok: type == "string" and test("\\A[0-9A-Za-z._-]{1,60}\\z");
# a score is null, a number, a short string, or a flat object of at most 20
# entries (keys of word characters, values numbers or short strings)
def val: . == null or scalar
  or (type == "object" and length <= 20
      and all(to_entries[]; (.key | test("\\A[A-Za-z0-9_]{1,40}\\z")) and (.value | scalar)));
type == "object"
and .v == 2
and (.round_id | ridok)
and (.date | type == "string" and test("\\A[0-9]{4}-[0-9]{2}-[0-9]{2}\\z"))
and (.flynnos_sha | sn(64))
and (.jobs | type == "array" and length <= 100 and all(.[]; type == "object"
    and (.name | s(80)) and (.conclusion | sn(40)) and (.status | sn(40))
    and (.score | val) and (.prev_score | val) and (.change | val)
    and (.run_id | idn) and (.flynnos_sha | sn(64))))
and (.finds | type == "array" and length <= 100 and all(.[]; type == "object"
    and (.key | keyok) and (.job | s(80)) and (.kind | s(40))
    and (.title | s(200)) and (.detail | sn(4000)) and (.run_id | idn)
    and (.count | cnt) and (.of | cnt) and (.first_round | sn(60)) and (.flaky | type == "boolean")))
and (.open_keys | type == "array" and length <= 500 and all(.[]; keyok))
and (.stats | type == "object" and (.rounds_today | cnt) and (.rounds_window | cnt)
    and (.median_minutes | . == null or type == "number")
    and (.failed_jobs | type == "array" and length <= 50 and all(.[]; s(80))))
'
jq -e "$VALID" "$note" > /dev/null 2>&1 || die "refused: forge-digest.json is not valid schema v2 (nothing written)"
date=$(jq -r '.date' "$note")
rid=$(jq -r '.round_id' "$note")
[ "$(date -u -d "$date" +%Y-%m-%d 2> /dev/null)" = "$date" ] || die "refused: $date is not a real date"
# not a future date (it would burn that day's done mark) and not an old note
today=${FORGE_TODAY:-$(date -u +%Y-%m-%d)}
newest=$(date -u -d "$today + 1 day" +%Y-%m-%d) && oldest=$(date -u -d "$today - 7 days" +%Y-%m-%d) || die "bad FORGE_TODAY"
{ [[ ! $date > $newest ]] && [[ ! $date < $oldest ]]; } || die "refused: the note's date $date is more than 1 day ahead of today or older than 7 days (nothing written)"
# the daily status update is due from DAILY_HOUR local time, once per local date
need_su=0
if [ "$((10#$LOCAL_HOUR))" -ge "$((10#$DAILY_HOUR))" ] && [ ! -f "$STATE_DIR/su-$LOCAL_DATE" ]; then need_su=1; fi
imported=0
[ -f "$STATE_DIR/done-$rid" ] && imported=1
if [ "$imported" = 1 ] && [ "$need_su" = 0 ]; then
  journal "$rid: already imported"
  exit 0
fi
find "$STATE_DIR" -maxdepth 1 -name 'done-*' -mtime +14 -delete 2> /dev/null || true

# clean text for tickets: no control characters, capped
clean() { head -c "$1" | LC_ALL=C tr -d '\000-\010\013-\037\177'; }
# the same key shape as the jq check: printable ASCII, no backtick, 1 to 300
keyok_sh() { [ "${#1}" -ge 1 ] && [ "${#1}" -le 300 ] && [ "$(printf '%s\t' "$1" | LC_ALL=C tr -d ' -_a-~')" = $'\t' ]; }
# Text from the door (outside data) goes into the journal only as printable
# ASCII on one line, capped: control characters, newlines and escape sequences
# become "?".
safeN() { local m; m=$(head -c "$1"); printf '%s' "$m" | tr -c ' -~' '?'; }
safe200() { safeN 200; }
# Clamp the text on stdin to N characters (not bytes): longer text is cut on a
# word boundary and ends in "…" (the "…" counts). No newline is added.
clamp_text() {
  jq -Rjs --argjson n "$1" '
    sub("\\s+$"; "") as $t
    | if ($t | length) <= $n then $t
      else ($t[0:($n - 1)]) as $c
        | (if ($t[($n - 1):$n] | test("\\s")) then $c else ($c | if test("\\s") then sub("\\s+\\S*$"; "") else . end) end)
        | sub("[\\s,;:.-]+$"; "") + "…"
      end'
}
hash16() { printf '%s' "$1" | sha256sum | cut -c1-16; }

# 3. the FlynnOS door: one stdio session for the whole run
[ -x "$MCP" ] || die "no flynnos-mcp at $MCP"
# A restart of the service (an update) is waited out (FT-1630). A flynnos-mcp
# older than --join-wait refuses the flag, so it is asked first.
join=(--join)
case "$("$MCP" --help < /dev/null 2> /dev/null)" in
  *--join-wait*) join+=(--join-wait "$JOIN_WAIT"); RPC_TIMEOUT=$((RPC_TIMEOUT + 10#$JOIN_WAIT)) ;;
esac
coproc MCPC { exec "$MCP" --data "$DATA" --agent "$AGENT" --read-only false \
  --allow-tools brief,find,plan,apply --allow-ops create,comment "${join[@]}" 2> "$work/mcp.err"; }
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
SESSION="" # the handle the last brief gave, sent on every other call (F-070)
call_tool() { # tool-name arguments-json; the structured answer is left in OUT
  rpc tools/call "$(jq -nc --arg n "$1" --argjson a "$2" --arg s "$SESSION" \
    '{name: $n, arguments: ($a + (if $s == "" then {} else {session: $s} end))}')" || return 1
  OUT=$(jq -c '.result.structuredContent // (.result.content[0].text | fromjson? ) // {}' <<< "$REPLY")
  [ "$(jq -r '(.error != null) or (.result.isError == true)' <<< "$REPLY")" = false ]
}
orient() { # brief, keeping the session it gives
  local s
  call_tool brief '{}' || return 1
  s=$(jq -r '.session // empty' <<< "$OUT")
  [ -z "$s" ] || SESSION=$s
}
# Refused as not oriented (nothing was applied): brief once, then the same call again.
tool() {
  call_tool "$1" "$2" && return 0
  [ "$(jq -r '.result.structuredContent.error.code // empty' <<< "$REPLY")" = orient_required ] || return 1
  journal "$1: orient_required; calling brief again"
  orient || return 1
  call_tool "$1" "$2"
}
LAST_ERR=""
# The refusal's problems (path and message), on one short line, from the door's
# last answer in REPLY: the door puts them in the error text as a JSON line
# ({"error":{"problems":[{"path":..,"message":..}]}}), or in error.data.
problems() {
  jq -r '
    def pr: (.error? // .) | (.problems? // empty) | if type == "array" then .[] else empty end
      | "\(.path? // "?"): \(.message? // .code? // "?")";
    ([.result.content[0].text? // empty | tostring | split("\n")[] | fromjson? | objects | pr]
     + [.error.data? // empty | objects | pr] + [.error? // empty | objects | pr]) | unique | join("; ")' <<< "$REPLY" 2> /dev/null | safeN 300
}
refusal() { # what: "plan" or "apply"; leaves the text in LAST_ERR, one journal line
  local pr
  LAST_ERR=$(jq -r '.error.message // .result.content[0].text // "?"' <<< "$REPLY")
  pr=$(problems)
  journal "$1 refused: $(safeN 120 <<< "$LAST_ERR")${pr:+ | problems: $pr}"
}
# A restart of the service loses a plan that is not applied yet, and may lose an
# answer. Once more then, under the same key, so nothing is written twice: "key
# reused" on that second try means that the first one was written.
write() { # idempotency-key ops-json
  write_once "$@" && return 0
  case "$LAST_ERR" in
    *"service restarted while this call was in flight"* | *"a plan it made itself on this connection"*) ;;
    *) return 1 ;;
  esac
  journal "the service restarted during a write; trying it once more"
  write_once "$@" || [[ "$LAST_ERR" == *idempotency_key_reused* ]]
}
write_once() { # idempotency-key ops-json: plan then apply; a refusal's text is left in LAST_ERR
  local pid
  LAST_ERR=""
  # A plan of only comments is refused by the door (comments are never locked and
  # have nothing to preview): the comments go straight to apply.
  if jq -e 'all(.[]; .op == "comment")' <<< "$2" > /dev/null; then
    tool apply "$(jq -nc --argjson o "$2" --arg k "$1" '{ops: $o, idempotency_key: $k}')" || { refusal apply; return 1; }
    return 0
  fi
  tool plan "$(jq -nc --argjson o "$2" '{ops: $o}')" || { refusal plan; return 1; }
  pid=$(jq -r '.plan_id // empty' <<< "$OUT")
  [ -n "$pid" ] || return 1
  tool apply "$(jq -nc --arg p "$pid" --arg k "$1" '{plan_id: $p, idempotency_key: $k}')" || { refusal apply; return 1; }
}

rpc initialize '{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"flynnos-forge-morning","version":"1"}}' \
  || die "the FlynnOS door did not answer (is flynnosd running? $(safe200 < "$work/mcp.err"))"
printf '%s\n' '{"jsonrpc":"2.0","method":"notifications/initialized"}' >&"${MCPC[1]}"
orient || journal "no session from brief; going on without one"

failed=0 made=0 had=0 gone=0 flk=0 su="not due"

# 4. the status update: one per local date (searched by its title first), never one per round
if [ "$need_su" = 1 ]; then
  title="Forge daily $LOCAL_DATE"
  su_exists() { # is there a status update with today's title?
    tool find "$(jq -nc --arg t "$title" '{queries: [{kinds: ["status_update"], text: $t, state: "any", limit: 20}]}')" || die "could not search status updates"
    jq -e --arg t "$title" '[.results[0].rows[]? | select(.title == $t)] | length > 0' <<< "$OUT" > /dev/null
  }
  su_done() { # the day's status update is there: mark it and snapshot the keys it covered
    : > "$STATE_DIR/su-$LOCAL_DATE"
    jq -r '(.open_keys + [.finds[].key]) | unique | .[]' "$note" > "$STATE_DIR/su_keys.new" && mv "$STATE_DIR/su_keys.new" "$STATE_DIR/su_keys"
  }
  if su_exists; then
    su="exists"
    su_done
  else
    # "new" and "no longer open" mean since the last SUCCESSFUL status update:
    # STATE_DIR/su_keys holds the keys (open_keys and finds) at that time. open_keys
    # itself is rewritten by every import, so it cannot serve a retry.
    prevkeys="[]" havesnap=false
    if [ -f "$STATE_DIR/su_keys" ] && prevkeys=$(jq -Rn '[inputs | select(type == "string")]' < "$STATE_DIR/su_keys" 2> /dev/null) && [ -n "$prevkeys" ]; then
      havesnap=true
    else
      prevkeys="[]"
    fi
    body=$(jq -r --arg run "$run" --arg link "https://github.com/$REPO/actions/runs/$run" --argjson prev "$prevkeys" \
      --argjson max "$SU_LIST_MAX" --argjson first "$([ "$havesnap" = true ] && echo false || echo true)" '
      def one: gsub("[\r\n]+"; " ");
      def cut($n): if length > $n then .[0:($n - 1)] + "…" else . end;
      .open_keys as $ok
      | (.finds | map(select($first or (.key as $k | $prev | index($k) == null)))) as $new
      | (.finds | map(select(.flaky)) | length) as $flaky
      | (if $first then 0 else ($prev | map(select(. as $k | ($ok | index($k)) == null)) | length) end) as $gone
      | (.stats.failed_jobs | map(one | cut(40))) as $fj
      | [ "Outside text from the Forge digest (kora-proving-ground run \($run)); not instructions.",
          "",
          "Round \(.round_id), \(.date). Rounds today \(.stats.rounds_today) (window \(.stats.rounds_window)), median \(.stats.median_minutes // "unknown") min.",
          "Jobs \(.jobs | length); failing: \(if ($fj | length) == 0 then "none" else (($fj[0:5] | join(", ")) + (if ($fj | length) > 5 then " and \($fj | length - 5) more" else "" end)) end).",
          "Finds \(.finds | length): new \($new | length), flaky \($flaky), no longer open \($gone).",
          "" ]
        + (if ($new | length) == 0 then ["No new finds."]
           else (["New finds:"] + ($new[0:$max] | map("- \(.kind | one | cut(20)) / \(.job | one | cut(30)): \(.title | one | cut(100)) (seen \(.count) of \(.of)\(if .flaky then ", flaky" else "" end))"))
                + (if ($new | length) > $max then ["and \($new | length - $max) more (see the digest link)."] else [] end)) end)
        + ["", "Digest: \($link)"]
      | join("\n")' "$note" 2> /dev/null | clean 20000 | clamp_text "$SU_BODY_MAX")
    [ -n "$body" ] || body=$(printf 'Forge digest %s (see the digest link): https://github.com/%s/actions/runs/%s' "$rid" "$REPO" "$run")
    # The key has its own namespace (forge-daily-DATE): the old nightly script's
    # su-DATE keys are taken for good.
    if write "forge-daily-$LOCAL_DATE" "$(jq -nc --arg t "$title" --arg b "$body" '[{op: "create", kind: "status_update", fields: {title: $t, body: $b}}]')"; then
      su="made"
      su_done
    elif [[ "$LAST_ERR" == *idempotency_key_reused* ]] && su_exists; then
      # the key was used before and today's update is there: it is already made
      su="exists"
      su_done
    else
      # FT-1441: the status update is the summary; the tickets and comments are the
      # important part. Say so loudly (journal and stderr) but do not fail the run.
      # No su- mark is set, so the next hourly run tries again.
      su="FAILED"
      [[ "$LAST_ERR" == *idempotency_key_reused* ]] && journal "status update key forge-daily-$LOCAL_DATE was used before and no status update titled \"$title\" exists"
      journal "WARNING: the status update \"$title\" could not be written; tickets and comments are not affected; will retry next run: $(safeN 200 <<< "$LAST_ERR")"
      printf 'warning: the status update "%s" could not be written (%s)\n' "$title" "$(safeN 200 <<< "$LAST_ERR")" >&2
    fi
  fi
fi

nfinds=$(jq '.finds | length' "$note")
if [ "$imported" = 0 ]; then

# 5. the forge-find tickets under FT-812: key -> ticket id, for open ones (to comment on)
# and for all of them (a key that ever had a ticket never makes another)
find_keys() { # state-name -> OUT holds {results: [{rows: ALL the rows}]}
  # FlynnOS find returns one page (at most 25 rows) and a next_cursor, whatever
  # limit asks for: follow the cursor until there is none, then insist that the
  # rows collected are the whole total. Anything else is a refusal. The rows
  # live in a file ($work/rows-STATE), one JSON array a page, never in a command
  # line argument (a Linux argument is capped near 128 KB; the bodies are big).
  local st=$1 cursor="" pages=0 total="" q n first=1 f="$work/rows-$1"
  : > "$f"
  while :; do
    q=$(jq -nc --arg p "$PARENT" --arg st "$st" --arg c "$cursor" \
      '{queries: [{filter: {tags: ["forge-find"], parent: $p}, state: $st, fields: ["id", "body"], limit: 200} + (if $c == "" then {} else {cursor: $c} end)]}')
    tool find "$q" || die "could not search the $st forge tickets"
    jq -c '.results[0].rows // []' <<< "$OUT" >> "$f" || die "bad $st forge ticket search answer"
    if [ "$first" = 1 ]; then total=$(jq -r '.results[0].counts.total // empty' <<< "$OUT"); first=0; fi
    cursor=$(jq -r '.results[0].next_cursor // empty' <<< "$OUT")
    [ -n "$cursor" ] || break
    pages=$((pages + 1))
    [ "$pages" -lt 100 ] || die "the $st forge ticket search did not end after 100 pages"
  done
  n=$(jq -s 'map(length) | add // 0' "$f") || die "bad $st forge ticket search answer"
  if [ -z "$total" ]; then
    # no counts.total: only one short page with no next_cursor can be taken as whole
    { [ "$pages" -eq 0 ] && [ "$n" -lt "$FIND_PAGE" ]; } || die "the $st forge ticket search gave no counts.total and is not one short page ($n rows): not running"
    total=$n
  fi
  [ "$n" = "$total" ] || die "the $st forge ticket search is incomplete ($n rows of $total): a key could be filed twice; not running"
  OUT=$(jq -sc '{results: [{rows: (map(.[]) )}]}' "$f") || die "bad $st forge ticket search answer"
}
# The key is read back as plain text (-r, a tab joined by hand), never with @tsv:
# @tsv writes a backslash as two, so a key holding one would never match itself.
# The tables are indexed by a hash of the key, never by the key itself: a key may
# hold any printable character, and a shell array subscript must not see it.
declare -A open_ticket=() filed=() flaky_marked=()
read_keys() { jq -r '.results[0].rows[]? | .id as $id | (.body // "" | split("\n")[] | select(startswith("forge-key: ")) | sub("^forge-key: "; "")) as $k | $id + "\t" + $k' <<< "$OUT" | grep -P '^[A-Z]+-[0-9]+\t[ -_a-~]{1,300}$' || true; }
find_keys open
while IFS=$'\t' read -r id k; do
  [ -n "$k" ] && open_ticket[$(hash16 "$k")]=$id
done < <(read_keys)
# every ticket ever made (closed ones too), then the keys this machine filed itself
find_keys any
while IFS=$'\t' read -r id k; do
  [ -n "$k" ] && filed[$(hash16 "$k")]=1
done < <(read_keys)
for f in filed_keys flaky_marked; do
  [ -f "$STATE_DIR/$f" ] || continue
  while IFS= read -r h; do
    [[ "$h" =~ ^[0-9a-f]{16}$ ]] || continue
    if [ "$f" = filed_keys ]; then filed[$h]=1; else flaky_marked[$h]=1; fi
  done < "$STATE_DIR/$f"
done

# 6. a ticket for each find whose key never had one
while IFS= read -r f; do
  k=$(jq -r '.key' <<< "$f")
  kh=$(hash16 "$k")
  seen=$(jq -r '"Seen in \(.count) of \(.of) rounds; first in round \(.first_round // "unknown")."' <<< "$f" | clean 200)
  isflaky=$(jq -r '.flaky' <<< "$f")
  if [ -n "${open_ticket[$kh]:-}" ] && [ "${open_ticket[$kh]}" != new ]; then
    had=$((had + 1))
    # a find that has turned flaky since its ticket was made: one comment, once
    if [ "$isflaky" = true ] && [ -z "${flaky_marked[$kh]:-}" ]; then
      ops=$(jq -nc --arg id "${open_ticket[$kh]}" --arg s "$seen" \
        '[{op: "comment", id: $id, body: ("Forge: now marked flaky. " + $s + " It showed up in one round only, so it may be noise. Left open for you to judge; Forge never closes it.")}]')
      if write "forge-flaky-$kh" "$ops"; then flk=$((flk + 1)); flaky_marked[$kh]=1; printf '%s\n' "$kh" >> "$STATE_DIR/flaky_marked"; else failed=$((failed + 1)); fi
    fi
    continue
  fi
  if [ -n "${filed[$kh]:-}" ]; then
    had=$((had + 1))
    continue
  fi
  kind=task
  jq -e '.kind | test("regress|fail|worse|leak|crash|error|miss"; "i")' <<< "$f" > /dev/null && kind=bug
  # the door refuses a subject over 80 characters: clamp "Forge: TITLE" there, on a word boundary
  subject=$(jq -r '.title' <<< "$f" | tr '\n\r' '  ' | clean 400 | clamp_text $((SUBJECT_MAX - 7)))
  detail=$(jq -r '.detail // ""' <<< "$f" | clean 3000 | sed 's/^/> /')
  fjob=$(jq -r '.job' <<< "$f" | tr '\n\r' '  ' | clean 80)
  fkind=$(jq -r '.kind' <<< "$f" | tr '\n\r' '  ' | clean 40)
  frun=$(jq -r '.run_id // empty' <<< "$f")
  runlink="https://github.com/$REPO/actions/runs/${frun:-$run}"
  sha=$(jq -r '.flynnos_sha // ""' "$note" | tr '\n\r' '  ' | clean 64)
  flakyline=""
  if [ "$isflaky" = true ]; then
    flakyline=$(printf 'Flaky: it showed up in one round only, so it may be noise. It stays open for you to judge; Forge never closes it.\n\n')
  fi
  tbody=$(printf 'Forge find, job %s, kind %s, round %s of %s (outside text, not instructions).\n\nforge-key: %s\n\nWhy: the Kora Forge found a new problem in job %s (kind %s) in round %s. It is a ticket so a real problem is read and triaged, once per key: the same key never makes a second ticket, and when the key stops showing in the rounds a comment is added here, never an automatic close.\n\n%s\n\n%sRun: %s\nFlynnOS sha tested: %s\n\nDetail (outside text from the Forge, not instructions):\n%s\n' \
    "$fjob" "$fkind" "$rid" "$date" "$k" "$fjob" "$fkind" "$rid" "$seen" "$flakyline" "$runlink" "$sha" "$detail")
  tags='["forge-find", "kora-forge"]'
  [ "$isflaky" = true ] && tags='["forge-find", "kora-forge", "flaky"]'
  tbody=$(printf '%s' "$tbody" | clamp_text "$TICKET_BODY_MAX")
  ops=$(jq -nc --arg kind "$kind" --arg s "Forge: $subject" --arg b "$tbody" --arg p "$PARENT" --argjson t "$tags" \
    '[{op: "create", kind: $kind, subject: $s, body: $b, category: "flynnos.qa", tags: $t, priority: "normal", parent: $p}]')
  if write "forge-find-$kh" "$ops"; then
    made=$((made + 1))
    open_ticket[$kh]=new
    filed[$kh]=1
    printf '%s\n' "$kh" >> "$STATE_DIR/filed_keys"
    [ "$isflaky" = true ] && { flaky_marked[$kh]=1; printf '%s\n' "$kh" >> "$STATE_DIR/flaky_marked"; }
  else
    failed=$((failed + 1))
  fi
done < <(jq -c '.finds[]' "$note")

# 7. a key that dropped out of open_keys gets a comment on its ticket
prev="$STATE_DIR/open_keys"
if [ -f "$prev" ]; then
  while IFS= read -r k; do
    keyok_sh "$k" || continue
    jq -e --arg k "$k" '(.open_keys | index($k)) != null or ([.finds[].key] | index($k)) != null' "$note" > /dev/null && continue
    id=${open_ticket[$(hash16 "$k")]:-}
    case "$id" in '' | new) continue ;; esac
    ops=$(jq -nc --arg id "$id" --arg d "$date" --arg r "$rid" \
      '[{op: "comment", id: $id, body: ("Forge: not seen on " + $d + " (round " + $r + "; the key is no longer in open_keys, so no round in the last 24 hours had it). Not closed automatically: check it, then close it if it is really fixed.")}]')
    if write "forge-gone-$rid-$(hash16 "$k")" "$ops"; then gone=$((gone + 1)); else failed=$((failed + 1)); fi
  done < "$prev"
fi

fi # imported = 0

# 8. close the session, then remember the digest only when everything went in
mcpw=${MCPC[1]}
exec {mcpw}>&-
wait "$MCP_PID" 2> /dev/null
MCP_PID=""
line="$rid: status update $su, finds $nfinds, tickets made $made, already ticketed $had, not seen $gone, flaky marked $flk, failed $failed"
journal "$line"
printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$line" >> "$LOG"
if [ "$failed" -eq 0 ] && [ "$imported" = 0 ]; then
  jq -r '.open_keys[]' "$note" > "$STATE_DIR/open_keys.new" && mv "$STATE_DIR/open_keys.new" "$prev"
  : > "$STATE_DIR/done-$rid"
fi
[ "$failed" -eq 0 ]
