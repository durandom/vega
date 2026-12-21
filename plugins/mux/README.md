# vega mux

Lets coding agents work with each other through hc terminals, on this machine or on saved remote machines. An agent
lists the others, reads what they said, messages them, answers their dialogs and spawns new agents, also in their
own git worktree. It is how the UAC runs its sentinels.

`$XDG_CONFIG_HOME/vega/mux.toml` selects the owner's mux; an absent file keeps hc.
With `backend = "rex"`, the shared terminal adapter uses full `rex:block:<uuid>`
addresses, owner-side metadata and retained exits. It refuses atomic idle sends,
parent lifetime binding, first-turn waits and shell recovery. Uncertain creation
replies leave a durable intent that must be reconciled before another spawn.
Mail/cleanup caller ports and real-server onboarding follow separately; see
[mux-decoupling.md](../../docs/design/mux-decoupling.md).

`spawn` starts hc terminals (`--backend hc` is still accepted). Launches use
`--outlive-parent`, the shared harness defaults and
repo trust, a separate API environment map, and the caller's `herdr.space` label when available.
Remote launches run the target's `vega-mux prepare` helper to inherit its existing
repository trust and hook approvals; matching vega versions are needed on both ends. `--worktree` uses
Worktrunk. The agent can run in its checkout without any UI. With herdr-app
placement it gets a space in the background. A failed reselect leaves that
space visible and prints a warning. Explicit `--at split|workspace` is refused.

For a new `--worktree` with `post-start` hooks, mux checks mise trust on the
target. Worktrunk still checks hook approvals. The hook phases share a
90-second budget, excluding checkout. Timeouts before post-start abort the
launch. The worktree line names failed post-start hooks or warns when the
wait expires and setup continues. Check setup before using dependencies.
Reusing an existing worktree skips creation hooks.

`vega mux run --machine <host> --tab --name dashboard -- <program>`
starts a standalone program and asks the running herdr-app on that host to
open a tab. Omit `--machine` for the local app. Ordinary `run` stays in the
background. Placement failure warns without restarting the program.

Target commands accept a name, `t7`, `hc:t7` or `hc:machine/t7`.
`--machine` lookup uses `hc machine ls`. Remote spawn refuses corporate-to-private control.
Run from the intended parent terminal so hc can forward the caller to the
destination. A native explicit parent must resolve locally on the destination
core. For an existing lane after a reboot, see `vega mux reopen --help`.

`mode --machine <host> <pane> [headed|headless]` executes on the pane host through
hc, so its local mode query, question hooks and `vega review start` share the same
record. Qualified pane addresses work too. Both ends need matching vega versions;
unavailable transport, failed writes and unconfirmed replies return structured errors.

Mail keeps machine-qualified addresses intact. The hc machine name must equal its
vega registry host: `vega mux send machine/t7 "<text>"` needs no `--host`.
Post verifies that host exists; unknown hosts or unavailable registry checks fail
without enqueueing. `vega config infra --fleet` diagnoses mismatched names.
`send --now` reaches
that hc address directly and its reply footer names the sender's registry host.

`spawn` and `send` record events through the bounded central
[history outbox](../../docs/design/history.md) on every host, including inbox-only ones.

`show` includes `unread_mail`: the relay's oldest mail age, `pending` without a
valid age, or `unknown` without metadata. Unknown does not prove an empty inbox;
inspect `vega post log --pane <pane>` on the owning host for broker read status.

Commands: `vega mux`, `show`, `transcript`, `send`, `dialog`, `answer`, `spawn`, `close`, `closed`, `reopen`, `import`, and for the Slayer `next`
(the agent that has waited longest, on any host). There is no default vega key binding for `next`;
targets focus through `herdr-app do agent.focus`.

`spawn --bead <id>` derives the tier from a `tier:flagship|balanced|budget` label,
then from type: decision/research -> flagship, task/bug/feature/epic -> balanced,
chore -> budget. Unknown types need a tier label. A differing explicit `--tier`
requires `--why "<reason>"`. Flagship requires `--why` unless the bead labels it
`tier:flagship`; that label is recorded as the reason. Bead lookup and note appends
use the local `bd` CLI with a 10-second timeout and fail before launch on error.
The brief names the bead; notes record tier/model/reason before launch.
Without `--bead`, choose `--tier flagship|balanced|budget`: design/root-cause,
implementation, mechanical. Flagship still needs `--why`.
Lanista project and host pins resolve the model per kind (Pi has no global tier);
`vega lanista pin <lane> --tier <tier>` shows the selected pin. Explicit
`-m`/`--model` after `--` wins over pins; without a bead it and `--no-parent` need
no tier. Neither bypasses bead policy or the flagship reason requirement.
Spawn records retain bead/tier/model/reason for `show` and `reopen`; hc publishes
`vega.tier-why` and `vega.bead` labels. The UAC agent table shows tier/model.
Local `--cwd` selects the pin and bead project; remote spawns use the caller's project.

On Unix, Codex, Pi and agy load an approved `.envrc` in the launch folder through
`direnv exec .`. Mux checks approval on the target, inside the launcher for a
local toolbox. If direnv is missing or permission is unclear, the launch skips
the file with a warning. Restart the agent to refresh project exports.

`spawn` records your pane as the agent's parent: its brief carries the done-report footer, and vegad and `vega uac`
track it. `spawn --no-parent` records none and sends the brief with the origin line only, for an agent that reports
by its own command (a `vega gate` reviewer gives its verdict with `vega gate verdict`).

