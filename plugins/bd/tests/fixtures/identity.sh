#!/bin/sh
set -eu
test "$BEADS_DOLT_SERVER_TLS" = 1
test "$BEADS_DOLT_SERVER_HOST" = sql.example
test "$BEADS_DOLT_SERVER_PORT" = 3306
test "$BEADS_DOLT_SERVER_USER" = client
test "$BEADS_DOLT_PASSWORD" = "$HOME"
test "$BEADS_DIR" = "$PWD"
test -f "$BEADS_DIR/metadata.json"
test "$1 $2 $3" = "sql --readonly --json"
case "$4" in
    "SELECT DATABASE()"*"_project_id"*"issue_prefix"*) ;;
    *) exit 20 ;;
esac
echo checked >> "$HOME/calls"
if test -f "$HOME/stall"; then exec sleep 30; fi
cat "$HOME/response"
