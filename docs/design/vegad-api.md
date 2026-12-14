# vegad API: one hub for many UIs and foreign plugins

Status: approved by the Slayer on 2026-12-14 (vega-105f.16). Step 2 is implemented by vega-105f.17. Step 3 is implemented by vega-105f.24.

## Goal

One vegad per host is the hub. Below it sits one multiplexer per machine (`docs/design/mux-decoupling.md`).
Above it sit several UIs: herdr-app today, a vega TUI as proof of concept, a web UI later. A UI talks only to
vegad. It does not call hc or Rex, does not read vega state files and does not start the `vega` CLI for data.
Foreign plugins (`docs/design/single-binary.md`, vega-105f.21) use the same API.

The work must not disturb a host in use. Every step adds the new path next to the old one, has one switch and
one way back.

## Today

Before step 2, vegad had no local endpoint. A survey of the tree on 2026-12-14 found these flows between UI and vega:

| Flow | Mechanism today | Size |
|---|---|---|
| Terminal inventory | vegad writes `mux/inventory.json` and `inventory.rev`; one mod watches the folder | one file, at most every 2 s |
| Badges, decisions, waiting panes | vegad writes `badges/v2/<project>.json` and `badges/remote/<host>/`; a Python snippet inside the vega mod parses the folder layout | every 15 s and on folder wake |
| Keychain state | vegad writes `keychains.json`; the mod reads it with Python | every 5 s |
| Status line, project window, board, models, notes, asks | the mod starts `vega ...` or `bd ...` and parses the output | about 30 kinds of command; a project window starts about 10 every 15 s, the status line 5 |
| Actions (answer, dismiss, kill, pin, window) | the mod starts `vega ...`; for another machine it wraps `hc exec` | on click; `vega mux dismiss` also from a 1 s timer |
| Machines | the mod calls `hc machine ls` directly | every 15 s |
| vegad start | the vega mod starts vegad, locally and on connected machines | at start and every 15 s |
| vega to UI (place, focus) | the CLI calls `herdr-app do ...` through the `Ui` trait | per spawn, per `mux next` |
| vega to UI (toast) | none: `Ui::toast` always fails | - |
| Per-terminal display data | vegad writes `vega.*` metadata through `Mux::set_meta`; it reaches the UI inside the inventory | 5 s tick |
| CLI to vegad | state files that vegad picks up on its loop; NATS between hosts | - |

Three things follow. The UI does jobs that belong to vegad (starting vegad, the dismiss timer, parsing the
badge folder). The file layout of vegad is part of the UI contract. And vega can reach exactly one kind of
UI, by calling its CLI.

## Shape

### Endpoint

- Unix: a stream socket at `$XDG_RUNTIME_DIR/vega/vegad.sock`, else `$XDG_STATE_HOME/vega/vegad.sock`. Mode
  0600 in a 0700 directory. vegad checks the peer user id.
- Windows: a named pipe scoped to the user SID with a current-user DACL, as `docs/design/vegad-windows.md`
  already states.
- No TCP listener in the first version. A web UI later needs HTTP and WebSocket; a gateway inside vegad
  serves the same methods on loopback or the tailnet with a token. That is its own bead.

### Framing

One JSON object per line, in both directions.

- Request: `{"id": 7, "method": "inventory.get", "params": {...}}`
- Reply: `{"id": 7, "result": {...}}` or `{"id": 7, "error": {"code": "...", "message": "...", "hint": "..."}}`.
  Error codes are the codes the CLI prints today.
- Event: `{"event": "inventory.changed", "sub": 3, "data": {...}}` for a subscription the client opened.

The first request is `hello`. vegad answers with its version, the API schema number and the list of methods.
Changes are additive; a client ignores unknown fields. A breaking change raises the schema number, and vegad
serves the old and the new number for one release.

### Methods, first version

