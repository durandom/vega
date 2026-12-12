Remove one clone's registration from vegad on this host. Local .beads and the remote
are untouched. Waits for any in-flight sync of that clone to finish before returning.
Other registered clones keep syncing. Running it again succeeds with an already-absent message.

A database name must match a single local clone; use its path if multiple clones share it.
The default path is the current checkout; linked worktrees select their shared clone.

Examples:
  vega bd deregister
  vega bd deregister /path/to/old-clone
  vega bd deregister --database SPELLKAVE
