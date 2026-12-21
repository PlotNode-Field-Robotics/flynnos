#!/bin/bash
# ARCADE twin driver (arm64 runner): starts several twin containers IN PARALLEL on
# one runner, each with its own job, each capped like ARCADE (2 GB, no swap beyond
# it) with the runner's CPUs split fairly. Shell, not Rust: it only orchestrates
# `docker run`.
# Env: TWINS (space list of a b c d), BASE (trixie|bookworm), IMG_trixie,
#      IMG_bookworm (built images), BIN_DIR (release/deps/, release/ and soak), OUT (result dir),
#      BUDGET_KB (per-case RSS budget), SOAK_SECONDS, LEG (label for the summary).
set -u
: "${TWINS:?}" "${BASE:?}" "${IMG_trixie:?}" "${IMG_bookworm:?}" "${BIN_DIR:?}" "${OUT:?}"
: "${BUDGET_KB:=262144}" "${LEG:=leg}" "${SOAK_SECONDS:=120}"
here=$(cd "$(dirname "$0")" && pwd)
# Tests bake in absolute paths from the bookworm build (CARGO_MANIFEST_DIR under /src,
# CARGO_BIN_EXE_* under /tmp/target/release): present both inside the twin, read-only.
: "${SRC_DIR:=$(cd "$here/.." && pwd)}"
n=$(wc -w <<<"$TWINS")
CPUS_EACH=${CPUS_EACH:-$(awk -v n="$n" 'BEGIN{printf "%.2f", 4/n}')}
mkdir -p "$OUT"

. "$here/parse-res.sh"

img() { [ "$1" = bookworm ] && echo "$IMG_bookworm" || echo "$IMG_trixie"; }
job_of() { case $1 in a) echo "smoke.sh";; b) echo "soak.sh";; c) echo "pressure.sh";; d) echo "kill9.sh";; esac; }

# The twin's user has no entry in the image's /etc/passwd, and ssh and ssh-keygen
# refuse to run as a uid with no name: give the runner's uid one (read-only).
printf 'root:x:0:0:root:/root:/bin/sh\ntwin:x:%s:%s:twin:/tmp:/bin/sh\n' "$(id -u)" "$(id -g)" >"$OUT/passwd"

run_twin() { # twin letter
  local t=$1 d="$OUT/twin-$1" s
  mkdir -p "$d"
  s=$(date +%s.%N)
  # /tmp is exec: tests write and run fake worker scripts there (docker tmpfs is noexec by default).
  # Fair CPU split; memory identical to ARCADE; no network; read-only root.
  # Not root: the tests are written for a normal user (CI runs them as one). As
  # root, `flynnos apply` refuses to run without the ledger and a login uid, the
  # root-only tests skip and others take other paths. The runner's own uid also
  # owns the mounted /out, so the twin can write its results.
  docker run --rm -i --name "twin-$t" --user "$(id -u):$(id -g)" -e HOME=/tmp --memory 2g --memory-swap 2g --cpus "$CPUS_EACH" \
    --network none --pids-limit 256 --read-only --tmpfs /tmp:rw,exec,size=256m \
    -v "$OUT/passwd:/etc/passwd:ro" \
    -e SOAK_SECONDS="$SOAK_SECONDS" \
    -v "$BIN_DIR:/opt/bin:ro" -v "$here:/twin:ro" \
    -v "$SRC_DIR:/src:ro" -v "$BIN_DIR/release:/tmp/target/release:ro" -v "$d:/out" \
    --tmpfs /tmp/target/tmp:rw,exec,size=64m \
    "$(img "$BASE")" "/twin/$(job_of "$t")" >"$d/job.log" 2>&1
  echo $? >"$d/job.rc"
  echo "base=$BASE cpus=$CPUS_EACH wall=$(awk -v s="$s" -v e="$(date +%s.%N)" 'BEGIN{printf "%.1f", e-s}')s" >"$d/meta"
}
start=$(date +%s)
for t in $TWINS; do run_twin "$t" & done
wait
total=$(( $(date +%s) - start ))

fail=0
{
  echo "## ARCADE twins: $LEG ($n twins in parallel, ${total}s wall, 2 GB each, $CPUS_EACH cpus each, RSS budget $BUDGET_KB KB)"
  echo '| twin | job | base | case | rc (want) | peak RSS KB | elapsed | verdict |'
  echo '|---|---|---|---|---|---|---|---|'
} >"$OUT/summary.md"
for t in $TWINS; do
  d="$OUT/twin-$t"
  . "$d/meta"
  [ "$(cat "$d/job.rc" 2>/dev/null)" = 0 ] || { echo "| $t | $(job_of "$t") | $base | (container) | | | | FAIL container rc $(cat "$d/job.rc") |" >>"$OUT/summary.md"; fail=1; }
  [ -e "$d/FAIL" ] && { echo "| $t | | | FAIL file | | | | $(tr '\n' ';' <"$d/FAIL") |" >>"$OUT/summary.md"; fail=1; }
  for f in "$d"/*.res; do
    [ -e "$f" ] || continue
    # The .res is written next to code under test: parse it as data, never eval it.
    if ! parse_res "$f"; then
      fail=1
      echo "| $t | $(job_of "$t") | $base | $(basename "$f" | tr -c 'A-Za-z0-9._-' '?') | | | | FAIL malformed .res |" >>"$OUT/summary.md"
      continue
    fi
    v=ok
    [ "$rc" = "$expect" ] || v="FAIL rc"
    case $name in *cap-control) ;; *) [ "$rss_kb" -le "$BUDGET_KB" ] || v="FAIL over budget"; [ "$rss_kb" -gt 0 ] || v="FAIL no measurement";; esac
    # On a failure say why in the log: the panic messages (a test run prints its
    # failures before the list of names, so the tail alone shows only the names).
    if [ "$v" != ok ]; then fail=1; { echo "--- $t $name stderr:"; head -n 8 "$d/$name.err" 2>/dev/null; echo "--- $t $name panics:"; grep -a -A3 'panicked at' "$d/$name.out" 2>/dev/null | head -n 60; echo "--- $t $name stdout (tail):"; tail -n 12 "$d/$name.out" 2>/dev/null; } >&2; fi
    echo "| $t | $(job_of "$t") | $base | $name | $rc ($expect) | $rss_kb | $elapsed | $v |" >>"$OUT/summary.md"
  done
  if [ "$t" = d ]; then
    grep -q '^PASS$' "$d/job.log" || { echo "| d | kill9 | | | | | | FAIL no PASS |" >>"$OUT/summary.md"; fail=1; }
  fi
  echo "| $t | wall | $base | twin total | | | $(sed 's/.*wall=//' "$d/meta") | |" >>"$OUT/summary.md"
done
# Every test executable must have produced a case (a missing one is a failure).
ntests=$(ls "$BIN_DIR/release/deps" | wc -l)
for t in $TWINS; do
  want=0; case $t in a) want=$((ntests + 1));; b) want=1;; c) want=$ntests;; esac
  got=$(ls "$OUT/twin-$t"/*.res 2>/dev/null | wc -l)
  [ "$got" -eq "$want" ] || { echo "twin $t: expected $want cases, got $got" >>"$OUT/summary.md"; fail=1; }
done
for t in b c d; do
  if [ -f "$OUT/twin-$t/job.log" ]; then
    { echo; echo "### twin $t ($(job_of "$t"))"; echo '```'; tail -n 25 "$OUT/twin-$t/job.log"; echo '```'; } >>"$OUT/summary.md"
  fi
done
cat "$OUT/summary.md"
exit "$fail"