Spawn defaults to headless. Unattended children send questions to their parent.
Add `--headed` when the user answers in the pane. Every spawn records
the mode, including `--no-parent` and a startup stopped at a dialog (hc sets the
mode label at launch and saves the durable record when run returns);
`--resume` preserves it. Older children without a valid mode record stay headless.
Inbox-only targets send quarantine notes unless the receiver has a live operator pair grant
for peer inbox mail. Such mail never records done or becomes a parent task channel;
their brief still asks the user in either mode.
Codex's non-blocking `request_user_input_async` follows the mode too: a headless
child is told to mail the parent instead; a headed child keeps the question in its
bar for the user, and the parent gets a copy by mail with the reply command
`vega post send <child> "<answer>"`. That reply arrives when the child's turn ends
(the pane is `blocked` while the question is queued); the user can answer in the
bar at any time.

`vega mux close` prints a receipt for a recorded local hc agent. List records
without a live terminal with `vega mux closed`. `vega mux reopen <name|pane>`
resumes a closed Claude, Codex or Pi agent in a new hc tab using its saved cwd,
parent, mode and session. It can recreate a removed linked worktree at the exact
old path if the original repository and local branch still exist. A linked
checkout that switched away from the saved branch must be switched back by
its owner before reopening. Keep plain directories and uncommitted changes.
Spawn saves a durable record; the child's harness session env is captured on an
ancestry-verified vega call. A record of the removed herdr TUI backend is never reopened.
Close preserves that ID before dropping supervision records. Missing session IDs,
unrecoverable directories, running names and unsupported kinds return structured errors.
Reopen is local only and preserves extra harness args, but does not store or replay
explicit `--env` values. `spawn --resume <pane>` still means deliver a saved brief
to an existing pane after the user has answered its startup dialog.

For a pre-record terminal, run `vega mux import <pane> --kind <kind> --cwd <path>
--session <id>` on its hc host. This requires a retained direct launch and a
matching local session log. Import never overwrites a spawn record or starts a
new process in the pane. Use `reopen` separately to resume the verified session.

[Triton build sentinels](../../docs/design/triton-builder.md) require the
`triton-builder` SSH target, builder's default hc core and Codex. The grants
are pending. Spawn checks the core before preparation and terminal creation.
Use a real builder-owned checkout under `/home/builder/src` and keep it for
recovery. Standalone `run`, toolbox, direnv and SSH agent overrides are refused.
Only the reviewer role and FORCE_COLOR 0 or 1 may be set with `--env`.
See `spawn --help` for the allowed Codex arguments.

The following environment rules describe other hosts.

Local spawns forward the caller's `SSH_AUTH_SOCK` when set, including worktrees.
Remote spawns (`--machine`) use the target's login environment and never forward
the caller's socket path. An explicit `--env SSH_AUTH_SOCK=...` wins for every
agent kind and placement, including an empty value; use a target-host path remotely.

Codex spawns also pass `-c shell_environment_policy.set.SSH_AUTH_SOCK="<socket>"`
so tool shells keep the socket even with project `inherit = "core"`. The value comes
from the local caller, with `--env SSH_AUTH_SOCK=...` taking precedence (including an empty
value). Without either value, no socket config is added. Explicit Codex `-c` / `--config`
arguments after `--` come last and win. The dotted key merges with project config,
preserving the rest of `shell_environment_policy`; an `include_only` allowlist must
still retain `SSH_AUTH_SOCK`. No socket path is hardcoded. Manually started Codex
panes are unchanged and need their own environment policy configuration.

Codex spawns inherit the child terminal environment so tool shells retain the new
`HC_*` identity, rather than copying the parent's terminal ID; explicit trailing
config overrides still win.

Codex spawns default to `FORCE_COLOR=1` (basic ANSI colours), so the composer uses
terminal defaults and stays readable after a live light/dark appearance switch. Codex caches
its startup background probe; see [openai/codex#54159](https://github.com/openai/codex/issues/54159#issuecomment-6294011108).
An explicit `--env FORCE_COLOR=...` wins, including an empty value. This applies to every
spawn location, including worktrees and remote machines.

Remote spawns persist mode, parent lineage, task title, spawn identity/cwd,
and brief state on the target host through a bounded, confirmed helper call.
Review and hooks on that host see those local records. Both hosts need matching
vega versions. If confirmation fails, `remote_spawn_record_failed` names the
terminal already started: inspect it before retrying to avoid duplicate agents.

Local hc spawns and reopens start the agent through the toolbox launcher
`~/.local/bin/hc-toolbox-shell` when that file exists and is executable (a host without it, for
example macOS, starts the agent directly). The host's glibc can be older than the vega binaries
need, so the agent and its tool shells must run in the toolbox. `toolbox run` passes only a fixed
environment allowlist, so the spawn environment (including `--env K=V` values; empty values are
passed as `K=` and still override) is forwarded as `env K=V ...` after the launcher, which re-injects the
terminal's `HC_*` identity itself. That environment is therefore part of the agent's process
argv and visible to other users of the host; keep secrets out of `--env`. Remote (`--machine`)
spawns are unchanged.

Design: [vega-mux-mvp.md](../../docs/design/vega-mux-mvp.md), [pane-control.md](../../docs/design/pane-control.md),
[mux-next.md](../../docs/design/mux-next.md), [hc migration](../../docs/design/hc-migration.md).

Agent guide: `vega skills mux`

Live steering launches use `spawn --bead ID --dispatch ID` after an explicit UAC
reservation and claim. Mux rechecks owner, mode, intent, claim, tier, limits and
fresh capacity immediately before launch. Automatic launches require a tracked
parent, headless mode and pinned model with no trailing harness args. Dispatch
identity persists in the brief, native labels and SpawnRecord. Hold guards resume;
in-place recovery consumes another daily start, while dispatch reopen is refused
pending receipt reconciliation. Uncertain launches retain their slots. See
[Beads steering](../../docs/design/beads-steering.md) and `spawn --help`.
