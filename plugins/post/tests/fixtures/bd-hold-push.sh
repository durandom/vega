#!/bin/sh
set -eu
case "$*" in
    "dolt pull") exit 0 ;;
    "sql --json select "*) echo '[{"ahead":1,"behind":0,"head":"local"}]' ;;
    "sql --json CALL DOLT_PUSH("*)
        echo pushing >> pushes
        if [ -f slow ]; then
            remaining=300
            while [ ! -f release ]; do
                remaining=$((remaining - 1))
                [ "$remaining" -gt 0 ] || exit 3
                sleep 0.1
            done
        fi
        echo '[{"status":0}]' ;;
    *) exit 2 ;;
esac
