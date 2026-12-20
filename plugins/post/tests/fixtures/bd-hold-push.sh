#!/bin/sh
set -eu
case "$*" in
    "dolt pull") exit 0 ;;
    "sql --json select "*) echo '[{"ahead":1,"behind":0,"head":"local"}]' ;;
    "dolt show --json")
        echo '{"backend":"dolt","database":"DEMO","host":"127.0.0.1","port":4242,"embedded":false,"user":"root","tls":false}' ;;
    "--host 127.0.0.1 --port 4242 --user root --use-db DEMO --no-tls sql -r json -q CALL DOLT_PUSH("*)
        echo pushing >> pushes
        if [ -f record-pids ]; then
            sleep 15 &
            echo "$$ $!" > pids.tmp
            mv pids.tmp pids
            if [ -f inherit-pipes ]; then exit 0; fi
            wait
        fi
        if [ -f slow ]; then
            remaining=300
            while [ ! -f release ]; do
                remaining=$((remaining - 1))
                [ "$remaining" -gt 0 ] || exit 3
                sleep 0.1
            done
        fi
        echo '{"rows":[{"status":"0"}]}' ;;
    *) exit 2 ;;
esac
