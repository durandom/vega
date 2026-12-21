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

The first request is `hello`. vegad answers with its version, the API schema number, the list of methods
and its canonical local post `host`. This is the identity vegad runs as, suitable for `ui.register.host`.
Changes are additive; a client ignores unknown fields. A breaking change raises the schema number, and vegad
serves the old and the new number for one release.

### Methods, first version

| Group | Methods | Replaces |
|---|---|---|
| Session | `hello`, `health`, `health.watch`, `delivery.probe` | `relay status --json`, the status files |
| Inventory | `inventory.get`, `inventory.watch` (one snapshot, then changes with `rev`) | `inventory.json`, `inventory.rev`, `vega mux ls --json` in the mods |
| Live view | `terminal.attach`, `terminal.input`, `terminal.resize`, `terminal.detach` | independent terminal viewer on a dedicated API connection |
| Terminals | `terminal.spawn`, `terminal.send`, `terminal.keys`, `terminal.read`, `terminal.kill`, `terminal.dismiss` | `vega mux run/kill/dismiss` from mods |
| Attention | `attention.get`, `attention.watch` (badges, decisions, waiting panes, per project and host), `decision.answer` | the badge folder, `vega uac answer` |
| Notes | `notes.list`, `notes.read`, `notes.clear`, `notes.watch` | `vega post notes` |
| Work | `steering.get {project, bead?}`, `steering.preview {project, bead, action}`, `steering.apply {project, preview}` | owner Beads checkout and steering journal |
| Dispatch | `steering.dispatch {project}`, `steering.ack`, `steering.guard`, `steering.stop`, `steering.reset` | owner admission journal; current UAC for control |
| Project | `project.overview` (asks, CI, capacity, beads sync, UAC in one reply), `project.config.get/set` | 5 to 10 commands per 15 s |
| Machines | `machines.get`, `machines.watch` (label, mux backend, vegad state, paused, keychain state) | `hc machine ls`, `keychains.json`, `paused-machines` |
| UI | `ui.register`, `ui.event`, `ui.toast.ack`, `ui.owner_tab` and events to the UI (below) | the `Ui` trait in the CLI |

Other boards, models, windows, services and browsers stay CLI calls in the first version. They move when a second UI
needs them.

A `watch` sends a snapshot first, so a client that reconnects needs no history. Events carry no display
strings that only one UI understands; theme symbols stay data, layout stays the choice of the UI.

### UIs register with vegad

Today the CLI detects one app and calls it. With several UIs the direction turns around.

- A UI connects and sends `ui.register {kind, host, can: ["toast", "focus", "place"]}`.
- vega asks vegad, not the UI: `ui.toast`, `ui.focus {terminal}`, `ui.place {terminal, hint}`. vegad sends
  the request as an event to the registered UIs that can do it. A toast goes to all of them.
  Focus and ordinary placement go to the UI that last reported human input.
  The `ui.owner_tab` method explicitly requests the program host's native app.
- No UI that can do it: vegad answers `ui_unavailable`. For notify this means the `ui` channel is
  unavailable and routing moves to the next channel; the default becomes `[ui, ntfy]` (vega-105f.13).
- A UI reports back with `ui.event`: `placed {terminal, where}`, `human {at}`. `human` is the human focus
  signal of vega-105f.4 item 4: vegad stores the latest timestamp per UI in memory and persists the
  host maximum for `human_at` in its beat. The readers in notify and Uber stay as they are.

herdr-app cannot be changed in one step. Until its mods hold a connection, vegad carries a built-in
herdr-app adapter: the code of `crates/vega-herdr/src/ui/herdr_app.rs`, registered inside vegad as a UI with
`place` and `focus`, plus leased projection toasts below. It moves out when the mods register themselves.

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

### Mod runtime check (vega-105f.25)

The generated `gpui-kit.d.ts` from `herdr-app check` on 2026-12-14 exposes
`net.connect(host, port)` for TCP and `websocket.WebSocket.connect(url)`.
Neither accepts a Unix socket path. `process.run` and `herdr.exec` return a
promise of complete stdout/stderr after exit; there is no child stdout reader.
`cx.spawn` schedules an async task, rather than a child process. The Claude
mods research describes a different runtime and its `socketPath` is not present
in these types. No running app was used to probe capabilities.

Use the projection adapter at `$XDG_STATE_HOME/vega/ui/state.json`. One owner
watches the folder, with a timer for recovery. Parse and compare in async tasks,
never render. The shared terminal inventory remains owned by its existing
producer. The opt-in mod setting is `vega.read-model` (boolean, default false) in
herdr-app shared state (`shared.json`), sampled at app start. `settings()` only
exposes app settings; it does not expose arbitrary mod keys. Set it false and restart the app to return to the old path.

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
- Both `relay install` and interactive `relay start` build PATH in a fixed order:
  the vegad executable directory, the directory of vega found outside agent shims,
  `~/.local/bin`, `~/.local/share/mise/shims` when present, existing Homebrew
  bin/sbin directories under `/opt/homebrew`, `/home/linuxbrew/.linuxbrew` and
  `/usr/local`, then `/usr/bin`, `/bin`, `/usr/sbin`, `/sbin`. Duplicates and
  agent-only shim directories are removed. The installing shell's PATH is never
  copied, so version-pinned mise install directories cannot become stale service
  entries. Tools outside this list need a stable install or shim in it.
- Reinstall rewrites an old login-service PATH for the next login, without
  contacting the service manager or signaling the running vegad. Other `env -i`
  pins stay unchanged. `relay status` reads the installed launchd/systemd file
  and reports missing PATH directories as advisory `login_service.warnings`
  (also printed in text status). The warning does not fail status or restart
  vegad; `relay install` refreshes the future login configuration.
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
  identity startup completes, so health remains available while identity is quiesced and in local mode.
  A busy path is retried every 100 ms for up to 3 s. If startup still fails, the relay logs once and
  retries after 30 s without blocking its other work. `relay status` exposes the API state; `relay check`
  fails delivery for a known missing endpoint instead of omitting it as an old daemon's missing capability.
  `relay --once` does not start the endpoint.
