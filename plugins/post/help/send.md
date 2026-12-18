The relay types one pointer for all pending mail while the target is idle, done or working (queued input), for peer and parent mail alike. A non-empty input box holds it behind the draft guard; blocked or unknown targets wait, and a pointer never enters a dialog.
Use a local agent's name if exactly one live terminal has that name. This works for headless agents too. Use a terminal ID for duplicate names or another host.
For terminal IDs, send checks the registry first. If a fresh entry omits the pane, send returns pane_gone with a hint naming the project's UAC, unless the owning core confirms the terminal is live. With a stale registry entry, send mails the pane and warns you. If a pane closes with unread mail, its vegad bounces it once to each sender.
hc machine names must equal registry hosts. machine/t7 (also hc:machine/t7) needs no --host; the host must exist in the registry. Unknown hosts or unavailable checks fail without sending, and --host cannot remap a qualified address. Check names with vega config infra --fleet; fix with hc machine rename <old> <host>.
Who is reachable: vega post and the registry (`vega uac`), not `hc machine ls` (only the machines this one saved).

Examples:
  vega post send t7 "ping"
  vega post send pi-draft "ping"
  vega post send ganymede/t7 "ping"
  vega post send --uac vega "<text>"                # the project's UAC, on whichever host
  vega post send --uac . "<text>"                   # the UAC of this checkout's project
  vega post send --uber --kind uber.withdraw '{"id":"<id>","reason":"obsolete"}'   # the live Uber-UAC
  vega post send --now t7 "stop: wrong branch"   # urgent: pointer at once
  vega post send --host ganymede t7 "ping"
  vega post send t7 --re <thread>/<hop>@<published-ms> "pong"   # reply command from `vega post inbox`

Paused recipients still receive stored mail. The result shows `paused until <time>`;
one pointer covers the queue when the deadline ends or the recipient resumes.
Urgent `--now` or standalone `stop` and recorded parent mail break through.

Rex addresses: rex:block:<uuid> or rex:<machine>/block:<uuid>.
The full block ID and backend prefix are retained in mail routes. The machine is
the registry host; --host cannot remap a qualified address. Hosts can exchange
mail through the broker even though Rex terminal operations are owner-local.

On Rex all mail waits for `vega post inbox`. This includes --now, standalone stop,
parent mail and done reports. No automatic pointer is typed: Rex lacks guarded
idle send, and a screen read cannot protect a draft against a concurrent writer.
Unknown status and read timeouts keep mail pending; only confirmed closure bounces.
Notifications use the vegad UI path when a UI is available. For explicit terminal
input, use `vega mux send <target> --now "<text>"` on the owning host.
