# vega service

Host-local metadata for listening TCP services. `register --port <port> --title
"<title>"` records title, optional description and loopback HTTP(S) URL;
`ls` lists live registrations and `rm --port <port>` removes metadata.

This dedicated plugin owns service registration, independent of terminal lifecycle
or config deployment. Its Rust entry point embeds the self-contained Python 3
backend in [helper.py](helper.py). The backend requires `ps` and `ss` (Linux)
or `lsof` (macOS). The CLI works independently of the Services panel.
`vega config` deploys a copy in the `herdr-app.vega-services` unit.
The existing override at `herdr-app/mods/vega-services/helper.py` still
applies only to the panel.

Entries are atomic JSON files keyed by port under `$XDG_STATE_HOME/vega/services`
(default `~/.local/state/vega/services`). A lock serializes mutations and pruning.
PID plus process start identity prevents metadata surviving process exit or PID
reuse. Registration must match a live listener; listing and panel Refresh prune
expired entries. JSON schema 1 has `services` entries with `port`, `pid`, `start`,
`title`, `description`, `url`, `project` (canonical UAC identity), `cwd`, and optional `also_forward` port array; the default list is compact TOON. Errors are
structured with usage exit 2 or runtime exit 1.

Register from the owning project checkout on the service host. The CLI resolves
its canonical identity (including linked worktrees) without network access; outside
a repository it records cwd with an empty project. Project resolution errors fail
registration rather than silently making it global. Re-register existing entries
from their owning checkout to persist ownership. Legacy entries still use live
PID/cwd attribution, otherwise one labelled Global services (owner unknown) group.
The panel scopes explicit owners even when no live project pane remains; fleet
scans carry these fields from each host, including ganymede.

The panel uses the internal `vega service __forward` protocol for private
host membership and the lifetime of a forward. The Rust helper checks the
current estate independently at every start. See [Services](../../docs/design/herdr-app-ui.md).
The scan backend cannot start a forward.
Metadata is matched by PID and port, never port alone. Recognized runtime
executables/package paths are hidden until **Show agent ports** is selected;
registered services remain visible within their project. Browser and agent-browser
process listeners are excluded entirely; they belong in Browsers. No deployment, service start, forwarding or
browser action happens during registration.

Agent guide: `vega skills service`.

`register --port 5320 --also-forward 8367 --title "Classic app"` bundles
loopback ports under one Forward/Stop. Repeat `--also-forward` for more ports.
Only the primary port needs a live listener when registering; its PID controls
metadata lifetime, while dependencies may restart independently. Older schema-1
entries without the array remain valid. Registered entries use same local ports
by default because embedded dependent URLs need stable endpoints; discovered
unregistered rows keep ephemeral ports. A single SSH master has all `-L` binds
and `ExitOnForwardFailure=yes`. All local ports are preflighted together, conflicts
fail without random-port fallback, and Stop/close tears down the whole bundle.
