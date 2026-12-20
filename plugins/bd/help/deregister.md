Remove this clone's registration on this host. Central mode removes its client metadata
without contacting the server. Replication waits for in-flight sync of this clone.
Checkout .beads files, server data and other clones stay intact. Repeats succeed.

A database name must match a single local clone; use its path if multiple clones share it.
The default path is the current checkout; linked worktrees select their shared clone.

Examples:
  vega bd deregister
  vega bd deregister /path/to/old-clone
  vega bd deregister --database SPELLKAVE