| Group | Methods | Replaces |
|---|---|---|
| Session | `hello`, `health` | `relay status --json`, the status files |
| Inventory | `inventory.get`, `inventory.watch` (one snapshot, then changes with `rev`) | `inventory.json`, `inventory.rev`, `vega mux ls --json` in the mods |
| Terminals | `terminal.spawn`, `terminal.send`, `terminal.keys`, `terminal.read`, `terminal.kill`, `terminal.dismiss` | `vega mux run/kill/dismiss` from mods |
| Attention | `attention.get`, `attention.watch` (badges, decisions, waiting panes, per project and host), `decision.answer` | the badge folder, `vega uac answer` |
| Notes | `notes.list`, `notes.read`, `notes.clear`, `notes.watch` | `vega post notes` |
| Project | `project.overview` (asks, CI, capacity, beads sync, UAC in one reply), `project.config.get/set` | 5 to 10 commands per 15 s |
| Machines | `machines.get` (label, mux backend, vegad state, paused, keychain state) | `hc machine ls`, `keychains.json`, `paused-machines` |
| UI | `ui.register`, `ui.event`, and events to the UI (below) | the `Ui` trait in the CLI |

Board, models, windows, services and browsers stay CLI calls in the first version. They move when a second UI
needs them.

A `watch` sends a snapshot first, so a client that reconnects needs no history. Events carry no display
strings that only one UI understands; theme symbols stay data, layout stays the choice of the UI.

### UIs register with vegad

Today the CLI detects one app and calls it. With several UIs the direction turns around.

- A UI connects and sends `ui.register {kind, host, can: ["toast", "focus", "place"]}`.
- vega asks vegad, not the UI: `ui.toast`, `ui.focus {terminal}`, `ui.place {terminal, hint}`. vegad sends
  the request as an event to the registered UIs that can do it. A toast goes to all of them. Focus and place
  go to the UI that last reported human input.
- No UI that can do it: vegad answers `ui_unavailable`. For notify this means the `ui` channel is
  unavailable and routing moves to the next channel; the default becomes `[ui, ntfy]` (vega-105f.13).
- A UI reports back with `ui.event`: `placed {terminal, where}`, `human {at}`. `human` is the human focus
  signal of vega-105f.4 item 4: this step stores the latest timestamp per UI in memory. Writing `human_at` into the host beat
  follows in vega-105f.27; the readers in notify and Uber stay as they are.

herdr-app cannot be changed in one step. Until its mods hold a connection, vegad carries a built-in
herdr-app adapter: the code of `crates/vega-herdr/src/ui/herdr_app.rs`, registered inside vegad as a UI with
`place` and `focus`. It moves out when the mods register themselves.

Placement needs one rule that stays true: a terminal exists in the mux first and gets a place afterwards.
A host with no UI still spawns.

### The herdr-app client

A mod runs in QuickJS with `spawn`, `watchFolder`, timers and shared state. Whether a mod can hold a socket,
or read the output of a long-running process line by line, is not verified. The design does not depend on
it:

- `vega api call <method> [json]` is a thin CLI client for one request.
- `vega api watch <method>...` holds one connection and prints events as lines.
- If a mod can do neither efficiently, vegad keeps writing files as a projection of the same model: the
  inventory snapshot of today, plus one `ui/state.json` for attention, machines and health. This projection
  is an adapter for herdr-app, written by vegad from the API model. It is not the contract.

The first gain needs no socket in the mods at all: `project.overview` and `machines.get` replace many
process starts by one, and the attention projection removes the Python that parses the badge folder.

### The CLI and vegad

The CLI keeps calling the mux directly for terminal primitives (`vega mux spawn`, `send`, `read`, `live`).
An agent must be able to work while vegad restarts, and `vega mux live` is fail-closed without vegad by
decision. The CLI uses the API where it needs a UI or the state of vegad: toast, focus, place, health.
Requests that the CLI hands to vegad through state files today stay as they are in the first version.

So vegad is the only way for a UI, and one of two ways for the CLI. Moving the CLI fully behind vegad is a
later question, after the single binary exists.

### Several hosts

A UI talks to the vegad of its own host. Data of other hosts reaches that vegad over NATS, as the registry
and the badge mirror do today. A UI does not call `hc exec` to read another host or to act on it; it sends
the request with a `host` field and vegad routes it (`vega.cmd.<host>...` exists for this). A host on Rex
looks the same to the UI as a host on hc.

