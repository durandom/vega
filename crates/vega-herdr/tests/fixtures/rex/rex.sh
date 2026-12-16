#!/bin/sh
# Prepared, schema-validated reads need only shell builtins. All other traffic
# goes through the strict Python fake, including deliberate delays and streams.
set -eu
[ "${REX_AUTOSTART-}" = 0 ]
[ "${REX_SERVER+x}${REX_BLOCK+x}${REX_SESSION+x}${REX_CLIENT+x}${REX_WINDOW+x}" = '' ]
[ "$#" -ge 4 ]
[ "$1" = --autostart=false ] && [ "$2" = --color=never ] && [ "$3" = --timeout ]
case "$4" in *ms) timeout=${4%ms} ;; *) exit 90 ;; esac
case "$timeout" in ''|*[!0-9]*) exit 90 ;; esac
if [ "$#" = 8 ] && [ "$5" = api ] && [ "$6" = call ] && [ "$8" = - ]; then
    params=''
    separator=''
    while IFS= read -r line || [ -n "$line" ]; do
        params=$params$separator$line
        separator='
'
    done
    control=''
    IFS= read -r control < "$FAKE_REX_ROOT/control.json" || :
    if [ -f "$FAKE_REX_ROOT/reads.sh" ]; then
        . "$FAKE_REX_ROOT/reads.sh"
    fi
    # Preserve stdin for a strict cache miss (including invalid requests).
    printf '%s' "$params" | /usr/bin/python3 "$FAKE_REX_ROOT/rex.py" "$@"
else
    exec /usr/bin/python3 "$FAKE_REX_ROOT/rex.py" "$@"
fi
