---
name: vega-bd
description: Provisions a project's beads (bd) database on the configured Dolt remote and shows its sync state; vegad pulls and pushes automatically. Use when setting up beads, investigating stale data or stopped sync, or removing a clone's sync registration.
---

# vega bd: beads synced across machines

Agents use `bd`. Human shells and scripts can use `vega bd run -- ready --json`.
The staged central client needs UAC approval. On a central host, check attachment
or connection failures with the UAC. Never fall back to a local database.

By default each clone has a local Dolt server. vegad pulls every 60 s and pushes after writes.
Never run `bd dolt pull` or `bd dolt push`.

Link bead IDs in prose: `[vega-0h4c.106](vega-bead:vega-0h4c.106)`.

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
- `init --adopt` backs up local beads, pushes their history, clones back in server mode and
  registers. The UAC runs it without concurrent bead writes. Only an empty remote permits
  force; foreign history yields `remote_diverged`. Output includes rollback instructions.
- `deregister [path | --database NAME]` removes this host's registration and sync state after
  any in-flight sync finishes. Repeats succeed as no-ops. Local `.beads`, remote data and other
  clones stay intact; `status` stops listing it. Multiple clones require a path.
- `stopped`: conflict or rejected push; its UAC gets mail. Append-only notes merge automatically;
  other conflicts stop sync after the recovery merge is aborted.
  Resolve and commit, then `vega bd resume --project <local path>`.
  On `sync_busy`, retry after the running sync or registration finishes.
- `error` means vegad retries automatically. Pushes back off for 1–5 minutes.
  `status --json` shows the earliest retry in `sync.push_retry.at` (Unix seconds).

vegad also fetches Git and fast-forwards clean default-branch checkouts; `status` shows
problems and `worktrees_behind`. Migration/recovery: `vega post identity --help`.

Endpoints: environment, then first-line files under `$XDG_CONFIG_HOME/vega`:
`VEGA_BD_REMOTE` / `bd.remote`, and for creation `VEGA_BD_SQL` / `bd.sql` (`host:port`).
Missing settings fail explicitly; no estate defaults. Full reference: `vega bd --help`.
