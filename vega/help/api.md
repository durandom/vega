Call the local vegad API. This command never starts vegad.

Usage:
  vega api call <method> [json]
  vega api watch <method.watch>

Replies and watch events are JSON lines. Watch prints the subscription reply
(including the snapshot), then events. After a disconnect it reconnects with
backoff and prints a fresh subscription snapshot. Ctrl-C stops the watch.
The first request on every connection is hello (schema negotiation).
Watch accepts any advertised method ending in .watch, including inventory.watch,
attention.watch, notes.watch, machines.watch and health.watch. An empty method
list falls back to the original inventory, attention and notes watches.
Hello returns version, schema, methods and host: the local vegad post identity.
Use host for ui.register; older schema-1 servers may omit it. Discover optional
methods through hello.methods. Health is available before inventory is ready.
health.watch {} returns sub 6 and a health snapshot with rev, then health.changed.
Health revisions track status and observation availability. Uptime, inventory age
and loop timing alone do not emit changes; call health for fresh diagnostics.

Examples:
  vega api call hello
  vega api call health
  vega api call inventory.get '{}'
  vega api watch inventory.watch

UI methods:
  ui.register {kind, host, can: ["toast", "focus", "place"]}
  ui.event {event: "human", at: <Unix milliseconds>}
  ui.toast {title, body, class?: "info" | "success" | "warning" | "error"}
  ui.toast.ack {ids: [<projection toast id>]}
  ui.focus {terminal}
  ui.owner_tab {terminal}
  ui.place {terminal, hint: {kind: "tab" | "space" | "background", name?, parent?}}

A UI registers on a persistent connection after hello. Disconnect removes it.
`api call ui.register` closes immediately, so it does not keep a UI registered.
Events use sub 2, the method name as event, and params plus request in data.
On the same connection, acknowledge focus/toast with ui.event {event:"done", request}.
Acknowledge placement with {event:"placed", request, terminal, where}.
For failure use {event:"done", request, error:{code,message,hint}}.
Human input uses integer Unix milliseconds, at most 5 s in the future. It saves
the host maximum for human_at in the next beat (normally within 15 s plus I/O).
One-shot human events need no registration and do not claim UI focus. Registered
UI input also updates selection. Latest input wins focus and ordinary placement.
ui.owner_tab targets only the native herdr-app on the program's host.
It requires a live, unplaced hc terminal without a parent. Toast reaches all
capable UIs. No capable UI, disconnect or a 4 s timeout returns ui_unavailable.
The built-in herdr-app adapter supports focus/place and, with the read-model
mod enabled and a fresh toast-reader lease, toasts through ui/toasts.json.
Projection delivery requires ui.toast.ack after display; writing alone is not
delivery. Rows expire in 4 s and the queue holds at most 32. Duplicate/unknown
acknowledgements are harmless. The mod reserves IDs durably to prevent replay.

CLI switch: ui = true in $XDG_CONFIG_HOME/vega/api.toml (default ~/.config/vega/api.toml).
This setting is named api.ui. Default off uses the in-process Ui path.
Set ui = false or remove the file to roll back. No restart is needed.
With vegad down, mux warns on stderr and falls back. Spawn still works without a UI.
After enabling, check health, spawn placement, mux next, and sidebar space hints.
On macOS this also enables desktop input sampling on full registry rounds
when herdr-app is reachable or a UI is registered. Hardware activity in other
apps can advance human_at. It does not choose which UI gets focus or placement.
Only the counter and elapsed time are read. Explicit ui.event works either way.

Examples:
  vega api call ui.focus '{"terminal":"t7"}'
  vega api call ui.place '{"terminal":"t7","hint":{"kind":"tab","parent":"t6"}}'
  vega api call ui.toast '{"title":"Ready","body":"Review the result"}'

Terminal methods:
  terminal.attach {terminal, caller?, cols, rows, observe}
  terminal.input {bytes: <base64>}
  terminal.resize {cols, rows}
  terminal.detach {}

Use a dedicated connection after hello. Attachment requires api.ui on the
local hc host. Observers cannot type or resize. Detach leaves the program
running. A one-shot api call closes immediately and cannot keep a view open.
Use vega tui --attach t7 --observe for a read-only view. Ctrl+] detaches.