### Lifecycle

- vegad replaces itself on upgrade by `exec` with the same pid. It can pass the listening socket on as it
  passes the lock today, or rebind it after exec (step 2 uses rebind). Connections drop; a client reconnects
  with backoff and gets a snapshot.
- vegad not running: a UI shows "vegad not running" and nothing else. It does not start vegad; the login
  service does (vega-105f.14).
- Socket path existence is not a readiness signal. During startup and rebind a connection can fail or
  time out; `vega api call` reports `api_unavailable`. Clients may reconnect with bounded backoff and
  negotiate `hello` again. Retry read-only calls after reconnecting; do not replay a mutation whose
  reply was lost. After `hello`, inventory can still return `inventory_unavailable` until publication;
  `health` is available without an inventory. Established watches reconnect as described below;
  initial watch failures remain visible to the caller.
- A peer may close immediately after its final frame. Clients consume complete queued frames before
  reporting EOF. On macOS, changing a disconnected Unix socket's read timeout can return `EINVAL`;
  this must not discard a queued reply or subscription snapshot.
- `health` reports: version, uptime, broker state, mux state, age of the last inventory, last delivery, last
  loop time. A check command reads it after every landing.

### Cost limits

Found in vega-105f.5 and vega-105f.8, to keep:

- One writer of the inventory. Changes are sent only when something material changed; spinner frames are
  not material.
- At most one inventory event per 2 s per client; a heartbeat every 5 s.
- A herdr-app mod has about 50 ms per render. A mod must not parse a large reply inside a render.

## Step 2 implementation (vega-105f.17)

- `plugins/post/src/api.rs` serves Unix clients on a separate thread and Tokio runtime. It starts before
  identity startup completes, so health remains available while identity is quiesced and in local mode. A bind error
  is logged and leaves the existing relay work running. `relay --once` does not start the endpoint.
- `crates/vega-api` holds the protocol and the synchronous Unix client, without a mux or broker dependency.
  `vega api` is built into the umbrella, rather than a new executable: it is pointless without vega
  (the built-in rubric in `single-binary.md`). `vega api --help` and `vega help api` describe it.
- All frames have a 1 MiB limit, excluding the newline. There are at most 32 connected clients. Excess
  clients are disconnected. The first request must be `hello`; IDs are strings or numbers and params
  must be objects (omitted means `{}`). Unknown fields are ignored. Invalid frames receive an error;
  oversized or invalid UTF-8 frames then disconnect. Non-watch clients idle for 5 s are disconnected.
  Partial frames have a 5 s deadline. Each write has a 1 s deadline. Client connects and writes have
  2 s deadlines; complete reads have a 7 s deadline. No client I/O runs on a vegad loop.
- `hello` returns `{version, schema: 1, methods}`. Only `hello`, `health`, `inventory.get` and
  `inventory.watch` are implemented. Error replies include `code`, `message` and `hint`.
- `health` returns `{version, uptime_ms, broker, mux, inventory_age_ms, last_loop_at_ms, last_loop_ms}`.
  Uptime is since this API image started. Missing observations are null; mux is `connected` or
  `unavailable`. Inventory age measures the producer's last successful observation, not the age of an
  unchanged snapshot file. Loop time is the last completed loop's duration; its timestamp does not
  advance from sidebar work. Last delivery is deferred to a later API step.
- The existing inventory producer shares its last published snapshot in memory. It still writes
  `inventory.json` and `inventory.rev` with the same material-change logic and cadence. No reader starts
  another producer. `inventory.get` returns that snapshot (`schema`, `at`, `rev`, `stream`, `terminals`).
  Before its first publication these methods return `inventory_unavailable`. The subscription reply is
  `{sub: 1, snapshot: <snapshot>}`. There is one inventory subscription per connection; subscribing again
  replaces it. Changes send `inventory.changed` with the full latest snapshot in `data`, coalesced at
  most once per 2 s after the initial reply. After 5 s without an event, `heartbeat` sends `{rev, at}`.
  Both use the same event spacing. Oversized snapshots return `response_too_large` on calls or drop a
  watch connection on events. The file projection remains available.
