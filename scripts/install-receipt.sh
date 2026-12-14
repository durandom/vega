#!/bin/sh
# Receipt evidence is optional. Its interpreter or writer must never fail an install.
if ! command -v python3 >/dev/null 2>&1; then
    echo 'install: python3 missing; skipped optional install receipt' >&2
elif ! python3 "$(dirname "$0")/install-receipt.py" "$@" 2>/dev/null; then
    echo 'install: could not write optional install receipt; continuing' >&2
fi
exit 0
