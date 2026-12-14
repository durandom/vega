---
name: vega-tui
description: Displays terminals, attention, notes and machines through the local vegad API. Use when a human wants a small terminal dashboard without herdr-app.
---

# vega tui

Run `vega tui` in a Unix terminal. `--host <label>` identifies this UI in the
registry (default `hello.host`, or `local` with an older vegad); it does not select a remote endpoint.
The TUI connects to the socket resolved by vega-api and never starts vegad.

Tab or 1–4 selects terminals, attention, notes or machines. Up/down or j/k moves.
`/` edits a case-insensitive filter; Enter finishes, Esc clears. `q` or Ctrl-C quits.
On the terminals view, `f` or Enter requests `ui.focus` for the selected terminal.
This needs another capable UI; an unavailable UI is shown in the status line.
No terminal attach method exists yet; the selected terminal ID stays visible.

The TUI advertises only toast, acknowledges after drawing, and reports its own
key input as `ui.event human`. It never advertises focus or placement.
Inventory, attention, notes, health and machines use watches on one connection.
If hello.methods lacks a watch, health reads every 5 s and machines every 60 s.
Offline state clears stale data,
shows `vegad not reachable`, and retries with 100 ms to 5 s backoff. Quit works offline.
It restores the terminal on exit and panic. `--help` lists the keys and options.
