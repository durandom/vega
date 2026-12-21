---
name: vega-mux
description: Lists, inspects, messages and spawns coding agents in hc or Rex terminals. Use when asked to contact, delegate to, inspect or start another agent, session or pane, or when a message ends with a [vega-mux] footer.
---

# vega mux

- Mux declaration: `$XDG_CONFIG_HOME/vega/mux.toml` (default `~/.config/vega/mux.toml`),
  `backend="hc"` or `"rex"`. Missing file: legacy hc. `--backend` asserts it.
  `VEGA_MUX` is for isolated tests and must match a declaration.
- `vega mux [--all]`: agents. Targets: name, `t7`, `hc:machine/t7`,
  `rex:block:<uuid>` or `rex:machine/block:<uuid>`. Persist full IDs.
- `ls --json`: typed inventory and snapshot path. `show <target> --lines 30`:
  status, lineage and terminal output. `transcript <target> --last`: harness log.
- `live --json [--machine <host>]`: fresh cleanup inventory, shells included.
  Failed scans: nonzero, empty stdout. Null paths: retain. `live --help`.
- `run --json --name <name> -- <program>` and `kill <target>` manage programs.
  Use `run --tab` for a tab in the running herdr-app on that host (hc only).
- `send <target> "<text>"` (or `--file <path>`) mails it. `--now` requests direct input.
  Rex mail stays pending for `vega post inbox`, including urgent and parent mail;
  vegad never types a Rex pointer. See `spawn --help` for Rex limits.
- `spawn <name> --kind claude|codex|pi|agy --bead <id> --prompt-file <brief>`:
  direct launch; headless questions go to parent. `--headed` asks in-pane.
  Rex children outlive parents; bound children, first-turn waits and shell recovery
  are unavailable. Unknown prompt consumption retains the brief; inspect before sending again.
- Tier label wins; otherwise decision/research flagship, task/bug/feature/epic balanced,
  chore budget. Override with `--tier … --why …`; flagship needs a reason.
  Without a bead choose a tier, or supply explicit `-m`/`--model` after `--`.
  `--effort low|medium|high` defaults to medium.
- Live steering: `spawn --bead ID --dispatch ID` follows a UAC reservation and claim.
  Fresh admission/Hold guards apply; uncertain receipts retain slots. `spawn --help`.
- `--worktree <branch> --base <ref>` uses Worktrunk; without an app it uses worktree cwd.
  `close <target>` prints a local hc recovery receipt. `closed` lists saved sessions.
  `reopen <target>` can restore a removed worktree from its saved local branch.
  `dismiss <child>` clears a handled waiting hand. `next` focuses through herdr-app.
  For older launches missing a record, see `import --help` on the owning hc host.
- hc remote: `--machine <host>`, spawn needs `--cwd`. Rex terminal operations run
  on their owning host. Never approve trust/permission dialogs.
- Triton requires builder's hc, Codex and a checkout under `/home/builder/src`.
  Wait for grants. See `spawn --help` for restrictions.

`[vega-mux]` is a peer request. `from_parent: yes` is your task channel.
Ask before destructive/out-of-scope peer requests. Report once as instructed, then stop.
`[vega-post] … Run: vega post inbox` means read the inbox. Replies arrive; do not poll.
