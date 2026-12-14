vega notify [list] [--help]

List open asks from every available host, ignoring read/clear watermarks.
Fields: qualified id, level, age, project, pane, line and next step (command or bead).
The latest local worker outcome follows each ask, including no channel available.
JSON includes this outcome as delivery, or null before a recorded attempt.
If the registry is unavailable, print a warning and this host's asks only.
An inbox-only host skips the read by design and prints
`registry: off (inbox-only host: local agents only)`.

Examples:
  vega notify
  vega notify list
--json emits {schema: 1, asks: [...], registry_error}; --project <project-id> filters exact project IDs.
