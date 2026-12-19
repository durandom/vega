#!/bin/sh
# herdr-app generates these files even when a check fails.
set -u
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
mod=
staged=
cleanup() {
    if [ -n "$staged" ]; then
        rm -rf -- "$staged" || return 1
        staged=
    fi
    if [ -n "$mod" ]; then
        rm -f -- "$mod/gpui-kit.d.ts" "$mod/jsconfig.json"
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
status=0
mods="$root/config/herdr-app/mods"
for mod in "$mods"/*; do
    [ -f "$mod/mod.json" ] || continue
    if [ -f "$mods/vega/terminals.js" ]; then
        # Match config apply: imports resolve inside each mod directory.
        staged=$(mktemp -d) || exit 1
        name=$(basename "$mod")
        cp -R "$mod" "$staged/$name" || exit 1
        mod="$staged/$name"
        cp "$mods/vega/terminals.js" "$mod/terminals.js" || exit 1
        cp "$mods/vega/read-model.js" "$mod/read-model.js" || exit 1
    fi
    if [ "$mod" = "$staged/vega" ]; then
        cp "$mods/vega-sidebar/project-window.js" "$mod/" || exit 1
        cp "$mods/vega-window-tabs/console.js" "$mod/" || exit 1
    elif [ "$mod" = "$staged/vega-services" ]; then
        cp "$root/plugins/service/helper.py" "$mod/" || exit 1
    fi
    herdr-app check "$mod" || status=$?
    cleanup || exit 1
done
exit "$status"
