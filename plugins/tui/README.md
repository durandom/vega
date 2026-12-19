# vega tui

A small Unix terminal dashboard for the local vegad. Run `vega tui` in a terminal.
It uses only `vega-api`: one persistent socket connection for inventory, attention
notes, machine and health watches, registration, input, focus requests
and toast receipts. It never starts vegad or a child command and reads no state files.

Tab or 1–4 changes views, j/k or arrows moves, `/` filters, and q or Ctrl-C quits.
Enter or f requests focus on the selected terminal through `ui.focus`. The dashboard
advertises only toast, so focus requires another capable UI. The selected terminal
ID stays visible.
Notes are read-only and opening their view does not mark them read.

Use `vega tui --attach <terminal> [--observe]` to open a live terminal through
a separate API connection. This requires local hc and the default-off api.ui
switch. Ctrl+] detaches. Interactive mode forwards bytes and terminal sizes.
An observer cannot send either. Attachment exits on disconnect. It never
replays input or closes the underlying terminal. The PTY fixture checks
input, observation, detach and restoration with a private API peer.

The registry label defaults to `hello.host`, the connected vegad's post identity,
with `local` as the fallback for older servers. `--host <label>` overrides it.
It does not choose a remote endpoint. Socket resolution belongs to `vega-api`
(XDG runtime/state, then HOME). The TUI reads no identity files or other CLI.

Lost connections clear the views and show `vegad not reachable`. Backoff grows
from 100 ms to 5 s; reconnect negotiates hello, registers again and obtains fresh
watch snapshots. No focus or toast receipt is replayed across connections. Own
key input is reported with its original Unix millisecond timestamp. Each section
uses a watch when advertised in `hello.methods`. Older servers fall back to health
reads once per 5 s and machine reads once per 60 s. Failed advertised watch setup
retries every 5 s; established watches are never polled.
Heartbeats do not redraw. Ratatui draws only after a changed model or input.

Toasts are acknowledged only after a successful draw. Several arriving together
get separate draws. A terminal too small for the status line sends a failed
receipt, allowing notification fallback. The terminal restores on normal exit,
I/O failure and panic; the network worker cannot block quit.

## Dependencies and measured cost

Ratatui 0.29 supplies tables, scrolling selection, layouts and a test backend.
Crossterm 0.28 supplies raw mode, terminal restoration and input. Both disable
default features at the direct dependency; Ratatui enables only its Crossterm
backend and Crossterm enables events. This keeps one backend, no async runtime,
no mouse capture and no serialization feature in the renderer. Ratatui's backend
also enables Crossterm's own defaults transitively. These versions share one
Crossterm dependency. The lockfile adds 35 packages, including Windows-only ones.

On proteus (Apple Silicon, Rust 1.94, release strip enabled, `nice -n 10`, shared
compiler cache enabled), building `vega-api --release` first took 5.38 s. The
first `cargo build -p vega-tui --release --timings` then took 6.37 s, including
the new TUI dependencies and plugin. This is a cache-assisted incremental cost,
not a clean compiler-cache benchmark. The installed cost is one extra stripped
binary, about 1.0 MiB; no install hook or background process is added.

## Tests and API gaps

`cargo test -p vega-tui -p vega-api` covers a private Unix socket peer, model
updates, reconnects, watch retry and read cadence, toast receipt ownership,
human input, API focus, test-backend rendering, offline/empty views, guide and
CLI discovery. Private PTYs check quit while offline, disconnect, ordinary errors
and panic restoration. PTY children run in a new session with scratch HOME/XDG.

Machine/health watches and local host identity
are implemented. See `docs/design/vegad-api.md` for the contract.
