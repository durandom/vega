#!/bin/sh
# Last install step: print the bounded health report and propagate failure.
set -eu
post=${1:-$HOME/.local/bin/vega-post}
if "$post" relay check; then
    exit 0
else
    result=$?
    echo "install: vegad health check failed (exit $result); inspect vega post relay status --json" >&2
    exit "$result"
fi
