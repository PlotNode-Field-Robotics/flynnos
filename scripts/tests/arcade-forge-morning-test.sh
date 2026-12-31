#!/usr/bin/env bash
# Tests for scripts/arcade-forge-morning.sh (FT-1209, FT-1254: the hourly digest importer). gh and flynnos-mcp are
# fakes (the fake door keeps a tiny ledger in a folder and speaks the same
# JSON-RPC lines on stdio); the Forge notes are synthetic; nothing leaves the
# machine. Needs jq and GNU date. Run from the repo root:
#   bash scripts/tests/arcade-forge-morning-test.sh
set -uo pipefail
S=$PWD/scripts/arcade-forge-morning.sh
w=$(mktemp -d)
trap 'rm -rf "$w"' EXIT
fail=0
no() { echo "FAIL: $*"; fail=1; }

mkdir -p "$w/stub" "$w/fix" "$w/state" "$w/db"
# newest first: a pull_request run and a run from another branch come before the
# real scheduled run 4242 on main, and a push run on main sits between
cat > "$w/fix/runs.json" << 'JSON'
[{"databaseId": 9001, "event": "pull_request", "headBranch": "main"},
 {"databaseId": 9002, "event": "schedule", "headBranch": "evil-branch"},
 {"databaseId": 9003, "event": "push", "headBranch": "main"},
 {"databaseId": 4242, "event": "schedule", "headBranch": "main"},
 {"databaseId": 4000, "event": "workflow_dispatch", "headBranch": "main"}]
JSON
printf 'synthetic-token\n' > "$w/gh-token"

# gh: `run list` names run 4242; `run download` copies the fixture in (and
# needs the token, like the real one)
cat > "$w/stub/gh" << 'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_LOG"
[ -n "${GH_TOKEN:-}" ] || { echo "gh: no GH_TOKEN" >> "$STUB_LOG"; exit 4; }
case "$1 $2" in
  "run list")
    # like the real gh: the --branch flag filters, then --jq runs over the JSON
    while [ $# -gt 0 ]; do case "$1" in --branch) br=$2; shift 2 ;; --jq) q=$2; shift 2 ;; *) shift ;; esac; done
    [ -n "${br:-}" ] || { echo "gh: run list without --branch" >> "$STUB_LOG"; exit 5; }
    jq -c --arg b "$br" '[.[] | select(.headBranch == $b)]' "$FIX/runs.json" | jq -r "$q" ;;
  "run download")
    while [ $# -gt 0 ]; do case "$1" in -D) dir=$2; shift 2 ;; *) shift ;; esac; done
    cp "$FIX"/forge-digest.* "$FIX"/forge-daily.md "$dir"/ ;;
  *) exit 2 ;;
esac
STUB

# flynnos-mcp: the narrow door. find / plan / apply over stdio; refuses any
# op but create and comment; an apply with a key it has seen changes nothing.
cat > "$w/stub/flynnos-mcp" << 'STUB'
#!/usr/bin/env bash
if [ "$*" = --help ]; then
  if [ -f "$FAKE_DB/old" ]; then echo 'flynnos-mcp [--join]'; else echo 'flynnos-mcp [--join [--join-wait SECS]]'; fi
  exit 0
fi
echo "$*" >> "$FAKE_DB/args"
mkdir -p "$FAKE_DB/tickets" "$FAKE_DB/su" "$FAKE_DB/plans" "$FAKE_DB/keys" "$FAKE_DB/comments"
reply() { jq -nc --argjson id "$1" --argjson s "$2" \
  '{jsonrpc: "2.0", id: $id, result: {structuredContent: $s, content: [{type: "text", text: ($s | tostring)}]}}'; }
refuse() { jq -nc --argjson id "$1" --arg m "$2" \
  '{jsonrpc: "2.0", id: $id, result: {isError: true, content: [{type: "text", text: $m}]}}'; }
