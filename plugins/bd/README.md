# vega bd

Run `vega bd run -- -C <checkout> ready --json` in human shells or scripts.
Pass bd options after `--`. The command runs bd from PATH by default. Use
`vega bd run --require-central -- ready` to refuse local execution.
Agents use the [bd shim](../../shims/bd/README.md) directly.

The [central client](../../docs/design/beads-central.md#staged-client) is off by default.
Keep it off until cutover. In central mode the plugin requires a matching host attachment
and explicit credential grant. Set `tls` explicitly in `bd-central.toml`.
Only `beads-sql.tailc66a3b.ts.net:3306` accepts `tls = false`, relying on the
tailnet for encryption. Other endpoints require `tls = true`. Plain `vega bd status`
shows the configured transport. It cannot confirm network isolation.

## Central SQL after cutover

- `vega bd init` attaches a database already provisioned by the UAC and Orrery.
  Each call checks the server's database, project ID and prefix against the host
  assignment. Optional `--database` and `--prefix` must match. A previous replication
  registration blocks attachment until the UAC has saved and detached it.
- Linked worktrees share client metadata outside the checkout. `vega bd deregister`
  removes that local metadata and registration. It never contacts SQL.
- Keep old histories for coordinated migration. `init --adopt` and `resume` are
  unavailable in central mode.
- `vega bd status` shows the endpoint, registrations, expected identities, health
  and recorded Git state. It runs up to four read-only probes concurrently, with
  three seconds per bd process and five seconds shared across all health checks.
  `unknown` means no result within the budget. A failure code such as
  `central_credential`, `central_identity` or `central_unavailable` identifies an
  access, identity or service problem. Only `ok` confirms a matching read.

`vega bd status --json [--project <project-id>]` returns schema 2 with `mode`
set to `central`, `endpoint` and `projects`. Rows contain `project`, `common_dir`,
`checkout`, `database`, expected `prefix` and `project_id` (null if unassigned),
and `state`. The project filter retains all matching clones. A successful report
can include unhealthy rows. JSON omits Git state.

`vega uac status` and the overview consume this report. The overview highlights a
failing clone even when another checkout of the same project is healthy. vegad
continues Git sync without running Beads transfers or checking Dolt journals.

## Default replication

Keeps a project's beads (bd) database in sync across machines. Each clone runs its own local Dolt server and
replicates to one database per project on the configured Dolt remote; vegad pulls and pushes, so agents never run
`bd dolt pull` or `push` themselves. vegad also fetches the repos and fast-forwards clean main checkouts.

Commands: `vega bd init`, `vega bd status`, `vega bd resume`.

Vegad schedules up to four clones at once. It pushes committed changes
through each clone's server with `dolt sql` and `CALL DOLT_PUSH`. Keep
`dolt` beside the registered `bd` binary or on vegad's PATH. The local
server account must be passwordless. Transient push failures, including a
missing `dolt`, delay further pushes for one to five minutes while periodic
pulls continue. An in-place upgrade cancels active Beads transfers.
Vegad retries automatically.

After resolving a stop, run `vega bd resume --project <location>`.
A busy clone returns `sync_busy`
(exit 1) immediately and keeps its current state. Retry after the sync or
registration finishes.

`vega bd init --database oparl-lite-2` accepts ASCII letters, digits, underscores and hyphens.
The explicit name is kept on the remote and locally, with backticks in SQL. The default still
uppercases the repo name and replaces other characters (including hyphens) with underscores.

Design: [beads-sync.md](../../docs/design/beads-sync.md), [git-sync.md](../../docs/design/git-sync.md).

Agent guide: `vega skills bd`

`init` requires `VEGA_BD_REMOTE` or the first line of
`$XDG_CONFIG_HOME/vega/bd.remote` (normally `~/.config/vega/bd.remote`);
missing configuration returns `remote_unconfigured`. Creating a missing database
also requires `VEGA_BD_SQL` or `vega/bd.sql` under that config directory
(`host:port`); missing configuration returns `sql_unconfigured` before SQL or
credential access. Environment overrides win; there is no automatic estate remote.

## Replication checks

Plain `vega bd status` checks each clone's server configuration and PID file.
If a file is unavailable, including an undownloaded iCloud file, or the check
times out, the `doctor` table reports `unknown` for the project. Its sync
state stays visible. Retry once the files are available locally.

## Replication JSON (schema 1)

`vega bd status --json [--project <project-id>]` (or `vega bd --json`) emits
`{schema: 1, projects: [...]}` without invoking bd, doctor, or git sync.
It lists provisioned locations on this host; exact project filtering retains
multiple clones. Rows have `project`, `common_dir`, `checkout`, `database`,
`state` (`pending`, `ok`, `error`, `stopped`), `last_pull` and `last_push`
(Unix seconds, 0 means never), `conflict` (active stop reason|null), and `sync`
(recorded `head`, `ahead`, `behind`, `pull_tried`, `pulled`, `pushed`, `synced`,
`seen_write`, `error`, `stopped`, `stop_reason`). A stop may be a rejected push:
show its reason rather than assume a merge conflict.
During a push retry delay, `sync.push_retry` also records `at` (the earliest
retry in Unix seconds) and `delay_secs` (60, 120, 240 or 300). The field is
absent when no retry is scheduled.

JSON is supported for status only. Errors use `{error: {code, message, hint}}`
(exit 2 usage, 1 runtime). Empty lists are arrays; TOON remains the default.
Consumers should ignore future additive fields.
