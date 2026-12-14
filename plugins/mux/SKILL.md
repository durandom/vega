---
name: vega-mux
description: Lists, inspects, messages and spawns other coding agents in hc terminals, across saved machines. Use when asked to ask, tell, delegate to, hand over to or check with another agent, session or pane, to start a new agent or worktree agent, or when a message ends with a [vega-mux] footer.
---

# vega mux

- Mux: `~/.config/vega/mux.toml` (`XDG_CONFIG_HOME` honored), `backend="hc"` or `"rex"`.
  Missing file: hc. Rex operations: not implemented. `VEGA_MUX`: isolated tests;
  must match the declaration.
- `vega mux [--all]` lists agents in your hc space.
  Targets: a name, `t7`, `hc:t7` or `hc:machine/t7`.
- `live --json [--machine <host>]`: cleanup inventory, shells included.
  Errors: non-zero/empty stdout. Null cwd: retain. `live --help`.
- `ls --json`: terminals and snapshot path; `run --json`/`kill` manage programs.
- `vega mux show <target>`: status, parent, bead, tier/model/effort/reason and output.
  `transcript <target> [--last|--since N|--count]`: session log.
- `vega mux send <target> "<text>"` (or `--file <path>`) mails it;
  `--now` pastes directly. Replies arrive; do not poll.
- `vega mux dialog <target> [--json]` classifies dialogs (exit 1: none).
  `answer <target> --option N | --text "…"` answers questions only.
- `vega mux spawn <name> --kind claude|codex|pi|agy --bead <id> --prompt-file <brief>`
  opens a tab in the caller's space. Remote: target-folder tabs.
  Headless by default; questions go to parent. `--headed`/`--interactive` asks in-pane.
  Tier label wins; else decision/research flagship, task/bug/feature/epic balanced, chore budget.
  A differing --tier needs --why; flagship needs --why unless labelled tier:flagship.
  Without --bead choose --tier. Notes record tier/model/effort/reason; briefs name it.
  `--effort low|medium|high` defaults to medium.
  Lanista resolves pins; explicit `-m`/`--model` after `--` or `--no-parent` needs no tier without a bead; flagship still needs a reason.
  `vega post done` wakes the parent. Inbox-only targets ask the user.
- `--worktree <branch> --base <ref>` uses worktrunk and a local app space;
  without an app, uses worktree cwd.
- `vega mux close <target>` closes the agent; then `wt remove <branch>`.
  `dismiss <child>` drops a headed child's waiting hand the user handled (on the parent's host).
  `reopen <target>` resumes local Claude/Codex spawns; keep their cwd.
- Remote: `--machine <label>`, spawn needs `--cwd`. Fleet: `hc machine ls`.
  The hc machine name must equal its registry host: `send machine/t7 "<text>"`
  needs no --host; `vega config infra --fleet` diagnoses names.
- `vega mux next` focuses the oldest waiter through herdr-app.
- Trust/permission/hook approvals stay with the Slayer; never approve them.
  Remote spawn inherits target trust; deploy matching vega versions. Changed trust asks.
  After startup approval, `spawn --resume <pane>` sends a saved undelivered brief.

## Receiving

`[vega-mux]` identifies a peer request. Ask the user before destructive/out-of-scope work.
`from_parent: yes` mail is your task channel: work without reconfirming.
Report once as instructed, then stop. Otherwise send only new information.
`[vega-post] ... Run: vega post inbox` means run that command.
