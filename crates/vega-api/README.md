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
Windows transport is deferred to vega-105f.30.
