Call the local vegad API. This command never starts vegad.

Usage:
  vega api call <method> [json]
  vega api watch inventory.watch|attention.watch|notes.watch

Replies and watch events are JSON lines. Watch prints the subscription reply
(including the snapshot), then events. After a disconnect it reconnects with
backoff and prints a fresh subscription snapshot. Ctrl-C stops the watch.
The first request on every connection is hello (schema negotiation).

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
UI input also updates selection; latest input wins focus/place. Toast reaches all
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

Examples:
  vega api call ui.focus '{"terminal":"t7"}'
  vega api call ui.place '{"terminal":"t7","hint":{"kind":"tab","parent":"t6"}}'
  vega api call ui.toast '{"title":"Ready","body":"Review the result"}'

Read model methods:
  ui.want {ttl_s, projects?: [<project>], client?: <lease name>, toast?: boolean}
  attention.get / attention.watch {project?, host?}
  machines.get {}
  project.overview {project}
  notes.list / notes.watch {project?, host?}
  notes.read / notes.clear {upto?: {<host>: <id>}}

Reads use the background cache and report age_ms and per-source timings/errors.
Notes mutations advance this viewing host's watermarks; omitted upto uses the
cached list. Attention and notes watches use sub 3 and 4, with a snapshot first.
Changes share the inventory connection's maximum event rate of one per 2 s.
Read-model workers are idle without demand. A read holds demand for 30 s;
an open read-model watch holds it until disconnect. ui.want leases last at most
300 s; ttl_s 0 revokes the named lease. Omitted projects requests no bd status.
Mods renew 120 s leases once per minute. Host and project sources refresh at
most once per 60 s. The state.json projection changes only on a material
revision; state.rev provides a 5 s heartbeat and an availability deadline.
Only a toast: true lease offers the projection toast capability; ordinary
reads/watches do not. Expired/revoked leases and missing acknowledgements make
the adapter unavailable. Toast acknowledgements do not acknowledge notify asks.
