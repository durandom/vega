Resumes a lost agent in place, or reopens a closed spawn.

In place: after a reboot hc restores a kept terminal with a login shell. When the
target's terminal is live, at an idle shell, and its record names a session, reopen
types `cd <cwd> && <recorded env> <launch argv> <resume>` into it: same terminal,
address, labels and parent. vegad checks after a reboot or hc restart (see below).

Closed: respawns in its recorded directory and a new tab, with the same name,
kind, parent and headed/headless mode. Before closing a local hc spawn, close
refreshes its session ID and records the checkout. The receipt includes a reopen
command and a manual fallback for supported sessions. Use `vega mux closed` to
list local records without a live terminal. Older records can lack Git details.

On triton, use the builder login and an existing builder-owned checkout. Recovery
checks the core UID and rejects stale launch arguments or environment. Restore a
missing checkout before reopening. Never resume as the admin user.

On other hosts, if a linked worktree was removed, reopen uses the original repository and saved
local branch to recreate it at the exact recorded path. It never creates a branch
or replaces an unrelated directory. If the linked worktree still exists, its
repository and branch must match the receipt. Switching branches or detaching
a recorded branch leaves that checkout untouched and returns worktree_mismatch.
Check for local work before switching it back. Restore a missing local branch
(branch_gone), a removed plain directory or a removed detached checkout yourself.
Git restores committed files only.
To keep a branch for later, use `wt remove --no-delete-branch <branch>`.
Run any needed Worktrunk setup separately after restoring.

Resume: claude --resume <id>, codex resume <id>, pi --session <id> (pi: the session
file its launch started). Other kinds: unsupported_kind. No saved session:
no_session; missing directory: cwd_gone; a running name: agent_running. Older
spawns have no record; `vega uac claim` records the UAC's own terminal. This
machine only. Extra harness arguments are retained. Explicit --env values are
never stored or replayed.

A pre-upgrade spawn can lack a durable record (spawn_not_found). If the lane
host retains the original hc launch, use `vega mux import --help` there to
validate an explicit session ID and cwd before reopening.

If the launch is gone, find and resume the original session on its host in its
worktree (for example `codex resume <session-id>`), using `hc run --no-parent`
if a new terminal is needed. From the current UAC, re-parent each lane with
`vega uac adopt hc:<host>/<pane>` (add `--headless` for unattended lanes).
This records vega lineage and mode on the lane host; it does not change hc's
native parent. hc resolves an explicit --parent on the core running the child.
A parent on another core can fail with machine_unknown even when the machines
are connected. For new agents, spawn from the parent with --machine and check
`hc machine ls` there. For existing lanes, resume locally and use vega adoption
after a UAC or host reboot.
Adoption does not create a missing durable spawn record for future `reopen`.

After a boot or detected hc core restart, vegad checks lost agents once.
Set `mode = "offer" | "auto" | "off"` in ~/.config/vega/resume.toml to get
one note with this command, resume automatically (default), or disable recovery.
A reconnect alone does not trigger recovery. If hc cannot report its process,
use reopen by hand after a core restart.

Examples:
  vega mux closed
  vega mux reopen fix-login
  vega mux reopen t1b t2c

Steering dispatch terminals cannot reopen automatically while their dispatch is
unsettled. Retain the claim and slot, and ask the UAC to inspect pane, mail and
branch. A missing terminal is not proof that its launch failed. Kept-brief resume
rechecks Hold; in-place harness recovery also checks live admission and consumes
another daily start before sending resume input. Uncertain recovery keeps its slot.
