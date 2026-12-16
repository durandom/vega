#!/bin/bash
# Transition shim, not used by mise.toml any more. Shells and agents started
# before 2026-12-16 still carry RUSTC_WRAPPER pointing here; forward them to
# the host-wide rustc-slot (dotfiles, ~/.cargo/config.toml), or run the
# compiler directly where it is missing. Remove once no long-lived session
# can still hold the old environment.
if command -v rustc-slot >/dev/null 2>&1; then
	exec rustc-slot "$@"
fi
exec "$@"
