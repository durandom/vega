#!/bin/sh
# install-cli.sh builds from the repo root even when started elsewhere
# (vega deploy runs it from ~ on the target).
set -eu

repo=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/bin" "$tmp/home"
cat >"$tmp/bin/cargo" <<'EOF'
#!/bin/sh
pwd >"$CARGO_PWD_LOG"
printf '%s\n' "$@" >"$CARGO_PWD_LOG.args"
EOF
chmod +x "$tmp/bin/cargo"

cd "$tmp"
# The fake cargo reports no binaries, so install-cli stops right after the build.
export XDG_CONFIG_HOME="$tmp/config" XDG_DATA_HOME="$tmp/data"
export XDG_STATE_HOME="$tmp/state" XDG_CACHE_HOME="$tmp/cache"
if CARGO_PWD_LOG="$tmp/pwd" HOME="$tmp/home" PATH="$tmp/bin:$PATH" \
	sh "$repo/scripts/install-cli.sh" >/dev/null 2>&1; then
	echo "install-cli.test: expected a stop after an empty build" >&2
	exit 1
fi
# The registry publishes the compatibility link from the umbrella artifact.
if grep -qx vega-skills "$tmp/pwd.args"; then
    echo "install-cli.test: unexpected standalone vega-skills build" >&2
    exit 1
fi
if grep -qx vega-history "$tmp/pwd.args"; then
    echo "install-cli.test: unexpected standalone vega-history build" >&2
    exit 1
fi
# Service is published from the same registered core image.
if grep -qx vega-service "$tmp/pwd.args"; then
    echo "install-cli.test: unexpected standalone vega-service build" >&2
    exit 1
fi
got=$(cat "$tmp/pwd")
if [ "$got" != "$repo" ]; then
	echo "install-cli.test: cargo ran in $got, want $repo" >&2
	exit 1
fi
# The compatibility cleanup cannot infer ownership from a name.
# Regular files, dangling human links and host configuration survive repeated calls.
for dir in "$tmp/home/.local/bin" "$tmp/home/.local/share/vega/shims/bin"; do
    mkdir -p "$dir"
    touch "$dir/vega-mux"
    for plugin in board open; do
        case $plugin in
            board) touch "$dir/vega-$plugin" ;;
            open) ln -s /missing/retired "$dir/vega-$plugin" ;;
        esac
    done
done
touch "$tmp/home/.local/share/vega/shims/bin/herdr"
mkdir -p "$tmp/home/.config/herdr"
printf 'host-owned\n' >"$tmp/home/.config/herdr/config.toml"
HOME="$tmp/home" sh "$repo/scripts/cleanup-retired-tui.sh"
HOME="$tmp/home" sh "$repo/scripts/cleanup-retired-tui.sh"
for dir in "$tmp/home/.local/bin" "$tmp/home/.local/share/vega/shims/bin"; do
    for plugin in board open; do
        case $plugin in
            board) test -f "$dir/vega-$plugin" ;;
            open) test -L "$dir/vega-$plugin" ;;
        esac
    done
    test -f "$dir/vega-mux"
done
test -f "$tmp/home/.local/share/vega/shims/bin/herdr"
test "$(cat "$tmp/home/.config/herdr/config.toml")" = host-owned
echo "install-cli.test: ok"
