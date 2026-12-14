#!/bin/sh
# Waits for a running vegad to hand off at a quiet point after publication.
# Busy workers stay pending, with their generation retained. Never force restart.
# Usage: vegad-refresh.sh [<vega-post>]
# VEGAD_REFRESH_WAIT: polls (default 15); VEGAD_REFRESH_STEP: seconds (default 1).
set -eu

post=${1:-$HOME/.local/bin/vega-post}
wait=${VEGAD_REFRESH_WAIT:-15}
step=${VEGAD_REFRESH_STEP:-1}
[ -x "$post" ] || exit 0

# running | stale | stopped, from `relay status --json` (compact serde JSON).
state() {
	s=$("$post" relay status --json 2>/dev/null) || {
		echo unknown
		return
	}
	case "$s" in
	*'"running":false'*) echo stopped ;;
	*'"binary":"stale"'*) echo stale ;;
	*) echo running ;;
	esac
}

i=0
while :; do
	case $(state) in
	stale) ;;
	*) exit 0 ;;
	esac
	[ "$i" -lt "$wait" ] || break
	sleep "$step"
	i=$((i + 1))
done

running_version=$("$post" relay status --json 2>/dev/null | sed -n 's/.*"version":"\([^"]*\)".*/\1/p')
installed_version=$("$post" --version 2>/dev/null || echo unknown)
echo "vegad: activation pending after ${wait} polls; running version=${running_version:-unknown}; installed version=$installed_version ($post); waiting for a quiet handoff (old generation retained)" >&2
