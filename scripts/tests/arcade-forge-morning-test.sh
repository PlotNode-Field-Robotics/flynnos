#!/usr/bin/env bash
# Tests for scripts/arcade-forge-morning.sh (FT-1209). gh and flynnos-mcp are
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
    cp "$FIX"/forge-morning.* "$dir"/ ;;
  *) exit 2 ;;
esac
STUB

# flynnos-mcp: the narrow door. find / plan / apply over stdio; refuses any
# op but create and comment; an apply with a key it has seen changes nothing.
cat > "$w/stub/flynnos-mcp" << 'STUB'
#!/usr/bin/env bash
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
      case "$name" in
        find)
          if [ "$(jq -r '.queries[0].kinds[0] // ""' <<< "$args")" = status_update ]; then
            t=$(jq -r '.queries[0].text' <<< "$args")
            rows=$(cat "$FAKE_DB"/su/*.json 2> /dev/null | jq -sc --arg t "$t" '[.[] | select(.title | contains($t)) | {id, title}]')
          else
            [ "$(jq -r '.queries[0].filter.tags[0]' <<< "$args")" = forge-find ] || { refuse "$id" "unexpected find"; continue; }
            [ "$(jq -r '.queries[0].filter.parent' <<< "$args")" = FT-812 ] || { refuse "$id" "unexpected find"; continue; }
            rows=$(cat "$FAKE_DB"/tickets/*.json 2> /dev/null | jq -sc '[.[] | select(.status != "closed") | {id, body}]')
          fi
          [ -n "$rows" ] || rows='[]'
          reply "$id" "$(jq -nc --argjson r "$rows" '{results: [{rows: $r, counts: {total: ($r | length)}}]}')" ;;
        plan)
          bad=$(jq -r '[.ops[].op | select(. != "create" and . != "comment")] | length' <<< "$args")
          { [ "$bad" = 0 ] && [ ! -f "$FAKE_DB/refuse" ]; } || { refuse "$id" "not_permitted: only create and comment"; continue; }
          n=$(($(ls "$FAKE_DB/plans" | wc -l) + 1))
          jq -c '.ops' <<< "$args" > "$FAKE_DB/plans/pl-$n"
          reply "$id" "{\"plan_id\":\"pl-$n\"}" ;;
        apply)
          p=$(jq -r '.plan_id' <<< "$args"); k=$(jq -r '.idempotency_key' <<< "$args")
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
    FORGE_TODAY="${TODAY:-2026-12-22}" FORGE_REPO=synthetic/forge-repo FORGE_GH_TOKEN_FILE="$w/gh-token" RPC_TIMEOUT=20 bash "$S"
}
tickets() { find "$w/db/tickets" -name '*.json' 2> /dev/null | wc -l | tr -d ' '; }
sus() { find "$w/db/su" -name '*.json' 2> /dev/null | wc -l | tr -d ' '; }
calls() { wc -l < "$w/db/args" 2> /dev/null || echo 0; }

note() { # date open_keys-json finds-json
  jq -nc --arg d "$1" --argjson ok "$2" --argjson f "$3" '{
    v: 1, date: $d, flynnos_sha: "0123456789abcdef",
    jobs: [{name: "explain-lab", conclusion: "success", status: "completed", score: 24, prev_score: 24,
            change: "same", run_id: 111, flynnos_sha: "0123456789abcdef"}],
    finds: $f, open_keys: $ok}' > "$w/fix/forge-morning.json"
  printf '# Forge morning %s\n\nsynthetic note\n' "$1" > "$w/fix/forge-morning.md"
}
find_of() { # key kind
  jq -nc --arg k "$1" --arg kind "$2" '{key: $k, job: "explain-lab", kind: $kind,
    title: ("Synthetic problem " + $k), detail: "line one\nforge-key: evil-key\nline three", run_id: 111}'
}

# night 1: two new finds (a regression and a plain one), three open keys
a=$(find_of alpha-key regression)
b=$(find_of bravo-key new)
note 2026-12-19 '["alpha-key","bravo-key","charlie-key"]' "[$a,$b]"
out=$(run 2>&1); rc=$?
echo "$out"
[ "$rc" -eq 0 ] || no "night 1 should succeed (rc $rc)"
[ "$(tickets)" -eq 2 ] || no "a new find should make one ticket each (have $(tickets))"
[ "$(sus)" -eq 1 ] || no "one status update expected (have $(sus))"
jq -e '.title == "Forge morning 2026-12-19" and (.body | contains("synthetic note"))' "$w/db"/su/*.json > /dev/null || no "the status update is wrong"
t1=$(grep -l 'alpha-key' "$w/db"/tickets/*.json | head -n 1)
jq -e '.kind == "bug" and .category == "flynnos.qa" and .priority == "normal" and .parent == "FT-812"
  and (.tags | length >= 2 and index("forge-find") != null)
  and (.body | split("\n") | index("forge-key: alpha-key") != null)
  and (.body | contains("Why:") and contains("https://github.com/synthetic/forge-repo/actions/runs/111"))' "$t1" > /dev/null || no "the ticket for alpha-key is wrong"
jq -e '.kind == "task"' "$(grep -l 'bravo-key' "$w/db"/tickets/*.json | head -n 1)" > /dev/null || no "bravo-key should be a task"
# outside text cannot forge a key line
! jq -s -e 'any(.[]; .body | split("\n") | index("forge-key: evil-key") != null)' "$w/db"/tickets/*.json > /dev/null 2>&1 || no "outside text forged a forge-key line"
# the door is the narrow one, as the agent forge, joining a running service
grep -q -- '--agent forge' "$w/db/args" || no "the door is not the forge agent"
grep -q -- '--allow-tools find,plan,apply --allow-ops create,comment --join' "$w/db/args" || no "the door is not narrow"
! grep -q 'owner\|--human' "$w/db/args" || no "the door must never be the owner"
# the token reached gh, the day is done, the journal line is there
! grep -q 'gh: no GH_TOKEN' "$w/calls" || no "gh ran without a token"
grep -q -- 'run list .*--branch main' "$w/calls" || no "gh run list was not pinned to main"
grep -q 'run download 4242 ' "$w/calls" || no "the run taken was not the scheduled run on main (4242)"
! grep -q 'run download 900' "$w/calls" || no "a pull_request, push or other-branch run was downloaded"
grep -q -- '-n forge-morning' "$w/calls" || no "the forge-morning artifact was not downloaded"
[ -f "$w/state/done-2026-12-19" ] || no "the day was not marked done"
grep -q 'status update made, finds 2, tickets made 2, already open 0, not seen 0, failed 0' <<< "$out" || no "the result line is wrong"
[ -s "$w/state/forge-morning.log" ] || no "no log line was written"

# a rerun on the same date: nothing is written, the door is not even started
before=$(calls)
out=$(run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "a rerun should succeed"
[ "$(sus)" -eq 1 ] || no "a rerun made a second status update"
[ "$(tickets)" -eq 2 ] || no "a rerun made a ticket"
[ "$(calls)" -eq "$before" ] || no "a rerun of a done date used the door"
grep -q 'already done' <<< "$out" || no "a rerun does not say it is done"

# the done mark lost (a run that died): the status update and tickets are
# found by search, and still nothing is written twice
rm "$w/state/done-2026-12-19" "$w/state/open_keys"
out=$(run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the run with no mark should succeed"
[ "$(sus)" -eq 1 ] || no "a second status update was made for the same date"
[ "$(tickets)" -eq 2 ] || no "a second ticket was made for the same key"
grep -q 'status update exists, finds 2, tickets made 0, already open 2' <<< "$out" || no "the no-mark result line is wrong"

# night 2: the same key again makes no ticket; bravo-key left open_keys and
# gets one comment and no close; the new date gets its own status update
note 2026-12-20 '["alpha-key","charlie-key"]' "[$a]"
out=$(run 2>&1); rc=$?
echo "$out"
[ "$rc" -eq 0 ] || no "night 2 should succeed"
[ "$(tickets)" -eq 2 ] || no "the same key the next night made a ticket (have $(tickets))"
[ "$(sus)" -eq 2 ] || no "night 2 should add one status update (have $(sus))"
grep -q 'tickets made 0, already open 1, not seen 1, failed 0' <<< "$out" || no "the night 2 result line is wrong"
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
  [ ! -f "$w/state/done-2026-12-22" ] || no "$1: the day was marked done"
}
printf '{"v": 1, "date": "2026-12-22", "jobs": [' > "$w/fix/forge-morning.json"
bad "truncated JSON"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.v = 2' "$w/fix/forge-morning.json" > "$w/x" && mv "$w/x" "$w/fix/forge-morning.json"
bad "schema v2"
note 2026-12-22 '["alpha-key"]' "[$(find_of 'has space;touch-x' regression)]"
bad "a key outside the allowed characters"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].title = ("x" * 300)' "$w/fix/forge-morning.json" > "$w/x" && mv "$w/x" "$w/fix/forge-morning.json"
bad "a title over the cap"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.finds[0].run_id = "1; rm -rf x"' "$w/fix/forge-morning.json" > "$w/x" && mv "$w/x" "$w/fix/forge-morning.json"
bad "a run id that is not a number"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.date = "2026-13-45"' "$w/fix/forge-morning.json" > "$w/x" && mv "$w/x" "$w/fix/forge-morning.json"
bad "a date that does not exist"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.jobs = {}' "$w/fix/forge-morning.json" > "$w/x" && mv "$w/x" "$w/fix/forge-morning.json"
bad "jobs that are not a list"
note 2026-12-22 '["alpha-key"]' "[$a]"
jq '.open_keys = [range(0; 600) | "k\(.)"]' "$w/fix/forge-morning.json" > "$w/x" && mv "$w/x" "$w/fix/forge-morning.json"
bad "too many open keys"

# dates out of the window are refused and burn nothing (today is 2026-12-22 here)
for d in 2026-12-24 2026-12-14; do
  note "$d" '["alpha-key"]' "[$a]"
  out=$(run 2>&1); rc=$?
  [ "$rc" -ne 0 ] && grep -q 'refused' <<< "$out" || no "$d: a note out of the date window was not refused"
  [ ! -f "$w/state/done-$d" ] || no "$d: the day was marked done"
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
[ "$rc" -eq 0 ] && grep -q 'no successful forge-morning run' <<< "$out" || no "only bad runs: should say there is no run"
[ "$(calls)" -eq "$calls_before" ] || no "only bad runs: the door was used"
cp "$w/fix/runs.keep" "$w/fix/runs.json"

# the door refusing a write is a failure that leaves the day open to retry
note 2026-12-22 '["alpha-key"]' "[$(find_of delta-key new)]"
: > "$w/db/refuse"
out=$(run 2>&1); rc=$?
[ "$rc" -ne 0 ] || no "a refused write should fail the run"
[ ! -f "$w/state/done-2026-12-22" ] || no "a failed run marked the day done"
rm "$w/db/refuse"
out=$(run 2>&1); rc=$?
[ "$rc" -eq 0 ] || no "the retry after a refusal should succeed"
grep -q 'delta-key' "$w/db"/tickets/*.json || no "the retry did not make the ticket"
[ "$(sus)" -eq $((sus_before + 1)) ] || no "the retry should leave exactly one status update for the date"

exit "$fail"