- `vega api call` prints the method result. `watch` prints the subscription reply and then events as JSON
  lines. It reconnects with 100 ms to 5 s backoff after an established subscription drops, performs hello
  again, and prints a fresh snapshot. Initial connection or subscription errors exit 1. Neither starts
  vegad. Invalid CLI arguments exit 2 with a JSON error on stdout.
- Rebind is the implemented upgrade path. The listener and clients retain close-on-exec. After exec,
  the new image holds the inherited relay lock, checks that the old socket refuses connections, removes
  that stale socket, and binds again. The path is unavailable during startup. A live listener, a foreign
  socket, a symlink or a regular file is never replaced. Reconnecting watches receive a fresh snapshot.
- Windows has no endpoint yet; `vega api` returns `unsupported`. Named pipes and native inventory/health
  integration are follow-up vega-105f.30. Existing native relay behavior is unchanged.

## Step 3 implementation (vega-105f.24)

- The switch is `api.ui`: `ui = true` in `$XDG_CONFIG_HOME/vega/api.toml` (default
  `~/.config/vega/api.toml`). This follows the per-service config file convention. Missing files and
  `ui = false` keep the existing in-process focus/place `Ui` path, without an API connection.
  Toasts always use `ui.toast`, independent of this switch; they have no in-process fallback. Set it to false or
  remove the file to go back. It is read on each CLI invocation; no daemon restart is needed.
- `ui.register {kind, host, can}` replaces the registration on that connection and returns `{ui, sub: 2}`.
  Capabilities are `toast`, `focus`, and `place`. The connection owns the registration; disconnect removes
  it and fails its pending requests. `kind` and `host` are nonempty strings. Host identifies the UI;
  terminal addresses can still name a remote mux terminal displayed by this host's UI.
- Forwarded events are `ui.toast`, `ui.focus`, and `ui.place`, with `sub: 2`. Their `data` contains the
  original params plus a connection-local `request` number. A UI acknowledges focus/toast with
  `ui.event {event: "done", request}`; placement uses
  `ui.event {event: "placed", request, terminal, where}` with the same terminal. A failed operation uses
  `{event: "done", request, error: {code, message, hint}}`. Acknowledgements must use the registered
  connection. The synchronous client queues events that arrive while it waits for a method reply.
- `ui.event {event: "human", at}` stores Unix milliseconds, retaining the maximum reported value per UI.
  A `placed` event can also be unsolicited; only the latest placement report per UI is retained.
  Focus/place select the latest human timestamp; ties select the most recent registration. Toast fans
  out to all capable UIs and succeeds if at least one acknowledges. Nothing writes `human_at` to beats.
- The built-in herdr-app adapter is the registry's fallback UI for focus/place, with no human timestamp
  and no toast capability. A connected capable UI wins ties over it. The adapter detects reachability
  on each request using the existing `ui::detect` rules, excluding the offline inherited-space case.
  Its blocking work runs in one bounded worker slot on the API runtime; no app I/O runs on relay loops.
  Spaces are read and interpreted through this same adapter and `vega-herdr::ui::herdr_app` on Unix and
  Windows. The existing inventory enrichment remains independent of window detection.
- A UI request has a 4 s deadline. App subprocesses share a 3 s budget; existing hc RPC deadlines still
  bound core calls. A timed-out adapter keeps its worker slot until the blocking work ends. Each
  connection has at most 16 forwarded requests in flight, 16 queued events and 16 pending UI replies.
  Registered connections receive 5 s heartbeats and are exempt from the non-watch idle timeout.
  Missing, disconnected, overloaded or unresponsive UIs return `ui_unavailable`.
- With the switch on, mux spawn creates the terminal first, then calls `ui.place`. The hint is
  `{kind: "tab" | "space" | "background", name?, parent?}`. The built-in adapter reads the existing
  terminal, applies layout labels and performs the existing placeholder cleanup. A new local space
  retains its shell until the app confirms adoption. Placement errors warn on stderr and leave a valid
  spawned terminal. `mux next` calls `ui.focus`. An unreachable endpoint warns on stderr and falls back
  to the in-process path. A lost placement reply is warned about and is not replayed, since the UI may
  already have created a space. Neither operation starts vegad.