while IFS= read -r line; do
  method=$(jq -r '.method' <<< "$line")
  id=$(jq -c '.id' <<< "$line")
  case "$method" in
    initialize) reply "$id" '{"protocolVersion":"2025-06-18","capabilities":{},"serverInfo":{"name":"fake"}}' ;;
    tools/call)
      name=$(jq -r '.params.name' <<< "$line")
      args=$(jq -c '.params.arguments' <<< "$line")
      echo "$name $(jq -r '.session // "-"' <<< "$args")" >> "$FAKE_DB/tool_calls"
      # the freshness gate refusing once: nothing is applied
      if [ "$name" = apply ] && [ -f "$FAKE_DB/stale_once" ]; then
        rm "$FAKE_DB/stale_once"
        jq -nc --argjson id "$id" '{jsonrpc: "2.0", id: $id, result: {isError: true, structuredContent: {error: {code: "orient_required"}}, content: [{type: "text", text: "Call brief first"}]}}'
        continue
      fi
      case "$name" in
        brief) reply "$id" '{"session":"s-1-test"}' ;;
        find)
          if [ "$(jq -r '.queries[0].kinds[0] // ""' <<< "$args")" = status_update ]; then
            t=$(jq -r '.queries[0].text' <<< "$args")
            rows=$(cat "$FAKE_DB"/su/*.json 2> /dev/null | jq -sc --arg t "$t" '[.[] | select(.title | contains($t)) | {id, title}]')
            # a search that runs just before the update appears
            if [ -f "$FAKE_DB/su_hide_once" ]; then rm "$FAKE_DB/su_hide_once"; rows='[]'; fi
          else
            [ "$(jq -r '.queries[0].filter.tags[0]' <<< "$args")" = forge-find ] || { refuse "$id" "unexpected find"; continue; }
            [ "$(jq -r '.queries[0].filter.parent' <<< "$args")" = FT-812 ] || { refuse "$id" "unexpected find"; continue; }
            rows=$(cat "$FAKE_DB"/tickets/*.json 2> /dev/null | jq -sc --arg st "$(jq -r '.queries[0].state // "open"' <<< "$args")" '[.[] | select($st == "any" or .status != "closed") | {id, body}]')
          fi
          [ -n "$rows" ] || rows='[]'
          # pages of $FAKE_DB/pagesize rows (real door: 25) with a next_cursor
          # (the offset). Everything goes through files: a page can be over 100 KB.
          ps=$([ -f "$FAKE_DB/pagesize" ] && cat "$FAKE_DB/pagesize" || echo 100000)
          off=$(jq -r '.queries[0].cursor // "0"' <<< "$args")
          printf '%s' "$rows" > "$FAKE_DB/rows.tmp"
          jq -nc --argjson id "$id" --slurpfile r "$FAKE_DB/rows.tmp" --argjson x "$([ -f "$FAKE_DB/extra" ] && cat "$FAKE_DB/extra" || echo 0)" --argjson ps "$ps" --argjson off "$off" --argjson nt "$([ -f "$FAKE_DB/nototal" ] && echo true || echo false)" '
            $r[0] as $r | {jsonrpc: "2.0", id: $id, result: {structuredContent: {results: [({rows: $r[$off:$off + $ps]}
              + (if $nt then {} else {counts: {total: (($r | length) + $x)}} end)
              + (if $off + $ps < ($r | length) then {next_cursor: (($off + $ps) | tostring)} else {} end))]}}}' ;;
        plan)
          bad=$(jq -r '[.ops[].op | select(. != "create" and . != "comment")] | length' <<< "$args")
          { [ "$bad" = 0 ] && [ ! -f "$FAKE_DB/refuse" ]; } || { refuse "$id" "$([ -s "$FAKE_DB/refuse" ] && cat "$FAKE_DB/refuse" || echo 'not_permitted: only create and comment')"; continue; }
          # the real door: a plan of only comments is refused, with its problems as a JSON line
          if [ "$(jq -r 'all(.ops[]; .op == "comment")' <<< "$args")" = true ]; then
            refuse "$id" "$(printf 'Error invalid_argument: 1 problem(s); no plan was made, nothing was written\n%s' '{"error":{"code":"invalid_argument","problems":[{"code":"invalid_argument","message":"comments alone are not a plan op","path":"/ops/0/op"}]}}')"
            continue
          fi
          # the real door: a status_update body over 4000 characters is refused (FT-1441)
          if [ "$(jq -r '[.ops[] | select(.kind == "status_update") | (.fields.body // "" | length)] | max // 0' <<< "$args")" -gt 4000 ]; then
            refuse "$id" "$(printf 'Error invalid_argument: 1 problem(s)\n%s' '{"error":{"problems":[{"message":"body must be at most 4000 characters","path":"/ops/0/fields/body"}]}}')"
            continue
          fi
          if [ -f "$FAKE_DB/refuse_su" ] && [ "$(jq -r '[.ops[] | select(.kind == "status_update")] | length' <<< "$args")" -gt 0 ]; then
            refuse "$id" "not_permitted: status updates are switched off in this test"; continue
          fi
          # a subject over 80 characters is refused too
          if [ "$(jq -r '[.ops[] | select(.op == "create") | (.subject // "" | length)] | max // 0' <<< "$args")" -gt 80 ]; then
            refuse "$id" "$(printf 'Error invalid_argument: 1 problem(s)\n%s' '{"error":{"problems":[{"message":"subject is over 80 characters","path":"/ops/0/subject"}]}}')"
            continue
          fi
          n=$(($(ls "$FAKE_DB/plans" | wc -l) + 1))
          jq -c '.ops' <<< "$args" > "$FAKE_DB/plans/pl-$n"
          reply "$id" "{\"plan_id\":\"pl-$n\"}" ;;
        apply)
          p=$(jq -r '.plan_id // ""' <<< "$args"); k=$(jq -r '.idempotency_key' <<< "$args")
          # the service restarted between plan and apply: the plan is gone, nothing is written
          if [ -f "$FAKE_DB/lose_plan" ]; then
            rm "$FAKE_DB/lose_plan"
            refuse "$id" "this door applies only a plan it made itself on this connection; plan the ops first; nothing was done"; continue
          fi
          if [ -z "$p" ]; then # comments straight to apply, as the real door takes them
            [ "$(jq -r 'all(.ops[]; .op == "comment")' <<< "$args")" = true ] || { refuse "$id" "apply needs a plan_id"; continue; }
            n=$(($(ls "$FAKE_DB/plans" | wc -l) + 1)); jq -c '.ops' <<< "$args" > "$FAKE_DB/plans/pl-$n"; p=pl-$n
          fi
          if [ -f "$FAKE_DB/reused" ] && grep -qxF "$k" "$FAKE_DB/reused"; then
            refuse "$id" "Not applied (idempotency_key_reused): first_receipt rc-10453"; continue
          fi
          if [ -f "$FAKE_DB/keys/$k" ]; then reply "$id" '{"replayed":true}'; continue; fi
          : > "$FAKE_DB/keys/$k"
          while IFS= read -r op; do
            case "$(jq -r '.op' <<< "$op")" in
              create)
                n=$(($(ls "$FAKE_DB/tickets" "$FAKE_DB/su" | grep -c json) + 1000))
                if [ "$(jq -r '.kind' <<< "$op")" = status_update ]; then
                  jq -c --arg id "SU-$n" '{id: $id, title: .fields.title, body: .fields.body}' <<< "$op" > "$FAKE_DB/su/$n.json"
                else
                  jq -c --arg id "FT-$n" '. + {id: $id, status: "new"}' <<< "$op" > "$FAKE_DB/tickets/$n.json"
                fi ;;
              comment) jq -r '.id + " " + .body' <<< "$op" >> "$FAKE_DB/comments/log" ;;
            esac
          done < <(jq -c '.[]' "$FAKE_DB/plans/$p")
          # the service restarts after the write: its answer is lost, the key is spent
          if [ -f "$FAKE_DB/lose_apply" ]; then
            rm "$FAKE_DB/lose_apply"; echo "$k" >> "$FAKE_DB/reused"
            jq -nc --argjson id "$id" '{jsonrpc: "2.0", id: $id, error: {code: -32603, message: "the FlynnOS ledger service restarted while this call was in flight; it is not known if it was written"}}'
            continue
          fi
          reply "$id" '{"outcome":"applied"}' ;;
        *) refuse "$id" "not_permitted: $name" ;;
      esac ;;
  esac
done
STUB
chmod +x "$w/stub/gh" "$w/stub/flynnos-mcp"

export FIX=$w/fix FAKE_DB=$w/db STUB_LOG=$w/calls
run() {
  GH="$w/stub/gh" FLYNNOS_MCP="$w/stub/flynnos-mcp" FLYNNOS_DATA="$w/synthetic.seg" STATE_DIR="$w/state" \
    FORGE_TODAY="${TODAY:-2026-12-22}" FORGE_REPO=synthetic/forge-repo FORGE_GH_TOKEN_FILE="$w/gh-token" RPC_TIMEOUT=20 \
    FORGE_LOCAL_DATE="${LDATE:-$(jq -r '.date // empty' "$w/fix/forge-digest.json" 2> /dev/null || true)}" FORGE_LOCAL_HOUR="${LHOUR:-7}" bash "$S"
}
tickets() { find "$w/db/tickets" -name '*.json' 2> /dev/null | wc -l | tr -d ' '; }
sus() { find "$w/db/su" -name '*.json' 2> /dev/null | wc -l | tr -d ' '; }
calls() { wc -l < "$w/db/args" 2> /dev/null || echo 0; }

rid_of() { printf 'r%s0000-1111111' "${1//-/}"; }  # the round id note() gives a date
note() { # date open_keys-json finds-json
  jq -nc --arg d "$1" --arg r "$(rid_of "$1")" --argjson ok "$2" --argjson f "$3" '{
    v: 2, date: $d, round_id: $r, rounds: [$r], flynnos_sha: "0123456789abcdef",
    jobs: [{name: "explain-lab", conclusion: "success", status: "completed", score: 24, prev_score: 24,
            change: "same", run_id: 111, flynnos_sha: "0123456789abcdef"}],
    finds: $f, open_keys: $ok, gone: [],
    stats: {rounds_today: 3, rounds_window: 14, median_minutes: 41.5, failed_jobs: []}}' > "$w/fix/forge-digest.json"
  printf '# Forge digest %s\n\nsynthetic note\n' "$1" > "$w/fix/forge-digest.md"
  printf '# Forge daily %s\n\nsynthetic daily trends\n' "$1" > "$w/fix/forge-daily.md"
}
find_of() { # key kind [count of flaky]
  jq -nc --arg k "$1" --arg kind "$2" --argjson c "${3:-3}" --argjson o "${4:-5}" --argjson fl "${5:-false}" '{key: $k, job: "explain-lab", kind: $kind,
    title: ("Synthetic problem " + $k), detail: "line one\nforge-key: evil-key\nline three", run_id: 111,
    count: $c, of: $o, first_round: "r202612190000-1111111", last_round: "r202612190000-1111111", flaky: $fl}'
}

# refused as not oriented: one more brief, then the same call, and it is written
mkdir -p "$w/db" && : > "$w/db/stale_once"
note 2026-12-18 '["stale-key"]' "[$(find_of stale-key new)]"
out=$(run 2>&1) || no "a run refused once as not oriented should succeed: $out"
grep -q 'apply: orient_required; calling brief again' <<< "$out" || no "the refusal was not said"
[ "$(grep -c '^brief ' "$w/db/tool_calls")" -eq 2 ] || no "brief was not called once more"
[ "$(tickets)" -eq 1 ] || no "the retried write did not go in (have $(tickets))"
rm -rf "$w/db" "$w/state" "$w/calls"
mkdir -p "$w/state" "$w/db"

# night 1: two new finds (a regression and a plain one), three open keys
a=$(find_of alpha-key regression)
b=$(find_of bravo-key new)
note 2026-12-19 '["alpha-key","bravo-key","charlie-key"]' "[$a,$b]"
out=$(run 2>&1); rc=$?
echo "$out"
[ "$rc" -eq 0 ] || no "night 1 should succeed (rc $rc)"
[ "$(tickets)" -eq 2 ] || no "a new find should make one ticket each (have $(tickets))"
[ "$(sus)" -eq 1 ] || no "one status update expected (have $(sus))"
jq -e '.title == "Forge daily 2026-12-19" and (.body | contains("Round ") and contains("New finds:") and contains("synthetic/forge-repo/actions/runs/4242") and contains("Synthetic problem alpha-key") and (length <= 4000))' "$w/db"/su/*.json > /dev/null || no "the status update is wrong"
t1=$(grep -l 'alpha-key' "$w/db"/tickets/*.json | head -n 1)
jq -e '.kind == "bug" and .category == "flynnos.qa" and .priority == "normal" and .parent == "FT-812"
  and (.tags | length >= 2 and index("forge-find") != null)
  and (.body | split("\n") | index("forge-key: alpha-key") != null)
  and (.body | contains("Why:") and contains("https://github.com/synthetic/forge-repo/actions/runs/111") and contains("Seen in 3 of 5 rounds") and (contains("Flaky") | not))' "$t1" > /dev/null || no "the ticket for alpha-key is wrong"
jq -e '.kind == "task"' "$(grep -l 'bravo-key' "$w/db"/tickets/*.json | head -n 1)" > /dev/null || no "bravo-key should be a task"
# outside text cannot forge a key line
! jq -s -e 'any(.[]; .body | split("\n") | index("forge-key: evil-key") != null)' "$w/db"/tickets/*.json > /dev/null 2>&1 || no "outside text forged a forge-key line"
# the door is the narrow one, as the agent forge, joining a running service
grep -q -- '--agent forge' "$w/db/args" || no "the door is not the forge agent"
# one brief, and its session on every call after it
[ "$(head -n 1 "$w/db/tool_calls")" = "brief -" ] || no "brief was not the first call"
! tail -n +2 "$w/db/tool_calls" | grep -qv ' s-1-test$' || no "a call went without the session"
grep -q -- '--allow-tools brief,find,plan,apply --allow-ops create,comment --join' "$w/db/args" || no "the door is not narrow"
# a long job waits for a service that restarts (FT-1630)
grep -q -- '--join --join-wait 300$' "$w/db/args" || no "the door does not wait for a restart"
! grep -q 'owner\|--human' "$w/db/args" || no "the door must never be the owner"
# the token reached gh, the day is done, the journal line is there
! grep -q 'gh: no GH_TOKEN' "$w/calls" || no "gh ran without a token"
grep -q -- 'run list .*--branch main' "$w/calls" || no "gh run list was not pinned to main"
grep -q 'run download 4242 ' "$w/calls" || no "the run taken was not the scheduled run on main (4242)"
! grep -q 'run download 900' "$w/calls" || no "a pull_request, push or other-branch run was downloaded"
grep -q -- '-n forge-digest' "$w/calls" || no "the forge-digest artifact was not downloaded"
[ -f "$w/state/done-$(rid_of 2026-12-19)" ] || no "the digest was not marked done"
[ -f "$w/state/su-2026-12-19" ] || no "the daily status update was not marked made"
grep -q 'status update made, finds 2, tickets made 2, already ticketed 0, not seen 0, flaky marked 0, failed 0' <<< "$out" || no "the result line is wrong"
[ -s "$w/state/forge-morning.log" ] || no "no log line was written"

# a rerun on the same date: nothing is written, the door is not even started
before=$(calls)
out=$(run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "a rerun should succeed"
[ "$(sus)" -eq 1 ] || no "a rerun made a second status update"
[ "$(tickets)" -eq 2 ] || no "a rerun made a ticket"
[ "$(calls)" -eq "$before" ] || no "a rerun of a done date used the door"
grep -q 'already imported' <<< "$out" || no "a rerun does not say it is imported"

# the done mark lost (a run that died): the status update and tickets are
# found by search, and still nothing is written twice
rm "$w/state/done-$(rid_of 2026-12-19)" "$w/state/open_keys" "$w/state/filed_keys"
out=$(run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the run with no mark should succeed"
[ "$(sus)" -eq 1 ] || no "a second status update was made for the same date"
[ "$(tickets)" -eq 2 ] || no "a second ticket was made for the same key"
grep -q 'status update not due, finds 2, tickets made 0, already ticketed 2' <<< "$out" || no "the no-mark result line is wrong"

# night 2: the same key again makes no ticket; bravo-key left open_keys and
# gets one comment and no close; the new date gets its own status update
note 2026-12-20 '["alpha-key","charlie-key"]' "[$a]"
out=$(run 2>&1); rc=$?
echo "$out"
[ "$rc" -eq 0 ] || no "night 2 should succeed"
[ "$(tickets)" -eq 2 ] || no "the same key the next night made a ticket (have $(tickets))"
[ "$(sus)" -eq 2 ] || no "night 2 should add one status update (have $(sus))"
grep -q 'tickets made 0, already ticketed 1, not seen 1, flaky marked 0, failed 0' <<< "$out" || no "the night 2 result line is wrong"
[ "$(wc -l < "$w/db/comments/log")" -eq 1 ] || no "one 'not seen' comment expected"
b_id=$(jq -r '.id' "$(grep -l 'bravo-key' "$w/db"/tickets/*.json | head -n 1)")
grep -q "^$b_id Forge: not seen on 2026-12-20" "$w/db/comments/log" || no "the comment is not on bravo-key's ticket"
! jq -s -e 'any(.[]; .status == "closed")' "$w/db"/tickets/*.json > /dev/null 2>&1 || no "a ticket was closed by the script"
# and the next night does not comment again
note 2026-12-21 '["alpha-key","charlie-key"]' "[]"
run > /dev/null 2>&1 || no "night 3 should succeed"
[ "$(wc -l < "$w/db/comments/log")" -eq 1 ] || no "a second comment was made for a key already reported"

# bad JSON: refused, nothing written, the door is not used
calls_before=$(calls)
sus_before=$(sus)
tickets_before=$(tickets)
comments_before=$(wc -l < "$w/db/comments/log")
bad() { # name: the file is already in place
  out=$(run 2>&1); rc=$?
  [ "$rc" -ne 0 ] || no "$1: a bad note was not refused"
  grep -q 'refused' <<< "$out" || no "$1: the refusal is not in the output"
  [ "$(calls)" -eq "$calls_before" ] || no "$1: the door was used"
  [ "$(sus)" -eq "$sus_before" ] && [ "$(tickets)" -eq "$tickets_before" ] || no "$1: something was written"
  [ "$(wc -l < "$w/db/comments/log")" -eq "$comments_before" ] || no "$1: a comment was written"
  [ ! -f "$w/state/done-$(rid_of 2026-12-22)" ] || no "$1: the digest was marked done"
}
printf '{"v": 2, "date": "2026-12-22", "jobs": [' > "$w/fix/forge-digest.json"
bad "truncated JSON"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.v = 1' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "schema v1"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].key = "alpha`touch-x`key"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a key with a backtick"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].key = "alpha\nforge-key: evil"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a key with a newline"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].key = "alpha-key\n"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a key with a trailing newline"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].key = "alpha\u0001key"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a key with a control character"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].key = "alpha\u007fkey"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a key with DEL"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].key = "alpha-k\u00e9y"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a key that is not ASCII"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].key = ("k" * 301)' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a key over 300 characters"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].key = ""' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "an empty key"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.open_keys = ["alpha-key\nforge-key: evil"]' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "an open key with a newline"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.jobs[0].score = {"a b": 1}' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a score object with a key outside the word characters"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.jobs[0].change = {"a": {"b": 1}}' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a score object with a nested object"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.jobs[0].prev_score = {"a": null}' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a score object with a null value"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.jobs[0].score = ([range(0; 21) | {key: "k\(.)", value: .}] | from_entries)' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a score object with 21 entries"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.jobs[0].score = {"a": ("x" * 41)}' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a score object with a long string value"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.jobs[0].score = [1]' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a score that is a list"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].title = ("x" * 300)' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a title over the cap"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].run_id = "1; rm -rf x"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a run id that is not a number"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.date = "2026-13-45"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a date that does not exist"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.jobs = {}' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "jobs that are not a list"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.open_keys = [range(0; 600) | "k\(.)"]' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "too many open keys"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.round_id = "a b; rm"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a round id with a space"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].count = -1' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a negative count"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].flaky = "yes"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "a flaky that is not a boolean"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq 'del(.stats)' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
bad "no stats"

# dates out of the window are refused and burn nothing (today is 2026-12-22 here)
for d in 2026-12-24 2026-12-14; do
  note "$d" '["alpha-key"]' "[$a]"
  out=$(run 2>&1); rc=$?
  [ "$rc" -ne 0 ] && grep -q 'refused' <<< "$out" || no "$d: a note out of the date window was not refused"
  [ ! -f "$w/state/done-$(rid_of "$d")" ] || no "$d: the digest was marked done"
  [ "$(calls)" -eq "$calls_before" ] && [ "$(sus)" -eq "$sus_before" ] && [ "$(tickets)" -eq "$tickets_before" ] || no "$d: something was written"
done
# the edges are fine: one day ahead, seven days old
note 2026-12-23 '["alpha-key"]' "[]"
run > /dev/null 2>&1 || no "a note one day ahead should be accepted"
note 2026-12-15 '["alpha-key"]' "[]"
run > /dev/null 2>&1 || no "a note seven days old should be accepted"
sus_before=$(sus)

# only bad runs (a pull_request run, another branch): nothing is taken or written
cp "$w/fix/runs.json" "$w/fix/runs.keep"
echo '[{"databaseId": 9001, "event": "pull_request", "headBranch": "main"}, {"databaseId": 9002, "event": "schedule", "headBranch": "evil-branch"}]' > "$w/fix/runs.json"
calls_before=$(calls)
out=$(run 2>&1); rc=$?
[ "$rc" -eq 0 ] && grep -q 'no successful forge-round run' <<< "$out" || no "only bad runs: should say there is no run"
[ "$(calls)" -eq "$calls_before" ] || no "only bad runs: the door was used"
cp "$w/fix/runs.keep" "$w/fix/runs.json"

# the door refusing a write is a failure that leaves the day open to retry
note 2026-12-22 '["alpha-key"]' "[$(find_of delta-key new)]"
: > "$w/db/refuse"
out=$(run 2>&1); rc=$?
[ "$rc" -ne 0 ] || no "a refused write should fail the run"
[ ! -f "$w/state/done-$(rid_of 2026-12-22)" ] || no "a failed run marked the digest done"
rm "$w/db/refuse"
out=$(run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the retry after a refusal should succeed"
grep -q 'delta-key' "$w/db"/tickets/*.json || no "the retry did not make the ticket"
[ "$(sus)" -eq $((sus_before + 1)) ] || no "the retry should leave exactly one status update for the date"

# the real producer's shape (kora-proving-ground forge/morning.py): object
# scores (also an empty one), an empty sha, and finds whose keys hold '+', '::',
# spaces, parentheses and more. All synthetic.
k1='forge-scrub-redteam:leak:b64_secret+hex+bare'
k2='forge-mutant-killers:survivor:nonce.rs::NonceStore::open::FnValue::Ok(Default::default())'
# shellcheck disable=SC2016  # literal text, not an expansion
k3='forge-mutant-killers:survivor:a.rs::f<T>::BinaryOperator::&& x, *y (z) | $HOME [0] ~ #'
real_note() { # date open_keys-json finds-json
  jq -nc --arg d "$1" --argjson ok "$2" --argjson f "$3" '{
    v: 2, date: $d, round_id: ("r" + ($d | gsub("-"; "")) + "0000-1111111"), flynnos_sha: "0123456789abcdef0123456789abcdef01234567",
    open_keys: $ok, finds: $f, gone: [], stats: {rounds_today: 5, rounds_window: 14, median_minutes: null, failed_jobs: ["forge-tiny-classifier"]},
    jobs: [
      {name: "forge-scrub-redteam", conclusion: "success", status: "completed",
       score: {in_scope_leaks: 4, in_scope_cases: 8184, out_of_scope_leaks: 489},
       prev_score: {in_scope_leaks: 0, in_scope_cases: 8191, out_of_scope_leaks: 456},
       change: "worse", run_id: "50540308828", flynnos_sha: "0123456789abcdef0123456789abcdef01234567"},
      {name: "forge-mutant-killers", conclusion: "success", status: "completed",
       score: {killed_rate: 0.1818, killed: 2, tasks: 11}, prev_score: {}, change: "new",
       run_id: "50540286158", flynnos_sha: ""},
      {name: "forge-explain-lab", conclusion: "success", status: "completed",
       score: {pass_rate: 1.0, pass: 48, n: 48}, prev_score: {pass_rate: 1.0}, change: "same",
       run_id: "50540278483", flynnos_sha: "0123456789abcdef"},
      {name: "forge-tiny-classifier", conclusion: "success", status: "completed",
       score: 0.25, prev_score: "n/a", change: null, run_id: null, flynnos_sha: null}]}' > "$w/fix/forge-digest.json"
  printf '# Forge digest %s\n\nsynthetic real-shape note\n' "$1" > "$w/fix/forge-digest.md"
  printf '# Forge daily %s\n\nsynthetic real-shape daily\n' "$1" > "$w/fix/forge-daily.md"
}
rf() { # key job kind
  jq -nc --arg k "$1" --arg j "$2" --arg kind "$3" '{key: $k, job: $j, kind: $kind,
    title: "Synthetic real-shape problem", detail: "synthetic detail", run_id: "50540308828",
    count: 2, of: 9, first_round: "r202701100000-1111111", last_round: "r202701100000-1111111", flaky: false}'
}
f1=$(rf "$k1" forge-scrub-redteam leak)
f2=$(rf "$k2" forge-mutant-killers survivor)
f3=$(rf "$k3" forge-mutant-killers survivor)
# alpha-key is still open from the nights above, so it is not "dropped" here
open3=$(jq -nc --arg a "$k1" --arg b "$k2" --arg c "$k3" '["alpha-key", $a, $b, $c]')
tickets_before=$(tickets)
comments_before=$(wc -l < "$w/db/comments/log")
real_note 2027-01-10 "$open3" "[$f1,$f2,$f3]"
out=$(TODAY=2027-01-10 run 2>&1); rc=$?
echo "$out"
[ "$rc" -eq 0 ] || no "the real-shape note should be accepted (rc $rc)"
[ "$(tickets)" -eq $((tickets_before + 3)) ] || no "the real-shape note should make 3 tickets (have $(tickets), before $tickets_before)"
for k in "$k1" "$k2" "$k3"; do
  jq -s -e --arg k "$k" 'any(.[]; .body | split("\n") | index("forge-key: " + $k) != null)' "$w/db"/tickets/*.json > /dev/null || no "no ticket body carries the key: $k"
done
grep -q 'tickets made 3, already ticketed 0, not seen 0, flaky marked 0, failed 0' <<< "$out" || no "the real-shape result line is wrong"
# the done mark lost: the keys are read back from the ticket bodies, so no second ticket
rm "$w/state/done-$(rid_of 2027-01-10)" "$w/state/open_keys" "$w/state/filed_keys"
out=$(TODAY=2027-01-10 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the real-shape rerun should succeed"
[ "$(tickets)" -eq $((tickets_before + 3)) ] || no "the real-shape rerun made a second ticket for a key (have $(tickets))"
grep -q 'tickets made 0, already ticketed 3' <<< "$out" || no "the real-shape rerun result line is wrong"
# next night: k3 left open_keys, so its own ticket (and only that one) gets the comment
real_note 2027-01-11 "$(jq -nc --arg a "$k1" --arg b "$k2" '["alpha-key", $a, $b]')" "[]"
out=$(TODAY=2027-01-11 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the real-shape night 2 should succeed"
grep -q 'not seen 1, flaky marked 0, failed 0' <<< "$out" || no "the real-shape night 2 result line is wrong"
[ "$(wc -l < "$w/db/comments/log")" -eq $((comments_before + 1)) ] || no "one comment expected for the dropped key"
k3_id=$(jq -s -r --arg k "$k3" '.[] | select(.body | split("\n") | index("forge-key: " + $k) != null) | .id' "$w/db"/tickets/*.json)
grep -q "^$k3_id Forge: not seen on 2027-01-11" <<< "$(tail -n 1 "$w/db/comments/log")" || no "the comment is not on the dropped key's ticket"

# FT-1213 (1): a key with a backslash must match its own ticket. @tsv used to
# double it, so this night would have made a second ticket on the rerun.
kb='forge-synthetic:leak:path\to\file\\two'
note 2027-01-12 "$(jq -nc --arg a "$k1" --arg b "$k2" --arg c "$kb" '["alpha-key", $a, $b, $c]')" "[$(rf "$kb" forge-scrub-redteam leak)]"
tickets_before=$(tickets)
out=$(TODAY=2027-01-12 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the backslash night should succeed (rc $rc)"
[ "$(tickets)" -eq $((tickets_before + 1)) ] || no "the backslash key should make one ticket"
jq -s -e --arg k "$kb" 'any(.[]; .body | split("\n") | index("forge-key: " + $k) != null)' "$w/db"/tickets/*.json > /dev/null || no "the ticket body lost or changed the backslash key"
# FT-1213 (2): the first line of the body is a short labelled line, not the key
jq -s -e --arg k "$kb" 'any(.[]; (.body | contains("forge-key: " + $k)) and (.body | split("\n")[0] | startswith("Forge find, job ") and length < 250 and (contains($k) | not)))' "$w/db"/tickets/*.json > /dev/null || no "the first body line should be a short labelled line without the key"
rm "$w/state/done-$(rid_of 2027-01-12)" "$w/state/open_keys" "$w/state/filed_keys"
out=$(TODAY=2027-01-12 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the backslash rerun should succeed"
[ "$(tickets)" -eq $((tickets_before + 1)) ] || no "the backslash key made a second ticket on the rerun (have $(tickets))"
grep -q 'tickets made 0, already ticketed 1' <<< "$out" || no "the backslash rerun should find the key already ticketed"

# FT-1213 (3): door error text with control characters reaches the journal as
# one plain line (no escape, no newline)
note 2027-01-13 '["alpha-key"]' "[$(find_of echo-key new)]"
printf 'bad\033[31m red\nsecond\tline\\x' > "$w/db/refuse"
out=$(TODAY=2027-01-13 run 2>&1); rc=$?
[ "$rc" -ne 0 ] || no "a refused write should fail the run (control characters)"
refused=$(grep -c 'plan refused:' <<< "$out")
[ "$refused" -ge 1 ] || no "no plan refused line in the journal"
grep -q 'plan refused: bad?\[31m red?second?line\\x' <<< "$out" || no "the plan refused line is not the cleaned text"
! grep -q $'\033' <<< "$out" || no "an escape character reached the journal"
rm "$w/db/refuse"

# FT-1254: the daily status update is one per local date, from the daily hour on,
# never one per round
note 2027-01-14 '["alpha-key"]' "[]"
sus_before=$(sus)
out=$(TODAY=2027-01-14 LHOUR=5 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the early-morning run should succeed"
[ "$(sus)" -eq "$sus_before" ] || no "a status update was made before the daily hour"
grep -q 'status update not due' <<< "$out" || no "before the daily hour the status update should be 'not due'"
[ -f "$w/state/done-$(rid_of 2027-01-14)" ] || no "the digest should still be imported before the daily hour"
out=$(TODAY=2027-01-14 LHOUR=6 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the daily-hour run should succeed"
[ "$(sus)" -eq $((sus_before + 1)) ] || no "the daily status update was not made at the daily hour"
grep -q 'status update made' <<< "$out" || no "the daily status update line is wrong"
# a new digest the same local day (another round): tickets yes, a second status update never
note 2027-01-14 '["alpha-key"]' "[$(find_of round2-key new 2 6)]"
jq '.round_id = "r202701140100-2222222"' "$w/fix/forge-digest.json" > "$w/x" && mv "$w/x" "$w/fix/forge-digest.json"
tickets_before=$(tickets)
out=$(TODAY=2027-01-14 LHOUR=9 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the second round of the day should succeed"
[ "$(sus)" -eq $((sus_before + 1)) ] || no "a second status update was made for the same local date"
[ "$(tickets)" -eq $((tickets_before + 1)) ] || no "the second round's find did not make a ticket"
grep -q 'status update not due, finds 1, tickets made 1' <<< "$out" || no "the second round result line is wrong"

# FT-1254: a find seen in one round only is marked flaky in its ticket
note 2027-01-15 '["alpha-key"]' "[$(find_of flaky-key new 1 8 true)]"
tickets_before=$(tickets)
out=$(TODAY=2027-01-15 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the flaky night should succeed"
[ "$(tickets)" -eq $((tickets_before + 1)) ] || no "a flaky find should still make a ticket"
tf=$(grep -l 'flaky-key' "$w/db"/tickets/*.json | head -n 1)
jq -e '(.body | contains("Flaky:") and contains("Seen in 1 of 8 rounds")) and (.tags | index("flaky") != null)' "$tf" > /dev/null || no "the flaky ticket is not marked flaky"
! jq -e '.status == "closed"' "$tf" > /dev/null || no "a flaky ticket was closed"

# a find that turns flaky after its ticket exists: one comment, once
note 2027-01-16 '["alpha-key"]' "[$(find_of late-key new 4 5)]"
TODAY=2027-01-16 run > /dev/null 2>&1 || no "the late-key night should succeed"
comments_before=$(wc -l < "$w/db/comments/log")
note 2027-01-17 '["alpha-key"]' "[$(find_of late-key new 1 9 true)]"
out=$(TODAY=2027-01-17 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the turned-flaky night should succeed"
[ "$(wc -l < "$w/db/comments/log")" -eq $((comments_before + 1)) ] || no "one flaky comment expected"
grep -q 'now marked flaky' <<< "$(tail -n 1 "$w/db/comments/log")" || no "the flaky comment is wrong"
grep -q 'flaky marked 1, failed 0' <<< "$out" || no "the flaky result line is wrong"
note 2027-01-18 '["alpha-key"]' "[$(find_of late-key new 1 10 true)]"
TODAY=2027-01-18 run > /dev/null 2>&1 || no "the second flaky night should succeed"
[ "$(wc -l < "$w/db/comments/log")" -eq $((comments_before + 1)) ] || no "a second flaky comment was made"

# a key whose ticket was closed never makes a second ticket (found by search, not by the state file)
note 2027-01-19 '["alpha-key"]' "[$(find_of closed-key new)]"
TODAY=2027-01-19 run > /dev/null 2>&1 || no "the closed-key night should succeed"
tc=$(grep -l 'closed-key' "$w/db"/tickets/*.json | head -n 1)
jq '.status = "closed"' "$tc" > "$w/x" && mv "$w/x" "$tc"
tickets_before=$(tickets)
rm "$w/state/done-$(rid_of 2027-01-19)" "$w/state/filed_keys"
out=$(TODAY=2027-01-19 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the closed-key rerun should succeed"
[ "$(tickets)" -eq "$tickets_before" ] || no "a closed ticket's key made a second ticket"
grep -q 'tickets made 0, already ticketed 1' <<< "$out" || no "the closed-key rerun result line is wrong"
# and the same with the key state file alone (the ticket search finds nothing)
rm "$w/state/done-$(rid_of 2027-01-19)"
printf '%s\n' "$(printf '%s' closed-key | sha256sum | cut -c1-16)" > "$w/state/filed_keys"
jq '.body = "gone"' "$tc" > "$w/x" && mv "$w/x" "$tc"
out=$(TODAY=2027-01-19 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the state-file rerun should succeed"
[ "$(tickets)" -eq "$tickets_before" ] || no "a key in filed_keys made a second ticket"

# a job failing three rounds in a row arrives as a find of kind job_failing and is a bug
note 2027-01-20 '["alpha-key"]' "[$(find_of 'forge-dialect-fuzz:job_failing:streak' job_failing 3 3)]"
TODAY=2027-01-20 run > /dev/null 2>&1 || no "the job_failing night should succeed"
jq -e '.kind == "bug"' "$(grep -l 'job_failing' "$w/db"/tickets/*.json | head -n 1)" > /dev/null || no "a job_failing find should be a bug"


# more tickets than one search returns: refuse rather than risk a second ticket
note 2027-01-21 '["alpha-key"]' "[$(find_of trunc-key new)]"
tickets_before=$(tickets)
echo 5 > "$w/db/extra"
out=$(TODAY=2027-01-21 run 2>&1); rc=$?
[ "$rc" -ne 0 ] && grep -q 'search is incomplete' <<< "$out" || no "an incomplete ticket search was not refused"
[ "$(tickets)" -eq "$tickets_before" ] || no "a ticket was made after a truncated search"
rm "$w/db/extra"

# the real door gives 25 rows a page and a next_cursor: 25 + 19 tickets over two
# pages are all read, so a key with a ticket on page 2 makes no second ticket
for i in $(seq 1 44); do
  jq -nc --arg id "FT-$((2000 + i))" --arg b "forge-key: page-key-$i" '{id: $id, status: "new", body: $b}' > "$w/db/tickets/p$i.json"
done
echo 25 > "$w/db/pagesize"
note 2027-01-22 '["alpha-key"]' "[$(find_of page-key-40 new), $(find_of page-key-3 new)]"
tickets_before=$(tickets)
out=$(TODAY=2027-01-22 run 2>&1); rc=$?
echo "$out"
[ "$rc" -eq 0 ] || no "a paged search (25 + 19 rows) should succeed (rc $rc)"
[ "$(tickets)" -eq "$tickets_before" ] || no "a key on the second page made a second ticket"
grep -q 'tickets made 0, already ticketed 2' <<< "$out" || no "the paged result line is wrong"
# a search that does not add up (the total says more rows than the pages gave) is refused
note 2027-01-23 '["alpha-key"]' "[$(find_of page-key-new new)]"
tickets_before=$(tickets)
echo 3 > "$w/db/extra"
out=$(TODAY=2027-01-23 run 2>&1); rc=$?
[ "$rc" -ne 0 ] && grep -q 'search is incomplete (.* rows of .*)' <<< "$out" || no "a paged search whose rows miss the total was not refused"
[ "$(tickets)" -eq "$tickets_before" ] || no "a ticket was made after an incomplete paged search"
rm "$w/db/extra" "$w/db/pagesize"
rm -f "$w"/db/tickets/p*.json

# FT-1289 review: big bodies. 60 tickets of 5000 bytes over 3 pages (about 300 KB):
# nothing may travel as a command-line argument
for i in $(seq 1 60); do
  jq -nc --arg id "FT-$((3000 + i))" --arg b "forge-key: big-key-$i
$(head -c 5000 /dev/zero | tr '\0' x)" '{id: $id, status: "new", body: $b}' > "$w/db/tickets/b$i.json"
done
echo 25 > "$w/db/pagesize"
note 2027-01-26 '["alpha-key"]' "[$(find_of big-key-55 new), $(find_of big-key-2 new)]"
tickets_before=$(tickets)
out=$(TODAY=2027-01-26 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "60 tickets of 5000 bytes over 3 pages should succeed (rc $rc): $out"
[ "$(tickets)" -eq "$tickets_before" ] || no "a key among big bodies made a second ticket"
grep -q 'tickets made 0, already ticketed 2' <<< "$out" || no "the big-bodies result line is wrong"
rm -f "$w"/db/tickets/b*.json

# no counts.total: refused when paged, or when one page is not short; fine for one short page
for i in $(seq 1 44); do
  jq -nc --arg id "FT-$((2000 + i))" --arg b "forge-key: page-key-$i" '{id: $id, status: "new", body: $b}' > "$w/db/tickets/p$i.json"
done
echo 25 > "$w/db/pagesize"
touch "$w/db/nototal"
note 2027-01-27 '["alpha-key"]' "[$(find_of nt-key new)]"
tickets_before=$(tickets)
out=$(TODAY=2027-01-27 run 2>&1); rc=$?
[ "$rc" -ne 0 ] && grep -q 'no counts.total' <<< "$out" || no "a paged search without counts.total was not refused"
[ "$(tickets)" -eq "$tickets_before" ] || no "a ticket was made after a search without counts.total"
rm -f "$w/db/pagesize"   # 44 rows, one page, no cursor: still not short
out=$(TODAY=2027-01-27 run 2>&1); rc=$?
[ "$rc" -ne 0 ] && grep -q 'no counts.total' <<< "$out" || no "a long single page without counts.total was not refused"
rm -f "$w"/db/tickets/p*.json   # a few tickets left: one short page
out=$(TODAY=2027-01-27 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "one short page without counts.total should be accepted (rc $rc): $out"
rm -f "$w/db/nototal"

# the daily status update has its own key namespace
[ -f "$w/db/keys/forge-daily-2026-12-19" ] || no "the daily status update did not use the forge-daily-DATE key"
ls "$w/db/keys" | grep -q '^forge-su-' && no "an old forge-su- key is still used"

# a key-reused refusal with today's status update already there counts as done
note 2027-01-24 '["alpha-key"]' "[]"
printf 'forge-daily-2027-01-24\n' > "$w/db/reused"
printf '%s\n' '{"id": "SU-9", "title": "Forge daily 2027-01-24", "body": "made by another path"}' > "$w/db/su/9.json"
touch "$w/db/su_hide_once"
sus_before=$(sus)
out=$(TODAY=2027-01-24 run 2>&1); rc=$?
echo "$out"
[ "$rc" -eq 0 ] || no "a key-reused refusal with an existing status update should count as done (rc $rc)"
grep -q 'status update exists' <<< "$out" || no "the key-reused result line should say exists"
[ -f "$w/state/su-2027-01-24" ] || no "the daily mark was not set after a key-reused refusal"
[ "$(sus)" -eq "$sus_before" ] || no "a status update was made after a key-reused refusal"

# a key-reused refusal and no status update: reported clearly, run fails
note 2027-01-25 '["alpha-key"]' "[]"
printf 'forge-daily-2027-01-25\n' > "$w/db/reused"
out=$(TODAY=2027-01-25 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "a status update that cannot be written must not fail a run whose tickets went in (FT-1441)"
grep -q 'status update FAILED' <<< "$out" && grep -q 'WARNING: the status update' <<< "$out" && grep -q 'was used before and no status update titled "Forge daily 2027-01-25" exists' <<< "$out" || no "the key-reused failure was not reported clearly"
[ ! -f "$w/state/su-2027-01-25" ] || no "the daily mark was set after a failed status update"
rm -f "$w/db/reused"

# FT-1314 (importer refusals): a comment-only write goes straight to apply (the real
# door refuses a plan of only comments), and the refusal's problems reach the journal
note 2027-02-01 '["alpha-key","gone-key"]' "[$(find_of gone-key new 4 5)]"
TODAY=2027-02-01 run > /dev/null 2>&1 || no "the gone-key night should succeed"
note 2027-02-02 '["alpha-key"]' "[]"
c0=$(wc -l < "$w/db/comments/log")
out=$(TODAY=2027-02-02 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "a comment-only write (not seen) should succeed (rc $rc)"
[ "$(wc -l < "$w/db/comments/log")" -eq $((c0 + 1)) ] || no "the not-seen comment was not written"
! grep -q 'refused' <<< "$out" || no "a refusal in the not-seen night"

# the problems line: path and message of every problem, on one line
printf '%s' '{"jsonrpc":"2.0","id":1,"result":{"isError":true,"content":[{"type":"text","text":"Error invalid_argument: 2 problem(s)\n{\"error\":{\"problems\":[{\"message\":\"subject is over 80 characters\",\"path\":\"/ops/0/subject\"},{\"message\":\"body too long\",\"path\":\"/ops/0/body\"}]}}"}]}}' > "$w/reply.json"
probs=$(REPLY=$(cat "$w/reply.json") bash -c 'source <(sed -n "/^safeN()/p;/^problems()/,/^}/p" "$1"); problems' _ "$S")
[ "$probs" = '/ops/0/body: body too long; /ops/0/subject: subject is over 80 characters' ] || no "the problems line is wrong: $probs"

# a title over 80 characters: the subject is clamped to 80 on a word boundary with an ellipsis
long='forge-tiny-classifier accuracy fell from 0.2655 to 0.0 and then went on and on about the cause of this regression'
note 2027-02-03 '["alpha-key"]' "[$(jq -nc --arg t "$long" --arg k long-title-key '{key: $k, job: "explain-lab", kind: "regression", title: $t, detail: "d", run_id: 5, count: 2, of: 4, first_round: "r1", flaky: false}')]"
out=$(TODAY=2027-02-03 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "a long title should now succeed (rc $rc): $out"
sj=$(jq -r '.subject' "$(grep -l 'long-title-key' "$w/db"/tickets/*.json | head -n 1)")
[ "${#sj}" -le 80 ] && [ "${sj: -1}" = '…' ] && [[ "$sj" == 'Forge: forge-tiny-classifier accuracy fell from 0.2655 to 0.0 and then went on…' ]] || no "the long subject is wrong: $sj"
# a title of exactly the limit is kept as it is; a short one too
sh=$(printf 'x%.0s' {1..73}) # 73 + "Forge: " = 80
note 2027-02-04 '["alpha-key"]' "[$(jq -nc --arg t "$sh" --arg k exact-title-key '{key: $k, job: "explain-lab", kind: "x", title: $t, detail: "d", run_id: 5, count: 2, of: 4, first_round: "r1", flaky: false}')]"
TODAY=2027-02-04 run > /dev/null 2>&1 || no "the exact-limit title night should succeed"
[ "$(jq -r '.subject' "$(grep -l 'exact-title-key' "$w/db"/tickets/*.json | head -n 1)")" = "Forge: $sh" ] || no "a subject at the limit was changed"

# a body over its cap is clamped (the 4000-char detail plus the header)
big=$(printf 'word %.0s' {1..790})
bigkey=big-body-key-$(printf 'k%.0s' {1..250})
note 2027-02-05 '["alpha-key"]' "[$(jq -nc --arg t "$big" --arg k "$bigkey" '{key: $k, job: "explain-lab", kind: "x", title: "big", detail: $t, run_id: 5, count: 2, of: 4, first_round: "r1", flaky: false}')]"
TODAY=2027-02-05 run > /dev/null 2>&1 || no "the big body night should succeed"
bl=$(jq -r '.body | length' "$(grep -l 'big-body-key' "$w/db"/tickets/*.json | head -n 1)")
[ "$bl" -le 3800 ] && [ "$bl" -gt 3700 ] || no "the body is not clamped to 3800 ($bl)"
grep -q "forge-key: $bigkey" "$(grep -l 'big-body-key' "$w/db"/tickets/*.json | head -n 1)" || no "the clamped body lost the key line"

# FT-1441: 80 finds with long titles: the status update body stays at or under 4000
# characters, lists the new ones up to a cap, and says "and N more"
many=$(jq -nc '[range(0; 80) | {key: ("many-key-\(.)"), job: "explain-lab-with-a-long-name", kind: "regression", title: ("Synthetic problem with a very long title " + ("x" * 150) + " \(.)"), detail: "d", run_id: 5, count: 3, of: 5, first_round: "r1", flaky: false}]')
note 2027-03-01 '["alpha-key"]' "$many"
sus_before=$(sus)
out=$(TODAY=2027-03-01 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "80 finds should import (rc $rc): $out"
[ "$(sus)" -eq $((sus_before + 1)) ] || no "80 finds should make one status update"
sul=$(jq -r '.body | length' "$w/db/su/"*.json | sort -n | tail -n 1)
[ "$sul" -le 4000 ] || no "the status update body is over 4000 characters ($sul)"
sb=$(jq -r 'select(.title == "Forge daily 2027-03-01") | .body' "$w/db/su/"*.json)
grep -q 'Finds 80: new 80' <<< "$sb" || no "the status update does not count the 80 finds"
grep -q 'and 70 more (see the digest link)' <<< "$sb" || no "the status update does not cap the list"
[ "$(grep -c '^- regression' <<< "$sb")" -eq 10 ] || no "the status update should list 10 finds"
grep -q 'status update made, finds 80, tickets made 80' <<< "$out" || no "the 80-find result line is wrong"
# a worst case: the longest titles, kinds and jobs the validator allows, 100 finds
worst=$(jq -nc '[range(0; 100) | {key: ("worst-key-\(.)"), job: ("j" * 80), kind: ("k" * 40), title: ("t" * 200), detail: "d", run_id: 5, count: 99999, of: 99999, first_round: "r1", flaky: true}]')
note 2027-03-02 '["alpha-key"]' "$worst"
TODAY=2027-03-02 run > /dev/null 2>&1 || no "100 worst-case finds should import"
[ "$(jq -r 'select(.title == "Forge daily 2027-03-02") | .body | length' "$w/db/su/"*.json)" -le 4000 ] || no "the worst-case status update is over 4000 characters"

# FT-1441: a status update that cannot be written does not fail the run when the
# tickets went in; it is logged loudly and retried by the next run
note 2027-03-03 '["alpha-key"]' "[$(find_of su-fail-key new)]"
: > "$w/db/refuse_su"
out=$(TODAY=2027-03-03 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "a refused status update must not fail the run (rc $rc)"
grep -q 'su-fail-key' "$w/db"/tickets/*.json || no "the ticket was not made when the status update failed"
grep -q 'status update FAILED' <<< "$out" && grep -q 'WARNING: the status update' <<< "$out" || no "the failed status update was not logged loudly"
[ ! -f "$w/state/su-2027-03-03" ] || no "the daily mark was set after a failed status update"
[ -f "$w/state/done-$(rid_of 2027-03-03)" ] || no "the tickets went in, so the digest should be marked done"
rm "$w/db/refuse_su"
sus_before=$(sus)
out=$(TODAY=2027-03-03 run 2>&1); rc=$?
[ "$rc" -eq 0 ] && [ "$(sus)" -eq $((sus_before + 1)) ] || no "the next run should make the missing status update"

# FT-1441 review: "new" and "no longer open" mean since the last status update, not
# since the last import. A retry after a refused status update still lists the finds.
r1=$(find_of retry-key-1 regression)
r2=$(find_of retry-key-2 new)
note 2027-03-04 '["retry-key-1","retry-key-2"]' "[$r1,$r2]"
: > "$w/db/refuse_su"
out=$(TODAY=2027-03-04 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "retry night: a refused status update must not fail the run"
[ -f "$w/state/done-$(rid_of 2027-03-04)" ] || no "retry night: the digest should be done (tickets went in)"
rm "$w/db/refuse_su"
sus_before=$(sus)
out=$(TODAY=2027-03-04 run 2>&1); rc=$?
[ "$rc" -eq 0 ] && [ "$(sus)" -eq $((sus_before + 1)) ] || no "retry night: the retry did not make the status update"
sb=$(jq -r 'select(.title == "Forge daily 2027-03-04") | .body' "$w/db/su/"*.json)
grep -q 'Finds 2: new 2' <<< "$sb" && grep -q 'retry-key-1' <<< "$sb" && ! grep -q 'No new finds' <<< "$sb" || no "the retried status update lost its new finds: $sb"
grep -q 'no longer open 2\.' <<< "$sb" || no "the retried status update lost its 'no longer open' count: $sb"
# the snapshot moved on: the next day's update (same keys) has no new finds
note 2027-03-05 '["retry-key-1","retry-key-2"]' "[$r1,$r2]"
TODAY=2027-03-05 run > /dev/null 2>&1 || no "next day should succeed"
sb=$(jq -r 'select(.title == "Forge daily 2027-03-05") | .body' "$w/db/su/"*.json)
grep -q 'No new finds' <<< "$sb" && grep -q 'no longer open 0\.' <<< "$sb" || no "the next day's update should have nothing new: $sb"

# multi-byte titles (CJK and emoji): the body stays at or under 4000 characters and is valid
cjk=$(jq -nc '[range(0; 12) | {key: ("cjk-key-\(.)"), job: ("工" * 30), kind: "regression", title: (("故障😀" * 50)), detail: "d", run_id: 5, count: 3, of: 5, first_round: "r1", flaky: false}]')
note 2027-03-06 '["alpha-key"]' "$cjk"
out=$(TODAY=2027-03-06 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "multi-byte finds should import (rc $rc): $out"
sl=$(jq -r 'select(.title == "Forge daily 2027-03-06") | .body | length' "$w/db/su/"*.json)
[ -n "$sl" ] && [ "$sl" -le 4000 ] || no "the multi-byte status update body is over 4000 characters ($sl)"
jq -e 'select(.title == "Forge daily 2027-03-06") | .body | contains("故障😀") and contains("and 2 more")' "$w/db/su/"*.json > /dev/null || no "the multi-byte status update is wrong"

# an empty or corrupt open_keys or su_keys state file never breaks the status update
: > "$w/state/open_keys"
printf '\377\376{{{ not keys\n\n' > "$w/state/su_keys"
note 2027-03-07 '["alpha-key"]' "[$(find_of corrupt-a new)]"
out=$(TODAY=2027-03-07 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "corrupt su_keys: should succeed (rc $rc): $out"
jq -e 'select(.title == "Forge daily 2027-03-07") | .body | contains("corrupt-a")' "$w/db/su/"*.json > /dev/null || no "corrupt su_keys: the update should list the find"
printf '\377\376{{{ not keys\n' > "$w/state/open_keys"
: > "$w/state/su_keys"
note 2027-03-08 '["alpha-key"]' "[$(find_of corrupt-b new)]"
out=$(TODAY=2027-03-08 run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "corrupt open_keys, empty su_keys: should succeed (rc $rc): $out"
jq -e 'select(.title == "Forge daily 2027-03-08") | .body | contains("corrupt-b")' "$w/db/su/"*.json > /dev/null || no "empty su_keys: the update should list the find"

# a ticket failure and a status update failure together: exit 1, digest not done
note 2027-03-09 '["alpha-key"]' "[$(find_of both-fail new)]"
: > "$w/db/refuse"
out=$(TODAY=2027-03-09 run 2>&1); rc=$?
[ "$rc" -eq 1 ] || no "both failing should exit 1 (rc $rc)"
grep -q 'status update FAILED' <<< "$out" && grep -q 'WARNING: the status update' <<< "$out" && grep -q 'failed [1-9]' <<< "$out" || no "both failing: the result line is wrong: $out"
[ ! -f "$w/state/done-$(rid_of 2027-03-09)" ] || no "both failing: the digest was marked done"
[ ! -f "$w/state/su-2027-03-09" ] || no "both failing: the daily mark was set"
rm "$w/db/refuse"
TODAY=2027-03-09 run > /dev/null 2>&1 || no "both failing: the retry should succeed"
[ -f "$w/state/done-$(rid_of 2027-03-09)" ] || no "both failing: the retry did not finish"

# FT-1630: a restart of the service in the middle of a write. The answer lost after
# the write, or the plan lost before it: tried once more, one ticket, no failure.
# (the day's status update is already made, so the write hit is the ticket's)
note 2027-03-10 '["alpha-key"]' '[]'
TODAY=2027-03-10 run > /dev/null 2>&1 || no "restart: the first run should succeed"
for what in lose_apply lose_plan; do
  rm -f "$w/state/done-$(rid_of 2027-03-10)"
  note 2027-03-10 '["alpha-key"]' "[$(find_of "restart-$what" new)]"
  before=$(tickets)
  : > "$w/db/$what"
  out=$(TODAY=2027-03-10 run 2>&1); rc=$?
  [ ! -f "$w/db/$what" ] || no "$what: the restart was not met"
  [ "$rc" -eq 0 ] || no "$what: should succeed (rc $rc): $out"
  [ "$(tickets)" -eq "$((before + 1))" ] || no "$what: one ticket expected"
  grep -q 'trying it once more' <<< "$out" || no "$what: the second try is not in the journal"
done
# a flynnos-mcp older than --join-wait is not given the flag
: > "$w/db/old"
rm -f "$w/state/done-$(rid_of 2027-03-10)"
TODAY=2027-03-10 run > /dev/null 2>&1 || no "an older flynnos-mcp should still work"
tail -n 1 "$w/db/args" | grep -q -- '--join$' || no "an older flynnos-mcp was given --join-wait"

exit "$fail"
