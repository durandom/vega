#!/bin/sh
# Compatibility entry for older callers. Name alone never proves ownership.
# Generation publication verifies receipts or regular executable identity.
set -eu
for name in vega-board vega-open herdr; do
    for dir in "$HOME/.local/bin" "$HOME/.local/share/vega/shims/bin"; do
        path=$dir/$name
        if [ -e "$path" ] || [ -L "$path" ]; then
            echo "install: leaving $path: ownership not verified; use generation publication" >&2
        fi
    done
done
