#!/bin/sh
# Install surfaces both the health report and its failure status.
set -eu
script=$(cd "$(dirname "$0")" && pwd)/vegad-health.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
cat >"$tmp/post" <<'PROBE'
#!/bin/sh
[ "$*" = 'relay check' ] || exit 99
echo 'checks: visible'
exit "$HEALTH_RESULT"
PROBE
chmod +x "$tmp/post"
for result in 0 1 2; do
    got=0
    HEALTH_RESULT=$result sh "$script" "$tmp/post" >"$tmp/out" 2>"$tmp/err" || got=$?
    test "$got" -eq "$result"
    grep -q 'checks: visible' "$tmp/out"
    if [ "$result" -ne 0 ]; then
        grep -q "health check failed (exit $result)" "$tmp/err"
    fi
done
# Keep the check last on workstation installs, and include remote CLI installs.
# Plain shell: hosts may only have python3 < 3.11 (no tomllib).
root=$(cd "$(dirname "$0")/.." && pwd)
# The last command of [tasks.install] run is the health check.
awk '/^\[tasks\.install\]/{f=1;next} /^\[/{f=0} f && /^  "/{last=$0} END{exit !(last ~ /"sh scripts\/vegad-health.sh",?$/)}' "$root/mise.toml"
grep -q '"sh scripts/vegad-health.test.sh"' "$root/mise.toml"
test "$(grep -v '^[[:space:]]*$' "$root/scripts/install-cli.sh" | tail -n 1)" = 'sh "$root/scripts/vegad-health.sh" "$HOME/.local/bin/vega-post"'
echo 'vegad-health.test: ok'
