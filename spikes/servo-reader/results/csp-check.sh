#!/bin/sh
# Remote content off: does anything reach the network? A local server stands in for the web;
# SPIKE_PASS_LOCAL lets its requests past the embedder hook, so the page alone decides.
# Usage (from spikes/servo-reader, after a release build): sh results/csp-check.sh
set -eu
B=${B:-target/release/servo-reader-spike}
S=$(mktemp -d); O=$(mktemp -d)
for f in a.png b.css c.js bg.png; do echo x > "$S/$f"; done
(cd "$S" && exec python3 -m http.server 8773 --bind 127.0.0.1 > /dev/null 2> "$S/log") & SERVER=$!
trap 'kill $SERVER; rm -rf "$S" "$O"' EXIT
sleep 1
run() {
  n0=$(wc -l < "$S/log")
  env SPIKE_PASS_LOCAL=1 "$@" "$B" results/csp-mails "$O" $DARK > /dev/null 2>&1
  got=$(tail -n +$((n0 + 1)) "$S/log" | grep -o 'GET /[^ ]*' | sed 's/GET \///' | sort | tr '\n' ' ')
  printf "%-6s %-34s %s\n" "${DARK:-light}" "$*" "${got:-nothing}"
}
for DARK in "" --dark; do
  run QUIET=off SPIKE_NO_QUIET=1
  run QUIET=off SPIKE_NO_QUIET=1 SPIKE_FRAME=1
  run QUIET=on
  run QUIET=on SPIKE_FRAME=1
done