- `crates/vega-api` holds the protocol and the synchronous Unix client, without a mux or broker dependency.
  `vega api` is built into the umbrella, rather than a new executable: it is pointless without vega
  (the built-in rubric in `single-binary.md`). `vega api --help` and `vega help api` describe it.
- All frames have a 1 MiB limit, excluding the newline. There are at most 32 connected clients. Excess
  clients are disconnected. The first request must be `hello`; IDs are strings or numbers and params
  must be objects (omitted means `{}`). Unknown fields are ignored. Invalid frames receive an error;
  oversized or invalid UTF-8 frames then disconnect. Non-watch clients idle for 5 s are disconnected.
  Partial frames have a 5 s deadline. Each write has a 1 s deadline. Client connects and writes have
  2 s deadlines; complete reads have a 7 s deadline. No client I/O runs on a vegad loop.
- Step 2 introduced `hello`, `health`, `inventory.get` and `inventory.watch`. `hello` now returns
  `{version, schema: 1, methods, host}`; the method list includes the additions below. Error replies
  include `code`, `message` and `hint`. Older schema-1 servers omit `host`; clients must allow that.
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
  A concurrently spawned child can retain the old listener between fork and exec even with close-on-exec.
  Startup waits for that reference to disappear; a successful probe never authorizes unlinking the path.
  A controlled helper test retains the listener across the real service self-exec, then releases it after
  the new image reports a failed attempt. Separate tests check foreign listener preservation, slow recovery,
  and close-on-exec before and after Tokio conversion on Linux and macOS.
- Windows has no endpoint yet; `vega api` returns `unsupported`. Named pipes and native inventory/health
  integration are follow-up vega-105f.30. Existing native relay behavior is unchanged.

## Delivery health probe (vega-105f.31)

`relay check` adds a sixth named check, `delivery`. It negotiates `hello` before
calling `delivery.probe {}` on the existing local API. A missing/refused endpoint
or a hello without that method reports "not supported", without publishing. This
keeps old vegads safe. Local/quiesced delivery and inbox-only hosts also report
"not supported". These skips appear in `omitted` and do not fail the report.
A supported probe that fails or times out fails the delivery check.

Between the inbox subscription and the first turn of the delivery loop, vegad starts
its workers; under load that took about a minute on proteus (2026-12-14). A probe in
that window is not published: it reports "not ready" in `omitted`, so the check at
the end of an install does not fail on a restarting vegad. A loop that has not served
a turn 180 s after broker setup fails the check with `delivery_not_ready`.

The API uses the active relay's broker connection to publish exactly one core
message to `vega.inbox.<host>._vega_probe_<nonce>.<host>`. This has the same broker,
connection, host ACL and subject shape as real mail. The real inbox subscription
handles it at the start of its delivery dispatch, before logging, supervision,
notifications, recipient lookup or terminal work. Only an exact pending nonce,
subject, payload and marker can complete the waiter. The API replies with
`{supported, detail}`; the observing daemon confirms receipt in memory rather
than publishing a reply. This checks broker ingress and the live inbox
subscription/dispatch. It does **not** check JetStream persistence, durable
consumer fetch/ack, history, recipient resolution, pointer scheduling, terminal
typing or UI delivery. Terminal typing is never exercised.

