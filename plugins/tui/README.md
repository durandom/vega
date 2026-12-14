# vega tui

A small Unix terminal dashboard for the local vegad. Run `vega tui` in a terminal.
It uses only `vega-api`: one persistent socket connection for inventory, attention
and notes watches, machine and health reads, registration, input, focus requests
and toast receipts. It never starts vegad or a child command and reads no state files.

Tab or 1–4 changes views, j/k or arrows moves, `/` filters, and q or Ctrl-C quits.
Enter or f requests focus on the selected terminal through `ui.focus`. The TUI
cannot display a mux terminal itself and advertises only toast. Focus therefore
requires another capable UI. Terminal IDs stay visible; attachment is a follow-up.
Notes are read-only and opening their view does not mark them read.

`--host <label>` sets the registry label, default `local`. It does not choose a
remote endpoint. Socket resolution belongs to `vega-api` (XDG runtime/state, then
HOME). There is no host identity in hello yet, so the TUI does not infer one from
files, environment-specific terminal identifiers or another CLI.

Lost connections clear the views and show `vegad not reachable`. Backoff grows
from 100 ms to 5 s; reconnect negotiates hello, registers again and obtains fresh
watch snapshots. No focus or toast receipt is replayed across connections. Own
key input is reported with its original Unix millisecond timestamp. Health reads
are at most once per 5 s and machine reads once per 60 s because neither has a
watch. Failed watch setup retries every 5 s; established watches are never polled.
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

Follow-ups: vega-105f.38 (attach), vega-105f.39 (machine/health watches),
vega-105f.40 (local host identity). See `docs/design/vegad-api.md` for the contract.
