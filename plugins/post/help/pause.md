Mail is still stored and can be read with `vega post inbox`. Pointers wait until
resume or the deadline, then one pointer covers all queued unread mail, behind
the usual status and input draft guards. An existing unread pointer does not
suppress the summary. Urgent mail (`send --now` or standalone `stop`) and mail
from the recorded parent break through; they do not cancel the pause.

Duration: positive whole number with s, m or h; maximum 2h (longer is refused).
The deadline survives vegad restarts and expires automatically.
`vega post` / `vega post status` shows it; send results show `paused until <time>`.

Inbox-only hosts refuse pause/resume: they deliver full local prompts without
a stored pointer queue. Use these commands on a normal broker-backed host.

Examples:
  vega post pause 30m
  vega post pause 2h --pane t7     # owner targets a local pane
  vega post resume --pane t7
