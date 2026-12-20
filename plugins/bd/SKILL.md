---
name: vega-bd
description: Manages Beads registrations and shows replication or central SQL health. Use when setting up a clone, investigating stale or unavailable data, or detaching a checkout.
---

# vega bd: beads synced across machines

Agents use `bd`. Human shells and scripts can use `vega bd run -- ready --json`.
Link bead IDs in prose as `[vega-0h4c.106](vega-bead:vega-0h4c.106)`.

## Central SQL (staged, only after UAC cutover)

- `vega bd init` attaches a provisioned database. The UAC arranges missing assignments.
  Repeating init verifies the database, prefix and project ID. Worktrees share a client.
- `vega bd status --json` reports schema 2 with endpoint and per-clone health.
  Check any state other than `ok` with the UAC. Never fall back to a local database.
- `vega bd deregister` detaches locally. Preserve local history for migration.
  vegad keeps Git sync only. Central mode rejects `init --adopt` and `resume`.

## Default replication

By default each clone has a local Dolt server. vegad pulls every 60 s and pushes after writes.
Never run `bd dolt pull` or `bd dolt push`.

```
vega bd init                     # provision this clone
vega bd init --database VEGA --prefix vega
vega bd init --adopt             # move existing beads to the remote
vega bd status                   # ahead, behind, last sync, state
vega bd resume                   # after resolving a conflict
vega bd deregister               # stop syncing this clone
vega bd deregister --database SPELLKAVE
```

- `init` clones; never copy `.beads` between machines. `status` flags foreign server files.
  Existing remotes keep their identity; only newly created databases are seeded.
- `--database`: ASCII alphanumerics, underscores, hyphens; preserved locally/remotely.
- Missing remote databases are created over SQL using the CREATE-only user and vega secret
  `titan-dolt`. Report `credential_missing` to the Slayer.
- The UAC runs `init --adopt` with writers stopped. It backs up beads, pushes history
  and registers a server clone. Foreign history yields `remote_diverged`.
- `deregister [path | --database NAME]` waits for sync and removes only local registration
  and sync state. Use a path for multiple clones.
- `stopped` mails the UAC. Resolve and commit, then `vega bd resume --project <path>`.
  On `sync_busy`, retry after sync or registration finishes.
- `error` means vegad retries automatically. Pushes back off for 1–5 minutes.
  `status --json` shows the earliest retry in `sync.push_retry.at` (Unix seconds).

vegad fetches Git and fast-forwards clean default branches. See `status` for lags
and `vega post identity --help` for migration.

Endpoints: environment, then first-line files under `$XDG_CONFIG_HOME/vega`:
`VEGA_BD_REMOTE` / `bd.remote`, and for creation `VEGA_BD_SQL` / `bd.sql` (`host:port`).
Missing settings fail explicitly; no estate defaults. Full reference: `vega bd --help`.