Read model methods:
  ui.want {ttl_s, projects?: [<project>], client?: <lease name>, toast?: boolean}
  attention.get / attention.watch {project?, host?}
  machines.get / machines.watch {}
  project.overview {project}
  steering.get {project, bead?}  # owner Beads read and journal reconciliation
  steering.preview {project, bead, action: go|hold|clear}
  steering.apply {project, preview: <confirmation ID>}  # Work only; never agents
  steering.dispatch {project}  # read requests, reservations, counts and stop reason
  steering.ack {project, caller, sequence, revision, ack}  # current UAC; reserve/refuse
  steering.guard {project, bead, dispatch?, phase, caller, ...}  # mux/landing checks
  steering.stop {project, caller, reason}   # current UAC; durable off + review
  steering.reset {project, caller, reason}  # audited reset; mode must already be off
  notes.list / notes.watch {project?, host?}
  notes.read / notes.clear {upto?: {<host>: <id>}}

Reads use the background cache and report age_ms and per-source timings/errors.
Notes mutations advance this viewing host's watermarks; omitted upto uses the
cached list. Attention, notes and machines watches use sub 3, 4 and 5, with a
snapshot first. Machine changes use machines.changed. Revisions ignore clocks
and include machine source errors/recovery. Heartbeats follow 5 s of silence.
Changes share the inventory connection's maximum event rate of one per 2 s.
Health watches sample existing memory and do not start read-model workers.
Read-model workers are idle without demand. A read holds demand for 30 s;
an open read-model watch holds it until disconnect. ui.want leases last at most
300 s; ttl_s 0 revokes the named lease. Omitted projects requests no bd status.
Mods renew 120 s leases once per minute. Host and project sources refresh at
most once per 60 s. The state.json projection changes only on a material
revision; state.rev provides a 5 s heartbeat and an availability deadline.
Only a toast: true lease offers the projection toast capability; ordinary
reads/watches do not. Expired/revoked leases and missing acknowledgements make
the adapter unavailable. Toast acknowledgements do not acknowledge notify asks.

Work reads: `steering.get {project, bead?}` requires the full project ID on
its owner host. Returns BoardV1 (card and Decisions/Ready/Active/Held) or TicketV1,
with revision, mode and reasons. Missing facts are unknown. The shared selector
adds qualified IDs and per-ticket qualification reasons. dispatch_preview holds
the latest scan (triggers, reasons, would_wake, error). would_start is provisional
under slots, daily counts, fresh capacity and default tiers; unknown capacity
leaves it empty. launch_reasons explains exclusions. dispatch_state exposes the
pending sequence/revision, reservations, starts_today and stop reason.
last_dispatch_success and next_check
are UTC epoch milliseconds or null. dispatch_stale marks a prior successful check
older than ten minutes in preview/live, separately from Work's 30-second freshness.
Reads never update the status cursor, acknowledge mail or wake models.
Example: vega api call steering.get '{"project":"github.com/durandom/vega"}'

Only the Slayer uses Work's Go/Hold/Clear buttons. Agents never change steer:*
labels or call steering.apply. The socket trusts Work; it cannot prove who clicked.
Preview saves a confirmation ID, label diff, children, exclusions, blockers, workers
and Go that Clear would expose. Confirm applies only that preview; changed revision
or children returns status changed and a fresh ID requiring another confirmation.
Responses use SteeringPreviewV1 with preview/changed/pending/conflict/applied status.
Recheck pending by the same ID; applied retries do not write again. A new explicit
preview can resolve conflicting labels. Only the target's steer:* labels change.

Set [projects."<full project ID>"] owner = "<host>" in
$XDG_CONFIG_HOME/vega/steering.toml before steering. The owner must match the saved
local UAC checkout and Beads must be healthy. The private journal is
$XDG_STATE_HOME/vega/steering.sqlite. Reads may reconcile it and retire observed
closed batch members; they never write Beads. mode defaults to off. Set mode =
"preview" in the project table to record staggered five-minute checks and explicit
decision-answer, red-main CI and sentinel done/blocked events. Preview sends no
extra mail, writes no Beads, claims nothing and starts nobody. Live requests UAC
review after revalidating authoritative events; hints never authorize starts.
Ack reserves an ID; the UAC claims and mux launches with --dispatch ID after fresh
guards. Only the current UAC may ack, stop or reset. Mode defaults off; live is a
manual step after seven preview days. Stop retains claims and uncertain slots.
Scans release the journal lock during Beads reads and reject concurrent changes.
Ordinary child mail is not a dispatcher event. Epic Go snapshots direct eligible children, including blocked tasks;
Hold covers later descendants too. See docs/design/beads-steering.md for Clear
and the accepted close/reopen-between-scans limit.
