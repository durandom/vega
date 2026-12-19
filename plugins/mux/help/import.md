Use this on the owning host for an older hc terminal without a spawn record.
The terminal must retain its name, absolute launch directory and direct harness
command. Its labels and any explicit resume ID must agree. A terminal name, a
remote pane and a shell command that wraps a harness cannot establish identity.

Supply the original session ID and directory. Import checks the ID and cwd in
the local log under ~/.codex/sessions, ~/.claude/projects or ~/.pi/agent/sessions.
It reads at most 128 lines and 1 MiB. It never picks the latest session.
If the launch or log is missing, see `vega mux reopen --help` for manual recovery.

Import saves one missing record without starting an agent or sending input.
It keeps known model and provider options, uses Vega's usual harness defaults
and drops prompts and environment values. It cannot replace an existing record.
Run reopen separately when the terminal is at an idle shell or closed.

Examples:
  vega mux import t7 --kind codex --cwd /work/app --session <id>
  vega mux reopen t7
