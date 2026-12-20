# In the isolated test process HOME doubles as the in-memory redaction marker.
if [ "$1" = --version ]; then
    test -z "${BEADS_DOLT_PASSWORD:-}${BEADS_DIR:-}"
    exit 0
fi
test "$BEADS_DOLT_PASSWORD" = "$HOME"
test "$BEADS_ACTOR" = build/member
test "$BEADS_DOLT_SERVER_HOST:$BEADS_DOLT_SERVER_PORT" = sql.example:3306
test "$BEADS_DOLT_SERVER_USER" = client
test "$BEADS_DOLT_SERVER_TLS" = 1
test "$BEADS_DOLT_POOL_READ_TIMEOUT" = 3s
test "$BEADS_DOLT_POOL_WRITE_TIMEOUT" = 3s
test -f "$BEADS_DIR/metadata.json"
test -z "${BEADS_DOLT_SERVER_SOCKET:-}${BEADS_CREDENTIALS_FILE:-}${BD_REAL:-}"
case "$1" in
ready) printf 'verified\n' ;;
show)
    printf '%s' "$HOME"
    echo "dial tcp: $HOME" >&2
    exit 17
    ;;
*) echo 'issue not found' >&2; exit 1 ;;
esac