The publication sets `Nats-Expected-Stream: *`. Stream names cannot contain `*`,
so every matching JetStream stream rejects storage before committing a message
([broker implementation](https://github.com/nats-io/nats-server/blob/main/server/stream.go)).
Core subscribers still receive it. It bypasses the history publisher and has no
reply subject. There is no inbox/archive entry, temporary stream, consumer,
notification or terminal input, including after timeout or caller cancellation.
No delete or purge permission is needed, and cleanup cannot depend on a broker
round trip. Scratch-broker tests assert that inbox and history message counts,
last sequences and consumer counts remain zero after pass, timeout and cancel.

The reserved recipient prefix is rejected by shared mail subject parsing. Expired
or malformed probes are discarded before mail handling. Other hosts' vegads,
including old ones, subscribe only to their own host's inbox; they cannot receive
this loopback. A same-host old daemon cannot receive a probe because capability
negotiation precedes publication and the relay lock admits only one daemon.
Archive readers see no probe because it is never stored. No broker configuration
or permission change is needed for mail-capable hosts.

At most sixteen waiters exist. A four-second API deadline includes publishing
and receipt; an RAII guard removes the waiter on every outcome and cancellation.
The relay holds the probe context only while serving its inbox subscription.
Health reads and this API client run concurrently. API connect, hello and probe
share the existing five-second probe budget; the report retains its six-second
budget. No daemon is started or restarted. The install health hook is unchanged.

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
- `ui.event {event: "human", at}` accepts nonnegative integer Unix milliseconds, at most 5 s in the
  future. It retains the maximum reported value per UI and persists the host maximum, as described
  below. Human events also work on an unregistered one-shot connection; those events do not identify
  a UI and therefore do not change focus/place selection or advertise any capability.
  A `placed` event can also be unsolicited; only the latest placement report per UI is retained.
  Focus and ordinary placement select the latest human timestamp.
  Ties select the most recent registration. Toast fans
  out to all capable UIs and succeeds if at least one acknowledges.
- The built-in herdr-app adapter handles `ui.owner_tab` directly and serves as fallback
  for focus and ordinary placement. It has no human timestamp and uses the leased
  toast projection below. For ordinary requests the adapter detects reachability
  with `ui::detect`, excluding the offline inherited-space case.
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
- `vega mux run --tab` sends `ui.owner_tab {terminal}`.
  This request specifically targets the owner's native herdr-app adapter,
  bypassing generic UI selection. The adapter verifies the live standalone
  terminal, sets its space label once and confirms the tab in the host's
  app. It reports the observed space and tab in `where`. A failure leaves
  the program running. This separate method makes older servers return
  `unknown_method` instead of handling a new hint as ordinary placement.
- After enabling, check `vega api call health`, spawn a terminal and a worktree terminal, and run
  `vega mux next` for a waiting terminal. With two connected test UIs, report human input from each and
  verify selection and toast fanout. With no UI, focus must report `ui_unavailable` while spawn succeeds.
  Verify the existing project/space hints in the sidebar. Restart-free rollback is `ui = false`.

## Human input writer (vega-105f.27)

`ui.event {event: "human", at}` now writes the host maximum to
`$XDG_STATE_HOME/vega/uber/human.json` (`{at}` in Unix seconds). This is the
existing host beat source, independent of an Uber claim. The API replies only
after the atomic write succeeds. A write failure returns `human_unavailable`;
retrying the same input is safe. Writes run in a blocking API task, off the
relay loops and API executor. Older and duplicate events never move the host
clock backwards; events in the same second need no new file write. The saved
maximum survives vegad restarts. UI ordering retains millisecond precision.

A client can report host input with a one-shot `vega api call ui.event` without
`ui.register`. It cannot report placement/completion for another UI, revive a
disconnected registration, or steal focus/place selection. A registered UI's
human event updates both its own selection timestamp and the host maximum.
Neither path needs a running herdr-app, a mux terminal, a read-model lease or
`api.ui = true`. These explicit reports also work on a headless host.

The next successful registry reconcile publishes `human_at` in the host beat.
Its normal interval is 15 s, so reporting-to-beat delay is up to one interval
plus API/file and registry I/O time while those services are healthy. Broker
outages, failed reconciliation or quiesced publication can delay it longer;
inbox-only hosts intentionally publish no registry beat. The field is a
historical input time, not the current beat time. Stale input is retained and
cannot become fresh by renewing a beat. Existing notify and Uber readers are
unchanged; newer input on another host still ends the Uber engaged window.
The latency before an explicit report depends on its client. The macOS
source below runs independently of client reports.

### herdr-app input survey

A scratch `herdr-app check` on 2026-12-14 generated gpui-shell 0.7.1 typings.
`on_window_mouse_up` passively observes releases anywhere in the window,
including terminals; `on_window_mouse_move` observes pointer movement.
`on_key_down`/`on_key_up` follow only the owning element's keyboard focus path.
A status mod cannot observe keys typed into terminals. Existing mods use local
click/key and InputState change/submit handlers. `focused()` also changes on
programmatic focus commands, so it is not evidence of human input. There is no
app-wide input timestamp export in the checked API. Mouse-only reporting would
miss the main keyboard workflow and cannot provide this signal.
No mod reporter, rate limiter, lease timestamp or shared-setting change ships
here. `vega.read-model` on/off behavior is unchanged.

### macOS desktop input (vega-105f.36)

With `api.ui` enabled, a full registry publisher on macOS samples input
only while herdr-app accepts a local socket connection or a UI registration
is live. A watch, lease, terminal, focus change or stale socket file cannot
enable sampling alone. A registered UI needs no specific capabilities.
`vega.read-model` may be off. With `api.ui` off there is no automatic
sampling. Explicit human reports work in either case.

The existing registry tick queues one observation, coalescing overlaps.
A blocking worker checks the gate, including a bounded app connection
probe when needed, then queries CoreGraphics in the login session. There
are no child commands, event taps, key contents, window names or cursor
coordinates. The [HID system state](https://developer.apple.com/documentation/coregraphics/cgeventsourcestateid/hidsystemstate)
covers hardware input across the desktop, including **other apps**.
It cannot attribute activity to a window or select which UI gets focus.

The first nonzero sample sets a baseline. Later samples require an increase in the
[hardware input count](https://developer.apple.com/documentation/coregraphics/cgeventsource/counterforeventtype(_:eventtype:)).
Both the counter and the [elapsed time](https://developer.apple.com/documentation/coregraphics/cgeventsource/secondssincelasteventtype(_:eventtype:))
use [the any-input token](https://developer.apple.com/documentation/coregraphics/event-source-token).
vegad subtracts the elapsed time from the sample time. An unchanged counter,
a reset or an invalid clock cannot refresh the input time. A missing UI, disabled source or
invalid observation at a tick clears the baseline. A gap over 60 s needs a fresh
baseline. UI events and the sampler share the same monotonic maximum and
atomic file writer. Only seconds reach the registry.

After a baseline, input reaches the local file within one normal 15 s beat
interval and a successful beat within two intervals (30 s), plus scheduling
and I/O time. Startup and a lost baseline need one additional tick.
Sampling is queued at the start of a registry round. A failed publication
can delay the beat even after the local file advances. Offline rounds and
inbox-only hosts skip the sampler. Linux has no automatic source.
[IdleSinceHint](https://www.freedesktop.org/software/systemd/man/latest/org.freedesktop.login1.html)
is an idle-state transition and cannot timestamp typing.

For Mac validation use a scratch launch agent in the login session with
isolated configuration and state. With the source enabled and an app or
registered UI, wait one tick, type into a terminal, wait two ticks, then
move or click the mouse. Check `uber/human.json` and the beat for each
advance. Wait two ticks without physical input and check they stay fixed.
Repeat with the UI gone and with the source disabled. Check both read-model
settings, explicit newer and older events, and that no permission prompt
or UI selection change occurs.

A read-only `hc --help` check and `docs/design/hc-migration-inventory.md` survey
found no exposed last-input time per terminal or client. The draft quiet-period
setting mentions internal input tracking; it is not a timestamp API. No hc
runtime probe, terminal input or live app operation was used.

## Step 4 implementation (vega-105f.25)

- `attention.get` / `attention.watch` return `{schema, rev, rows, errors, age_ms,
  sources, stream}`. Optional `project` and `host` filter the rows. Original badge
  timestamps, decisions and waiting panes stay intact. Remote panes are qualified
  with their machine. Failed sources retain good rows until their original 60 s
  expiry. A successful empty source clears its rows.
- `machines.get` / `machines.watch` return name, label, mux backend, vegad observation, paused and
  keychain state, plus the keychain projection. Stale keychains become unknown.
  Machine discovery runs once per background refresh. This adapter uses the
  current hc backend. A missing peer beat means unknown, not stopped.
- `project.overview {project}` returns asks, CI, capacity, beads sync, UAC/agent
  records and bead counts. CI and sync use their existing Rust stores. Asks and
  UAC records use vegad's cached registry view and note history. Capacity uses
  the existing source adapter and resets ledger. Counts use background
  `bd status --json` per provisioned local checkout, with a 3 s deadline in replication mode.
  After [central cutover](vegad.md#beads-sync), `sync` carries schema 2 clone health
  rows with `mode` and `endpoint` on each row. Failed reads clear affected rows or
  counts. Check `sources` for errors. The health report has a 7 s deadline and each
  requested summary has 5 s.
- `steering.get {project, bead?}` reads the full project ID on its owner host.
  It validates the saved local UAC checkout and Beads health, then runs a time-bounded
  read-only Beads query. BoardV1 includes the one open tracker card, Decisions,
  Ready, Active and Held. Optional bead ID returns TicketV1, including blocked,
  closed and epic tickets. Both carry schema, revision, mode and reasons. Missing
  evidence is unknown. `configured_mode` is off (default), preview or live;
  effective `mode` follows preview/live only on the configured owner without a
  durable stop latch, otherwise off. `dispatch_reason` explains the result. Labels alone cannot
  authorize dispatch. Reads reconcile pending receipts and retire observed closures
  in the local journal, but never write Beads. Unexpected label changes persist as
  unknown-actor conflicts even if labels later revert. `steering_blocked` and
  `unresolved_actions` expose project-wide pending/conflicting intent. No status cursor, mail acknowledgement or model wake changes on read.
  Missing/duplicate trackers and read errors fail explicitly. Work retains its last
  card and marks it stale 30 seconds after the last successful scan, on render. Card edit time is
  independent of scan time. `qualified` lists ready Go tasks in priority/creation/ID
  order; each ticket has `qualified` and `selection_reasons` from the same pure
  selector the preview worker uses. `dispatch_preview` is the latest recorded
  scan, including triggers, qualification reasons, `would_wake` and any read error.
  `would_start` is explicitly provisional under current slots, UTC-day counts,
  fresh Codex capacity and default bead tiers; unknown capacity leaves it empty.
  `launch_reasons` explains exclusions; no scan authorizes a start.
  `dispatch_state` exposes the pending request, retained dispatches, daily count
  and stop reason. Reading it never acknowledges a request.
  `last_dispatch_success` and `next_check` are UTC epoch milliseconds or null;
  `next_check` is the nominal tick (a failure backoff may delay the scan).
  `dispatch_stale` marks a prior successful check older than ten minutes while
  preview or live is enabled. These are separate from Work's 30-second scan freshness.
  Preview scans run off the relay loop every staggered five minutes or on explicit
  decision-answer, red-main, sentinel-done/blocked and Work-action events. Preview
  only records local evidence. Live revalidates authoritative facts and requests
  UAC review; it never claims or starts anyone. Scans release the journal lock
  while reading Beads and reject snapshots changed by concurrent steering actions.
- `steering.preview {project, bead, action}` and `steering.apply {project, preview}`
  are Work's manual Slayer controls. Agents never call apply or change steer:*.
  The socket trusts the mod; it cannot authenticate a human click. The configured
  project owner must match the host's saved UAC checkout and Beads health. Preview
  returns SteeringPreviewV1 with a durable confirmation ID, revision, target label
  diff, affected children, exclusions, blockers, workers and Go that would emerge.
  Confirm rechecks revision and children; a change returns a fresh preview requiring
  another click. Applied IDs are idempotent. Pending writes commit before Beads IO,
  verify afterward and reconcile by ID. Conflicting/uncertain writes keep the old
  Hold until a verified action resolves them. Only target steering labels change;
  epic Go records direct child membership, while Hold follows the current subtree.
  State is in `$XDG_STATE_HOME/vega/steering.sqlite`; configuration and the accepted
  close/reopen scan limit are in [Beads steering](beads-steering.md).
- `notes.list` / `notes.watch` return note rows with unread state and source
  errors. Optional project/host filters match exact values. `notes.read` and
  `notes.clear` accept `upto: {host: id}`; omission uses the cached list's newest
  IDs. They advance this viewing host's watermarks. Open asks stay visible.
  Changes appear on the next projection refresh. Remote history refreshes in
  the background and retains its last good cache on failure.
- Workers sleep with no demand: no source calls, model builds, publications or
  writes. Demand is an open attention/notes/machines watch, a read in the last 30 s, or
  `ui.want {ttl_s, projects?, client?, toast?}`. Leases last at most 300 s; zero revokes
  that client's lease. Omitted projects means no per-project source work.
- With demand, fast sources are sampled at most every 2 s. A separate worker
  refreshes each requested host-wide source at most once per 60 s. Per-project
  bd status runs only for projects named by overview reads or leases, also at
  most once per 60 s. It cannot stall fast sources or API health.
  Process and broker sources stay disabled until identity startup passes.
  `sources` reports successful observation time, attempted time on error, elapsed
  milliseconds and errors. API reads calculate source ages; projections expose
  the same timestamps through heartbeat metadata. Missing observations stay null/unknown. CI's `polled`,
  quota `sample_age` and badge `at` retain source age. No read request starts a
  process, reads source files or connects to the broker. Notes mutations write
  watermarks in a bounded blocking task.
- Attention, notes and machines watches snapshot first (sub 3, 4 and 5), then coalesce to the
  latest revision. Events share the inventory connection's 2 s minimum spacing.
  Heartbeats continue every 5 s. Section revisions ignore sample timestamps;
  capacity changes do not invalidate attention subscriptions.
- `read-model.js` is staged into each mod beside `terminals.js`. It watches the
  projection with timer recovery and keeps parsing outside render. Shared values
  change on a material revision or availability change. Projected badges are
  marked as already aged by vegad, avoiding a shared broadcast just to renew a
  timestamp. A projection outage clears them. The existing inventory writer and
  publication cadence stay unchanged. Data timers read only the small
  `ui/state.rev` heartbeat; the full snapshot is parsed only when its revision
  changes. Each active reader renews a 120 s lease with one CLI process per
  minute, naming the focused project or its open project window. Closing a view
  cancels its renewal timer; its demand expires without a shutdown process.
- The projection writer follows inventory's material-change rule: `state.json`
  changes only when material data changes, at most every 2 s. Timestamps, ages,
  poll times and countdowns live in heartbeat metadata. `state.rev` is replaced
  every 5 s while demanded. Its deadline marks availability; when demand expires,
  both files are left untouched and the reader shows unavailable after that
  deadline. No inactive marker write or periodic idle heartbeat is needed.
- The persistent shared mod setting `vega.read-model: true` enables the status
  line and project Overview at the next app start. Missing/false keeps their old
  commands. Rollback: false, then restart the app. No live reload is needed or
  performed. The legacy dismiss timer stays only in the old path. The opt-in
  path reports viewed waiters and vegad reconciles them as described below. The
  vegad starter code is unchanged by this step. The opt-in
  reader requires an already running vegad. Other tabs and actions retain their
  commands. The inventory path comes from its existing startup call, including
  XDG overrides. The lease reply can also supply the projection path after a
  daemon restart. Data reads start no processes; lease renewals are the explicit
  one-minute exception. Showing projected toasts also starts a bounded acknowledgement call.

Project quota, CI and bead counts are local observations. For a project seen only
on a remote host these fields are null, with `local: false`, rather than the
app host's quota presented as that remote project's quota. Registry attention,
asks and UAC records remain available. Remote telemetry needs its own publisher.

After deploying, the Slayer should enable at a planned app start. Check badges,
a remote waiting pane, focused-project status segments, keychain state, and the
Overview's asks, CI, quota and bead counts against the old views. Check that the
5/15 s data timers start no vega/bd/hc/python processes, and each reader starts
only one ui.want renewal per minute. A stale or
missing projection must show unavailable/unknown and recover when fresh. Toggle
false and restart to check the old path. This switch is independent of `api.ui`.

### Built-in toast projection (vega-105f.33)

The status mod advertises `toast: true` on its existing `ui.want` lease only
when `vega.read-model` is true. Project windows leave it false. Ordinary cached
reads, watches and data-only leases do not advertise toast. Expiry or revocation
removes the capability, even if other read-model demand remains. A stopped app
can leave its 120 s lease behind; that lease permits an attempt, never delivery
without acknowledgement. With the setting off, no new toast lease, toast file
reads, toast timers or acknowledgements start. Existing leases expire normally.

Pending toasts use the small sibling `ui/toasts.json`, schema 1 with a `toasts`
array. Each row has `id`, `title`, `text`, `class` and `expires_at_ms`. IDs are
unique across daemon restarts. Class is info, success, warning or error; title
is at most 256 bytes and text at most 4096 bytes. The queue holds at most 32
rows; a full queue is unavailable instead of evicting an undelivered row. It is
memory-only and a daemon restart abandons pending requests. Rows expire after
4 s, including time spent publishing, and are removed after acknowledgement or
expiry. Expired rows in a file left by a crash are ignored by the mod.

This sibling keeps the full state revision and 2 s material snapshot cadence
independent of toast arrivals. It is atomically replaced only on a queue change:
no writes while idle, no periodic timestamp writes, no replacement for duplicate
or unknown acknowledgements. File work runs in blocking API tasks, off the relay
loops. Expiry owns its cleanup even if the requesting connection goes away.

Only the status mod consumes the sibling, from async tasks on folder wakes and
a 1 s recovery timer. No parsing or file I/O runs in render. No acknowledgement
process starts for an empty queue. A batch uses
`vega api call ui.toast.ack '{"ids":["<id>"]}'` with a 2 s mod timeout; at most
32 IDs fit one batch. The method is independent of socket UI registration and
is idempotent. It removes live rows and completes their pending requests.
Unknown, expired or already acknowledged IDs do not claim delivery.

The app's `localStorage` ledger reserves an ID and awaits `flush()` before the
native `herdr.notify` call. After the call it records shown and flushes again,
then acknowledges. Projection rewrites and app restarts retry acknowledgements
for shown IDs without showing again. Reserved IDs are never shown again or
acknowledged as shown. The ledger prunes expired IDs and holds at most 256 live
IDs; at capacity the reader skips new rows until space expires, rather than
forgetting IDs that could replay. A crash between reservation and display can
lose a toast; it receives no acknowledgement and notify can use fallback.

Decision: `ui.toast` succeeds only after an acknowledgement, within the existing
4 s registry deadline and the notify channel's 5 s total budget. A fresh lease,
queue write or late acknowledgement is insufficient. The projection participates
in fanout alongside registered socket UIs; one successful UI is sufficient.
Missing, expired, overloaded, unwritable or unacknowledged projection delivery
returns `ui_unavailable`. A lost acknowledgement after a visible toast can cause
fallback to another channel. This is deliberate: the receipt confirms the app
accepted the native toast call, not that the human read it. There is no human
input event or notify-ask acknowledgement in this protocol.

### Steady-state cost

With the switch off and no other read/watch/lease demand, this read model adds
zero child processes and zero file writes per minute. After disabling, outstanding
mod leases expire within 120 s; direct API reads expire after 30 s. Existing
inventory and legacy mod work are independent of this count.

With V active readers and P distinct requested local projects, direct process
starts are bounded by V lease renewals plus three host-wide children (one hc
discovery and two quota reads) plus P bd status children per minute. Registry
notes use at most one broker read batch per minute; CI and sync use Rust stores.
A scratch test with one demanded project and another registered but unrequested
project counts four vegad children per minute, and no status call for the other
project. One status reader therefore costs five direct processes per minute;
status plus Overview for the same project costs six. Startup discovery and
the commands' own internal work are outside these steady-state direct-child counts.

For unchanged material data there are zero state.json replacements per minute
after the first snapshot, and twelve small heartbeat replacements per minute.
The toast sibling adds zero idle writes and zero idle processes; its enabled
status reader reads the small sibling once per second for missed-wake recovery.
Toast arrivals and successful acknowledgements each cause a material sibling
replacement, and acknowledgement batches add one short CLI process per batch.
Actual material changes can cause at most thirty snapshot replacements per minute.
A simulated minute without demand asserts zero source calls, builds, publications
and writes; another asserts one initial snapshot and twelve heartbeats for an
unchanged model. These checks use the production scheduler and writer.

### Source cost measurement

Measured on 2026-12-14 with the installed CLI, `nice -n 10`, an empty scratch Git
checkout, private HOME/XDG directories and HC_SESSION, an unreachable fake broker
address and empty capacity fixtures. No live app, core or provider was used.
These are cold empty/error path costs, not estimates of a populated host:

| Existing command | Milliseconds | Exit |
| --- | ---: | ---: |
| `vega notify list --project <id> --json` | 20 | 0 |
| `vega ci --project <id> --json` | 80 | 0 |
| `vega capacity --json` | 13 | 0 |
| `vega bd status --project <id> --json` | 14 | 0 |
| `vega uac --json` | 42 | 1 (no UAC in scratch checkout) |
| `bd status --json` | 128 | 1 (no scratch Beads database) |

Capacity can wait 3 s for each parallel token-burn child; notes can wait 4 s for
the broker. Populated bd costs depend on the database; its background deadline
here is 3 s. None belongs in a synchronous API read. Live timings remain visible
in `sources` for the deployed workload.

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
5. **Jobs back to vegad.** Waiting reconciliation moves behind read-model demand
   (vega-105f.26). With `vega.read-model` false, the sidebar keeps its existing
   1 s dismiss timer; without read/watch/lease demand, vegad does no reconcile.
   With the setting true, the mod removes that timer. The existing navigation
   loop samples focus in memory every 300 ms, shared across sidebar copies, and
   reports `ui.event {event:"viewed", terminal, at}` once per projected waiting
   episode when its terminal is focused. No turn/seen/dismiss decision stays in
   that mod path. Missing focus notifications in the checked mod API require
   this cheap sample; it starts a process only for a new focused waiter, rather
   than per sample. Report failures leave the explicit dismiss action available.
   `viewed` accepts registered UIs and one-shot API callers. It requires existing
   read-model demand and cannot create or renew demand. `at` is Unix milliseconds;
   events older than 15 s are ignored and more than 30 s ahead are rejected.
   The pending focus facts are bounded to 128 terminals and consumed at the next
   fast sample. They are separate from `human` and do not update human activity.

   vegad uses its existing published inventory (agent turn and `herdr.seen`,
   excluding `vega.window` terminals) and fresh attention rows. It captures the
   initial seen value and initial turn per project/parent-host/waiting-pane
   episode. Only a child's `silent` and `asking` qualify. A UAC's own
   `waiting_panes` entry carries `uac: true` and clears when the UAC works.
   The inbox-only relay sends display fields alone, so a live `vega.role=uac`
   label also excludes a pane from dismissal. A seen value at least as new as
   the initial turn becomes viewed if it increased since the first sample, or
   if a UI reported focus and seen covers the current turn. A later turn beyond
   that viewed value schedules one dismiss. Unseen output, viewing alone, live
   input dialogs, stale badges, and missing inventory cannot dismiss. The fast
   read-model worker decides; the existing slow worker performs queued actions
   outside API and projection I/O. Both workers sleep without demand. Episodes
   disappear with their source waiter, and demand expiration drops pending work.
   A failed action stays visible for explicit retry. Successful actions disappear
   from the projection while the source badge catches up.
   Projected rows ignore legacy UI cleared flags, which otherwise outlive the
   disabled timer and could hide a new episode. Explicit dismiss still uses its
   existing action command; projected visibility follows the next source update.

   A local action resolves the same parent record and calls the same
   `state::dismiss` as `vega mux dismiss`: silence is removed, the last brief is
   answered, and done/park records stay. Legacy and daemon dismissals of the same
   episode are idempotent. Mirrored rows retain the existing bounded remote
   `vega mux dismiss` primitive through `Mux::exec` on the parent record's host;
   it runs only for an actual dismissal, never on a background poll. No new
   always-on process or inventory producer is added.

   `focused()` also changes for programmatic `pane.focus` commands. `viewed` is
   no proof of human input; that is the behavior of the old reconcile and stays.
   Future UIs supply their own focus facts through this event.

   Removing the local and remote vegad starters from the mod is deferred to
   vega-105f.35. Precondition: login service verified on every host, including a
   real login. The starter code remains untouched until that follow-up.
6. **Human input.** vegad persists `ui.event` human reports into `human_at` (vega-105f.27).
   macOS can also sample HID activity behind the local UI gate (vega-105f.36).
   A mod cannot observe keyboard input across every terminal.
7. **Clean up.** Remove the inline Python readers and the direct `hc` calls from the mods; update
   `docs/design/herdr-app-ui.md` (its "Data path" section already describes hc labels that the mods no
   longer read).

The vega TUI (vega-105f.20) can start after step 4 and needs no projection file.

## Machine and health subscriptions (vega-105f.39 and vega-105f.40)

Use two named methods, `machines.watch {}` and `health.watch {}`, rather than a
new generic topic protocol. They extend the existing get/watch pairs and make
capability detection independent for each section through `hello.methods`.
Their work differs: machine discovery needs the demand-driven read model;
health only samples the existing inventory publication and relay health atomics.
A health-only subscriber never starts the read-model workers or source adapters.

Both return `{sub, snapshot}` first. Machines use sub 5 and `machines.changed`;
health uses sub 6 and `health.changed`. Snapshots and changed events carry a
material `rev`. Machines have the same shape as `machines.get`, including source
errors. Its revision includes machine source errors and recovery, but excludes
source timestamps and unrelated section changes. A machine watch holds the
existing machine source demand until disconnect. All readers share the same
60 s source schedule; adding watchers starts no producer per subscriber. The
existing 30 s read leases still apply during initial cache warmup or failed setup.

Health snapshots contain the fields of `health` plus `rev`. Broker state, mux
state, version and availability of inventory/loop observations are material.
Uptime, inventory age, loop timestamps and loop duration are diagnostics sampled
with the snapshot; clock movement alone never emits a change. Clients needing a
fresh diagnostic sample can call `health`. No health producer runs without demand;
only connections watching health sample it on the existing endpoint tick.

These subscriptions share the connection's one-change-per-2-s budget with
inventory, attention and notes, with fair selection and latest-value coalescing.
A connection gets a heartbeat after 5 s without an event; a heartbeat is a
connection liveness signal, not one event per topic. Repeating a watch replaces
its subscription on that connection. Disconnect removes all watch state. The
existing 32-client, 1 MiB frame and 1 s write bounds apply; slow consumers are
disconnected. Health is available before the first inventory or UI snapshot.

`hello.host` is resolved once at endpoint startup with the same post-host resolver
as vegad (process override, saved vegad environment, then normalized short host
name). It identifies the local endpoint, not a remote target. This additive field
needs no schema bump. A UI uses it for registration; old clients ignore it and
new clients tolerate old replies without it.

## Terminal UI proof of concept (vega-105f.20)

The `vega tui` dashboard in `plugins/tui` uses one Unix `vega-api::Client`
connection. It uses snapshot-first `inventory.watch`, `attention.watch`,
`notes.watch`, `machines.watch`, `health.watch`, `ui.register`, `ui.event` and `ui.focus`.
It displays local inventory terminal IDs, agent kind/name/status and attention
waiting state, plus attention, notes and machines views. Notes are read-only.
Filtering and selection are local. It never reads a projection or state file,
starts vegad, or calls hc, Rex or another vega CLI.

It registers only `toast`; it cannot honour incoming focus or placement.
The focus key requests `ui.focus` from another capable UI and displays
`ui_unavailable` when none exists. Every own key input reports `ui.event human`
with its original timestamp. Toasts appear in the status line and receive a
`done` receipt only after drawing; an undersized terminal sends a failed
receipt. Receipts and focus commands carry local connection generations so
queued work cannot acknowledge or act on a different connection after reconnect.

Watches are never polled. When `hello.methods` lacks a section's watch, that
section falls back to timed reads: health once per 5 s and machines once per 60 s.
Advertised watches retry failed initial setup once per 5 s. Heartbeats cause
no redraw. Disconnect clears stale views, shows `vegad not reachable` and
reconnects with 100 ms to 5 s backoff. Exit and panic restore the terminal.
Ratatui 0.29 and Crossterm 0.28 provide one backend and a render test backend,
without an async runtime. The first cache-assisted release build after building
vega-api took 6.37 s on proteus; the added stripped binary is about 1.0 MiB.
`plugins/tui/README.md` records measurement conditions and test coverage.
The client adds a bounded readability wait, preserving queued and partial
frames so the socket owner can service input without another connection.

Machine/health watches and local host identity are implemented by vega-105f.39 and vega-105f.40. The default
registry label comes from `hello.host`, falling back to `local` with an older
vegad. `--host` overrides that label; it does not select a remote endpoint.
No file or CLI fallback is used.

## Live terminal attachment (vega-105f.38)

The Unix TUI offers a separate `vega tui --attach <terminal> [--observe]`
mode. It uses only the local API. Ctrl+] detaches. The dashboard, its focus
key and its reconnect policy are unchanged. Ctrl+] works as a control byte,
a [Kitty key event](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) or
an [xterm modifyOtherKeys sequence](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html). This viewer needs no registered
UI. It requires the owner's `api.ui` switch, off by default. Disabling it
refuses new views. Existing views end when the connection closes.

Open a fresh same-user socket and negotiate schema 1 with `hello`. Check
`hello.methods` for `terminal.attach`. A view uses the entire connection.
In Rust, `vega_api::Client::attach` consumes the client and returns a
`terminal::Attachment` with `receive`, `input`, `resize` and `detach`.
Keep draining events between writes. The synchronous client queues at most
32 events during calls. The one-shot `vega api call` does not keep a view open.
Active watches, UI registrations and outstanding requests cannot share it.
A client running inside a terminal should supply its own ID as `caller`
(the TUI passes HC_TERMINAL_ID when set). Use exact local inventory IDs.
The server accepts bare, backend-prefixed and local owner-qualified IDs,
checks the active mux and rejects a matching caller and target. Without a
caller it cannot detect self-attachment. Remote targets and
backends without streaming support are unavailable. The first adapter is hc.

```json
{"id":2,"method":"terminal.attach","params":{"terminal":"hc:local/t7","caller":"t1","cols":100,"rows":32,"observe":false}}
{"id":2,"result":{"sub":7,"observe":false}}
{"event":"terminal.output","sub":7,"data":{"bytes":"aGkNCg=="}}
{"id":3,"method":"terminal.input","params":{"bytes":"YQ=="}}
{"id":3,"result":{}}
{"id":4,"method":"terminal.resize","params":{"cols":120,"rows":42}}
{"id":4,"result":{}}
{"id":5,"method":"terminal.detach","params":{}}
{"id":5,"result":{}}
```

- The example host is `local`. Send an explicit boolean `observe` and
  positive 16-bit `cols` and `rows`, at most one million cells. Observers
  can receive `terminal.resized` events with `{cols,rows}` before a new paint.
  They receive `read_only` on input or resize. An interactive attachment can
  change the live PTY size and send keystrokes to the running program.
- The attach reply precedes the initial screen bytes. Each input or output
  carries 1 to 16384 raw bytes in standard padded base64. Feed the bytes in
  order to a terminal emulator. Escape sequences and UTF-8 can span events.
  The server never projects or stores the stream. Output events may
  interleave with subsequent replies. A successful input or resize means
  the transport accepted the write. It gives no program-level guarantee.
- Detach ends only this view. A mux close sends `terminal.closed` with
  `{reason:"closed"}`. Transport loss may send `{reason:"disconnected"}`
  or simply end the socket. Discard the connection on any transport error.
  A new viewer must explicitly attach again. Never replay mutations.
- The existing client cap, line limit, peer checks and one-second write
  deadline apply. Allow five seconds to attach. A partial client line has
  a five-second deadline. Quiet attachments have no idle expiry. Every
  backend connection belongs to its API socket. The adapter limits an
  early paint to 256 KiB and returns credit only after forwarding output.
  Dropping the socket releases the transport even during a partial frame.
  No terminal kill or remove operation is involved.

The hc adapter negotiates the pinned RPC schema's framed hello and
`terminal.attach` over `hc connect`. This uses hc's usual local startup
policy. The adapter checks the returned terminal and
channel before forwarding any bytes. See the [hc frame format](https://github.com/herdrdev/herdr-core/blob/v0.1.23/crates/herdr-core/src/wire.rs)
and [attach handshake](https://github.com/herdrdev/herdr-core/blob/v0.1.23/crates/herdr-core/src/attach.rs).
Independent clients only need the JSON-lines contract above.

## Notify UI channel (vega-105f.13)

Notify's `ui` channel and `mux next` toasts use the same registry client. Connect, hello and the toast
call share a five-second deadline, covering the registry's four-second request deadline.
`ui_unavailable`, transport errors and timeouts make the channel unavailable. Notify tries its local
fallback route; `mux next` ignores toast failure. Neither starts vegad or depends on `api.ui`.
The name `toast` in notify configuration remains an alias. No UI registers toast on a real host yet;
that follows in vega-105f.25. The built-in adapter still advertises focus/place only.

## Not verified

- Unix sockets and streaming child output are absent from the checked mod runtime; see above.
- What `watchFolder` uses on Windows, and the non-Unix branch of `herdr_app::reachable()`.
- Passing a listening socket across exec is not used. Step 2 tests rebind and reconnect with the real
  service lock and self-exec function in scratch XDG directories.
- Populated-host source costs: scratch costs and deadlines are above; deployed timings are reported per source.

## Decisions

The Slayer approved these on 2026-12-14.

1. Framing: JSON lines on a local socket. HTTP and WebSocket come with the web UI, as a gateway in vegad.
2. The CLI without vegad: terminal primitives keep working directly against the mux.
3. Projection files stay as an adapter for herdr-app if its mods cannot hold a connection.
4. Other hosts: a UI reads and acts on them only through its own vegad and NATS, not through `hc exec`.
5. First version: the method table above. Other boards, models, windows, services and browsers stay CLI calls.
6. Focus and place with several UIs: the UI with the latest human input wins.
7. The health check is the first step, before any switch.
8. Order of the epic: health check, vegad login service (vega-105f.14) and this API, then Rex, then the
   single binary.

Live dispatch methods use the same box-level socket trust as Work. CLI callers
supply the verified current terminal identity; this is not a human authentication
boundary. All mutations require the configured owner and healthy owner checkout.

- `steering.dispatch {project}` reads request, dispatches, starts_today and stopped.
- `steering.ack {project, caller:{host,pane}, sequence, revision, ack}` accepts
  `{action:"start",bead,tier}` or `{action:"refuse",reason}`. Optional unused fields
  are null. A start reserves a dispatch ID atomically; it neither claims nor spawns.
  Exact replay returns its original receipt, while stale/different acks fail.
- `steering.guard {project,bead,dispatch?,phase,caller,...}` supports check_launch,
  launch, receipt, failed, resume, recover, recovered, merge, push, close and landed.
  Launch also takes tier/name/machine/branch; receipts require pane/nonce; failure
  and landed results take result. Dispatch ID is mandatory for an unsettled bead
  except landing, which resolves it from the bead. Fresh owner facts, effective
  intent and admission are checked on launch/recovery; landing rechecks Hold on
  merge, each push attempt and close. Unknown receipts retain slots.
- `steering.stop {project,caller,reason}` persists the stop latch, writes mode off
  and queues review. `steering.reset` uses the same shape, requires mode off and
  audits the review without enabling live or clearing dispatches. Both require
  the current UAC. A stopped project still delivers its stop notice.

See [Beads steering](beads-steering.md) for admission, delivery evidence, seven-day
preview activation and recovery limits. All methods return structured errors;
steering failures leave the API connection usable.