- After enabling, check `vega api call health`, spawn a terminal and a worktree terminal, and run
  `vega mux next` for a waiting terminal. With two connected test UIs, report human input from each and
  verify selection and toast fanout. With no UI, focus must report `ui_unavailable` while spawn succeeds.
  Verify the existing project/space hints in the sidebar. Restart-free rollback is `ui = false`.

## Migration

Each step is one bead under vega-105f, lands alone and has a switch with a way back.

Login startup (vega-105f.14) is a separate switch: `vega post relay install`
configures next login without touching the current daemon. `vega post relay uninstall`
removes future startup and keeps that daemon and its identity pin. Verify pid and
host are unchanged after install, then check health after the next planned login.

1. **Health check.** A command that reports whether vegad runs, the inventory is fresh and a test delivery
   arrives; run after every landing. Reads files first, `health` later. No switch needed.
2. **Endpoint.** Socket, `hello`, `health`, `inventory.get`, `inventory.watch`, `vega api call|watch`,
   client crate. Nothing uses it yet. Way back: none needed.
3. **UI registry.** `ui.register`, `ui.toast`, `ui.focus`, `ui.place`, the built-in herdr-app adapter. The
   CLI uses it behind a setting (`api.ui = true`); off means the `Ui` trait as today. This step replaces the
   UI seam of vega-105f.12 (post reads spaces through the registry adapter). The notify channel `ui`
   is implemented by vega-105f.13, independently of the switch.
4. **Read model for mods.** `attention.*`, `machines.get`, `project.overview`, and the projection file if
   mods cannot hold a connection. Mods switch one at a time behind a mod setting, the status line first.
   The switch takes effect at the next app start.
5. **Jobs back to vegad.** The dismiss timer of the sidebar and the remote vegad start move out of the mods.
   Needs vega-105f.14.
6. **Human input.** herdr-app reports `human`; vegad writes `human_at`.
7. **Clean up.** Remove the inline Python readers and the direct `hc` calls from the mods; update
   `docs/design/herdr-app-ui.md` (its "Data path" section already describes hc labels that the mods no
   longer read).

The vega TUI (vega-105f.20) can start after step 4 and needs no projection file.

## Notify UI channel (vega-105f.13)

Notify's `ui` channel and `mux next` toasts use the same registry client. Connect, hello and the toast
call share a five-second deadline, covering the registry's four-second request deadline.
`ui_unavailable`, transport errors and timeouts make the channel unavailable. Notify tries its local
fallback route; `mux next` ignores toast failure. Neither starts vegad or depends on `api.ui`.
The name `toast` in notify configuration remains an alias. No UI registers toast on a real host yet;
that follows in vega-105f.25. The built-in adapter still advertises focus/place only.

## Not verified

- Whether a herdr-app mod can open a socket or read a long-running process line by line.
- What `watchFolder` uses on Windows, and the non-Unix branch of `herdr_app::reachable()`.
- Passing a listening socket across exec is not used. Step 2 tests rebind and reconnect with the real
  service lock and self-exec function in scratch XDG directories.
- The cost of `project.overview` inside vegad: today each part is a separate command with its own cache.

## Decisions

The Slayer approved these on 2026-12-14.

1. Framing: JSON lines on a local socket. HTTP and WebSocket come with the web UI, as a gateway in vegad.
2. The CLI without vegad: terminal primitives keep working directly against the mux.
3. Projection files stay as an adapter for herdr-app if its mods cannot hold a connection.
4. Other hosts: a UI reads and acts on them only through its own vegad and NATS, not through `hc exec`.
5. First version: the method table above. Board, models, windows, services and browsers stay CLI calls.
6. Focus and place with several UIs: the UI with the latest human input wins.
7. The health check is the first step, before any switch.
8. Order of the epic: health check, vegad login service (vega-105f.14) and this API, then Rex, then the
   single binary.
