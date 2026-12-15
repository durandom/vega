#!/bin/sh
# Report vega config units whose installed files differ from this checkout.
# `mise run install` updates binaries only; mods, themes and profiles land with
# `vega config apply`. Applying is left to the user: a running herdr-app may
# reload mods. Never fails the install.
out=$(vega config 2>/dev/null) || exit 0
drift=$(printf '%s\n' "$out" | grep -E '^  [a-z0-9.-]+,.*,differs' | cut -d, -f1 | sed 's/^ *//')
[ -n "$drift" ] || exit 0
echo "config: these units differ from this checkout:" >&2
printf '%s\n' "$drift" | sed 's/^/  /' >&2
echo "config: run 'vega config diff <unit>' to review, 'vega config apply <unit>' to write (herdr-app may reload mods)" >&2
exit 0
