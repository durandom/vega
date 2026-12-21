# vega-api

Local vegad JSON-lines protocol and bounded Unix client. It has no mux, UI or
broker dependency. The server lives in `plugins/post/src/api.rs`; `vega api` is
built into the umbrella CLI. See [the API design](../../docs/design/vegad-api.md).

`Client::connect` negotiates `hello`; `call` returns a result or an `ApiError`
inside an I/O error. After `inventory.watch`, read with `event`. Reconnect and
subscribe again for a fresh snapshot. Calls are sequential; events arriving during
a call are queued for `event`. A UI keeps its `ui.register` connection open and
acknowledges forwarded operations with `ui.event` on that same connection. The CLI
performs inventory watch reconnects.

`ui.owner_tab {terminal}` targets the running native herdr-app on an hc
program's own machine. It uses the built-in adapter and never forwards to
registered UIs. On an older server, `unknown_method` leaves the program
running. Do not retry as a generic `ui.place` on a different desktop.

The Unix `terminal` module provides live views of local terminals when the
owner enables `api.ui`. Call `Client::attach` with a `terminal::Attach` on
a fresh connection. It consumes the client and returns a `terminal::Attachment`.
Use `receive` for terminal bytes, sizes and close events. Interactive views can
also call `input` and `resize`. An observer can only watch or detach. Call
`detach` to end the view without stopping the program. A disconnect ends the
view, so open a new connection to attach again and never replay input.
See the [terminal attachment contract](../../docs/design/vegad-api.md#live-terminal-attachment-vega-105f38).

Windows transport is deferred to vega-105f.30.

Work uses `steering.get` for BoardV1/TicketV1 and the owner-only
`steering.preview` / `steering.apply` confirmation protocol. Only the Slayer
steers through Work: agents never call apply or change `steer:*` labels.
An apply carries the saved preview ID; changed work returns a fresh preview,
and pending outcomes are rechecked by the same action ID. No dispatcher is
installed. Configuration, response fields and journal recovery are described in
the [steering design](../../docs/design/beads-steering.md).
