# Beads Workflow Context — vega

> **Context Recovery**: Run `bd prime` after compaction, clear, or a new session.
> This file is the tracked `bd prime` override (`.beads/PRIME.md`). Durable rules live here,
> not in `bd remember`.

# Storage

Use `bd` in agent sessions or `vega bd run -- ready --json` in human shells.
Check `vega bd status` before troubleshooting. Never copy `.beads` between machines
or run `bd dolt pull` or `bd dolt push`. Git does not carry Beads.

- **Default replication** (docs/design/beads-sync.md). Each clone has a local Dolt
  server. vegad pulls every 60 s and pushes after writes. A new clone uses
  `vega bd init` (database `VEGA` for this repo). A stopped project needs its UAC.
- **Central SQL** (docs/design/beads-central.md). Only the UAC coordinates cutover.
  On switched hosts `vega bd init` attaches an assigned database. vegad keeps Git
  sync running and skips Beads replication. If SQL is unavailable, stop Beads work,
  notify the UAC and check uncertain writes after reconnecting. Never fall back locally.

# Rules

- **Steering**: Agents never add, change or remove `steer:*` labels or call
  `steering.apply`. Ask the Slayer to use Work in btui or herdr-app.

- **Language**: all bead content in English, except `slayer-decision` beads: those are in the
  language the user speaks with the UAC (docs/design/uac-role.md).
- **Field shape**: `--description` = why + what, with file paths. `--acceptance` = one testable
  "Done when …" including the gates (`mise run check`). `--design` = pointers to `docs/design/*.md`.
- **Live log**: `bd update <id> --append-notes`. Never `--notes` on an existing bead: it replaces.
- **Discovered work**: `bd create ... --deps discovered-from:<current-id>`; never silently widen scope.
- **Hierarchy**: new beads get a parent (`--parent=<epic>`) when an epic exists.
- **Quoting**: pass notes via a quoted heredoc (`--append-notes "$(cat <<'EOF' ... EOF)"`), never a
  double-quoted string: backticks and `$(...)` would run.
- **Do NOT use `bd edit`** (opens $EDITOR). Do not track tasks in TodoWrite or markdown.
- **Merges**: worktree agents never merge, push or install; the main vega session does.
- **Gate**: in a repo with `.vega/gate.toml` (vega's own included), a sentinel runs `vega gate start` in its
  worktree before its done report and names the verdict in it; the UAC's push reuses that pass
  (docs/design/gate.md).

## Close-Reason Contract

`bd close --reason` is the permanent handoff record. It must contain:

1. **What changed**: files and approach (2–4 sentences).
2. **Gate results**: each gate with its real result (e.g. "mise run check: exit 0").
3. **Commit hash(es)** of the landed work.
4. **Follow-ups**: IDs of beads filed for remaining work.

A bare `bd close <id>` without `--reason` is a protocol violation.

## Essential Commands

- `bd ready` / `bd blocked`: unblocked work / what waits
- `bd show <id>`: full context (`--long` after compaction)
- `bd update <id> --claim`: claim before starting
- `bd create --title=... --description=... --acceptance=... --type=task|bug|feature|epic|chore|decision --priority=0..4`
- `bd dep add <issue> <depends-on>`: issue is blocked by depends-on
- `bd close <id> --reason "..."`: see the contract above
- Append `--json` for structured output.
