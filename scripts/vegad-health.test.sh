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
python3 - "$script" <<'PY'
import pathlib, sys, tomllib
root = pathlib.Path(sys.argv[1]).resolve().parent.parent
config = tomllib.loads((root / 'mise.toml').read_text())
assert config['tasks']['install']['run'][-1] == 'sh scripts/vegad-health.sh'
assert 'sh scripts/vegad-health.test.sh' in config['tasks']['check']['run']
assert (root / 'scripts/install-cli.sh').read_text().rstrip().endswith('sh "$root/scripts/vegad-health.sh" "$HOME/.local/bin/vega-post"')
PY
echo 'vegad-health.test: ok'
