# vega janitor

Keeps a cached map of every git checkout on this machine (clones, worktrees, bare repos), plus the other hosts'
checkouts via vegad. It answers "where is repo X checked out?" before an agent clones it again, and lists dirty,
stale or duplicate checkouts as cleanup candidates. Read-only: it never fetches, changes or deletes anything.

Commands: `vega janitor`, `find`, `list`, `report`, `skills`, `search`, `embed`, `history`, `scan`.

Design: [janitor.md](../../docs/design/janitor.md).

Agent guide: `vega skills janitor`

Terminal coverage is an explicit input. `VEGA_JANITOR_INVENTORY` accepts a JSON
object in the `vega mux live --json` schema-1 format:

```json
{"schema":1,"at":1234567890000,"host":"my-host","terminals":[{"id":"t1","cwd":"/src/repo","launch_cwd":null}]}
```

The caller supplies **every local live terminal**, including shells, with `at`
in Unix milliseconds. The host must match `VEGA_POST_HOST` (default: normalized
short hostname). Snapshots expire after 30 seconds; times more than 5 seconds in
the future, unknown versions, malformed rows and terminals without a resolvable
absolute cwd or launch cwd mean unknown coverage. Paths are canonicalized locally.
Only a valid complete `terminals: []` means no terminals. Without an input, all
offline commands still work and cleanup suggestions are withheld with the existing
`live state unknown` notice. Janitor never starts or connects to vegad or a mux.

For rollout, the previous inventory source is explicitly selectable:

```sh
JANITOR_TERMINALS_CMD='vega mux live --json' vega janitor report
```

This opt-in shell command has a five-second deadline, closed stdin and captured
output. Failure, timeout or invalid JSON means unknown coverage. An explicitly set
`VEGA_JANITOR_INVENTORY` always wins, including when invalid; it never falls back
to the command. The umbrella forwards these inputs without setting a source.
The prior executable remains selectable through `vega install rollback janitor`.
The schema-1 `inventory.get` API is a UI snapshot, not this cleanup coverage
contract; do not inject it as a complete cleanup inventory.

`VEGA_JANITOR_HEALTH` optionally supplies the existing loop-health JSON
(`at` in Unix seconds, `samples`, optional `native`) for the unchanged diagnostic
renderer. Without it, loop health is unknown. Janitor does not read vegad's
health file or saved environment. Checkout summaries and peer imports remain
janitor-owned files under `$XDG_STATE_HOME/vega/janitor`; vegad is an optional
carrier of this domain data.

`embed` requires `VEGA_JANITOR_EMBED_ENDPOINT` or the first line of
`~/.config/vega/janitor-embed.url` (under `$XDG_CONFIG_HOME` when set), plus the
`triton-embedding` secret. Missing endpoint configuration returns
`endpoint_unconfigured` before credential access.
