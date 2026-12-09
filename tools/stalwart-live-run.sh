#!/usr/bin/env bash
# tools/stalwart-live-run.sh [results-dir] [test ...]
# Run the live tests (default: every test in tools/stalwart-live-tests.txt) one at a time against
# the fixture of tools/stalwart-fixture.sh, whose settings must be in the environment
# (set -a; . "$STALWART_FIXTURE_DIR/fixture.env"; set +a). Each test gets its own process and
# STALWART_LIVE_TIMEOUT seconds (default 900), so a hang or crash does not hide the others.
# Writes <results-dir>/<test, :: as __>.log, summary.md (also to $GITHUB_STEP_SUMMARY) and
# failures.txt; exits 1 when any test failed.
set -uo pipefail

here=$(cd "$(dirname "$0")" && pwd)
out=${1:-live-results}
shift || true
mkdir -p "$out"
[ -n "${MDMAIL_TEST_ALICE_PASSWORD:-}" ] || { echo "load fixture.env first" >&2; exit 2; }

if [ $# -gt 0 ]; then tests=("$@"); else mapfile -t tests < <(grep -v '^\s*\(#\|$\)' "$here/stalwart-live-tests.txt"); fi
cargo test --locked --bin mdmail --no-run || exit 2

failed=0
{
    echo "| Test | Result | Seconds |"
    echo "|---|---|---|"
} > "$out/summary.md"
for t in "${tests[@]}"; do
    log="$out/${t//::/__}.log"    # no colons: artifact names refuse them
    start=$(date +%s)
    timeout "${STALWART_LIVE_TIMEOUT:-900}" cargo test -q --locked --bin mdmail -- --ignored --exact "$t" \
        --test-threads=1 --nocapture > "$log" 2>&1
    code=$?
    secs=$(( $(date +%s) - start ))
    if [ $code = 0 ] && grep -q "test result: ok. 1 passed" "$log"; then result=pass
    elif [ $code = 124 ]; then result="timeout"; failed=1
    else result=FAIL; failed=1
    fi
    echo "$result $t (${secs}s)"
    echo "| \`$t\` | $result | $secs |" >> "$out/summary.md"
    if [ "$result" != pass ]; then
        # the panic message and its location, for the summary
        { echo "$t:"; grep -m3 -A2 "panicked at" "$log" | sed 's/^/    /'; } | tee -a "$out/failures.txt"
    fi
done
[ -n "${GITHUB_STEP_SUMMARY:-}" ] && cat "$out/summary.md" >> "$GITHUB_STEP_SUMMARY"
exit $failed
