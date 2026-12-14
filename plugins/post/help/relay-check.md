Read-only checks in parallel: two-second subprocess deadlines, three seconds
overall (including blocked files and subprocess cleanup):
vegad holds its lock; its recorded version equals ~/.local/bin/vega-post and
its binary is current; broker state is connected or a known local mode;
the mux answers terminal.list; inventory.rev has a heartbeat younger than 15 s.
A known local broker state passes. It does not prove broker connectivity.

Exit 0 only when all five checks pass; exit 1 names every failed check.
--json emits one object with ok, checks [{name, ok, detail}], and omitted.
No services are started or restarted. No terminal receives input.
Delivery is omitted until vegad has an ephemeral probe (vega-105f.31).

The login_service information reports provisioning and loaded starter state.
It does not affect the health verdict; installation takes effect at next login.
Current mail delivery would leave archive entries or type terminal pointers.

Examples:
  vega post relay check
  vega post relay check --json
