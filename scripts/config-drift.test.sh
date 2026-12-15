#!/bin/sh
# Tests scripts/config-drift.sh with a fake `vega` on PATH.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -r "$tmp"' EXIT
fail() { echo "config-drift.test: $*" >&2; exit 1; }

fake() {
  printf '#!/bin/sh\n%s\n' "$1" > "$tmp/vega"
  chmod +x "$tmp/vega"
}

# Differing units are listed on stderr with the apply hint; exit 0.
fake "printf 'units[2]{unit,target,ownership,state}:\n  herdr-app.keys,~/k,whole file,ok\n  herdr-app.vega-sidebar,~/m/,whole folder,differs (5 of 8)\n'"
err=$(PATH="$tmp:$PATH" sh "$here/config-drift.sh" 2>&1 >/dev/null) || fail "exit not 0 with drift"
echo "$err" | grep -q '^  herdr-app.vega-sidebar$' || fail "drifting unit not listed: $err"
echo "$err" | grep -q 'herdr-app.keys' && fail "ok unit listed: $err"
echo "$err" | grep -q 'vega config apply' || fail "no apply hint: $err"

# No drift: silent.
fake "printf 'units[1]{unit,target,ownership,state}:\n  herdr-app.keys,~/k,whole file,ok\n'"
err=$(PATH="$tmp:$PATH" sh "$here/config-drift.sh" 2>&1) || fail "exit not 0 without drift"
[ -z "$err" ] || fail "output without drift: $err"

# vega failing: silent, exit 0.
fake "exit 3"
err=$(PATH="$tmp:$PATH" sh "$here/config-drift.sh" 2>&1) || fail "exit not 0 when vega fails"
[ -z "$err" ] || fail "output when vega fails: $err"

echo "config-drift.test: ok"
