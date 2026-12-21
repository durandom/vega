On hc, spawn keeps the native parent link and uses --outlive-parent. It works
without a window. With a local UI, the default placement is a tab in the caller's
space. --worktree uses wt to create or reuse the checkout. With local herdr-app
placement it requests a background space, warning if restoring the prior selection
fails. Without an app binary, socket or window the agent uses the worktree cwd
without a new space. Explicit --at split or --at workspace is refused.
Remote --machine worktrees run wt on the target. Headed remote children get their own tab
in a target-machine space matched by exact folder, or a new space, using focus:false.
Mux finds a window with herdr-app ls locally, then on saved hc hosts via direct
machine.exec argv (no shell, including Windows). It uses that window for placement,
strips target-machine prefixes from space/tab IDs, and starts the child with both
labels and core keep enabled. The sidebar still nests it under its parent across machines.
Headed and headless remote children are placed alike. Without a reachable window, or when placement
fails, spawn continues unplaced with a hint; it never borrows the parent's space IDs.
hc receives env separately through terminal.run and the task at launch;
show reports startup output. Session IDs are captured by ancestry-verified vega calls
from the child, for commands such as mux and post.

Use --bead <id> to derive the tier: a tier:flagship|balanced|budget label wins;
otherwise decision/research -> flagship, task/bug/feature/epic -> balanced, chore -> budget.
Unknown types need a tier label. Beads are read with `bd show <id> --json` in the local
checkout (--cwd locally, caller's checkout with --machine); bd must be available.
A differing explicit --tier requires --why "<reason>". Flagship also requires --why,
unless the bead's tier:flagship label authorizes it. Blank reasons are rejected.
Without --bead, choose --tier flagship|balanced|budget: flagship for design/root-cause,
balanced for implementation, budget for mechanical work. Flagship still needs --why.
Models resolve through `vega lanista pin <lane> --tier <tier>` including active project
overrides; Pi requires a host or project pin or host seats overlay. Explicit -m/--model after `--` wins over the model pin and needs
no tier without --bead; --no-parent also permits the harness default. These exceptions
do not waive bead policy or the flagship reason requirement.
Reasoning effort defaults to medium at every tier. Set --effort low|medium|high to
choose a level. Codex receives `-c model_reasoning_effort=<level>`, Claude Code and agy
receive `--effort <level>`, and Pi receives `--thinking <level>`. A native effort
argument after `--` takes precedence and is passed as supplied. Pi's
`--model <pattern>:<thinking>` also takes precedence. Other kinds use their own defaults.
Before launch, spawn appends tier/model/effort/reason to the bead notes. Failed reads or appends
abort the spawn. The brief names the bead, even without --prompt. Spawn records retain
bead, tier, model, effort and reason for show/reopen. hc includes them in its labels.
Local --cwd selects the project; remote spawns use the caller's project pins.

For live steering, pass --dispatch ID with --bead ID after the current UAC has
reserved the ID through vega uac dispatch ack and claimed the bead. Ack never
spawns. Mux rechecks owner, live mode, Go/Hold, blockers, claim, tier, two concurrent
slots, eight starts per UTC day and at least 20% fresh unrounded Codex headroom
immediately before launch. Unknown capacity blocks. Automatic flagship requires
the tier:flagship label. Automatic launches require a tracked parent, headless
mode, codex/claude/pi/agy and pinned model; trailing harness args are refused.
The brief, native labels and SpawnRecord retain the dispatch ID. Missing launch
receipts retain their slot; inspect pane, mail and branch instead of retrying.
Configured steering also checks Hold before manual bead launches and resumes.

Spawns are headless by default: the child's in-pane questions go to its parent. Add
--headed (alias --interactive) for an interactive child whose user answers in the pane;
--headless is still accepted. Every spawn
records its mode, including --no-parent and a pane stopped at a startup dialog;
--resume preserves it. Older children without a valid record remain headless.
Change or inspect it with `vega mux mode <pane|name> [headed|headless]`.
An inbox-only target sends quarantine notes unless the receiver has a live operator pair grant
for peer inbox mail (never a done record or task-channel mail). Its brief still tells it to
ask the user in either mode.

Default agent args (extra args after `--` are appended):
  codex   --no-daemon --dangerously-bypass-approvals-and-sandbox -c check_for_update_on_startup=false
  claude  --dangerously-skip-permissions
  agy     --dangerously-skip-permissions --sandbox
  pi      --approve

Examples:
  vega mux spawn rev --kind codex --bead <id>
  vega mux spawn analysis --kind codex --tier flagship --why "Investigate a cross-service root cause"
  vega mux spawn helper --kind claude --tier balanced --prompt "Run the tests and report failures."
  vega mux spawn api --kind pi --cwd ~/src/api -- --model google/gemini-3.8-flash
  vega mux spawn fix --kind claude --bead <id> --worktree fix-login --base origin/main --prompt-file /tmp/task.md
  vega mux spawn gate-rev --kind codex --env VEGA_GATE_ROLE=reviewer -- -m gpt-6-luna

On Unix, Codex, Pi and agy start through `direnv exec .` when the launch folder has an
approved .envrc. The target checks approval for remote spawns. If approval cannot be
confirmed, spawn warns and skips the file. Review it before running `direnv allow` there.
Project exports are loaded at launch. Restart the agent to pick up changes.

Triton exception to the general environment and launch rules below:
Use --machine triton --kind codex --cwd /home/builder/src/<repo> only after grant
approval. The saved hc target must be triton-builder with the default session.
Vega checks UID 1001, starts builder's vegad and checks the core again before launch.
No agent forwarding, toolbox or direnv. Only --env VEGA_GATE_ROLE=reviewer and
FORCE_COLOR=0 or 1 are accepted. Trailing arguments may select a model, set
model_reasoning_effort or resume a session. Never retry under the admin account.

--env K=V (repeatable) sets env through hc's API environment. Tool shells also
require the harness's environment policy to pass the variable through.
On a local host with the toolbox launcher (~/.local/bin/hc-toolbox-shell) the spawn env, --env
values included, is passed as `env K=V` argv words and shows in `ps`; spawn warns once, naming the
keys. Keep secrets out of --env there.
An --env BEADS_ACTOR replaces the lane's. The `env:` line lists the keys, never the values.

A local spawn runs at nice 10 so vegad keeps its pace on a loaded host: the returned
process is reniced immediately after launch. The agent's later tools inherit it.

Local spawns forward the caller's SSH_AUTH_SOCK when set, including worktrees.
Remote spawns (--machine) use the target's login environment and never forward
the caller's socket path. An explicit --env SSH_AUTH_SOCK=... wins for every
agent kind and placement, including an empty value; use a target-host path remotely.

Codex spawns also pass `-c shell_environment_policy.set.SSH_AUTH_SOCK="<socket>"`
so tool shells keep the socket even with project `inherit = "core"`. The value comes
from the local caller, with `--env SSH_AUTH_SOCK=...` taking precedence (including an empty
value). Without either value, no socket config is added. Explicit Codex `-c` / `--config`
arguments after `--` come last and win. The dotted key merges with project config,
preserving the rest of `shell_environment_policy`; an `include_only` allowlist must
still retain `SSH_AUTH_SOCK`. No socket path is hardcoded. Manually started Codex
panes are unchanged and need their own environment policy configuration.

Codex spawns inherit the child terminal environment so tool shells retain its new
HC_* identity; explicit trailing config overrides still win.

Codex spawns default to FORCE_COLOR=1 (basic ANSI colours), so the composer uses
terminal defaults and stays readable after a live light/dark appearance switch. Codex caches
its startup background probe; see [openai/codex#54159](https://github.com/openai/codex/issues/54159#issuecomment-6294011108).
An explicit --env FORCE_COLOR=... wins, including an empty value. This applies to every
spawn location, including worktrees and remote machines.

For cross-core parenting, run spawn from the parent terminal. The calling core
must have the target label in `hc machine ls`. hc forwards the caller over that
connection. An explicit native hc --parent resolves only on the target core.
After a reboot, see `vega mux reopen --help` to recover an existing lane.

With --worktree, worktrunk (`wt switch`) creates the worktree and runs the repo's hooks.
wt is required; the agent starts in a new local app space, or a tab as described above.
An existing worktree is reused without repeating setup. For new worktrees with
post-start hooks, mux checks mise trust before setup. If trust is missing, review
the new checkout, approve it if appropriate and run its start hooks before
retrying. Mux never grants mise trust or approves Worktrunk hooks.
Hook phases share a 90-second wait, excluding checkout. A timeout before
post-start stops the launch. The worktree line reports failed post-start hooks
or a timeout. After that timeout setup can continue in the background.
Pass --base the branch that holds the work the task needs: origin/main after a fetch, or
local main when it has unpushed commits the task needs.

Folder trust is per agent kind. When claude or codex would ask to trust a repo that
either kind already trusts (its checkout, repo root or main checkout), vega writes that
trust first (~/.claude.json, ~/.codex/config.toml; for a codex worktree of a bare repo also
the main checkout's hook approvals) and says so in a `claude trust:` or `codex trust:` line.
For remote hc spawns, `vega-mux prepare` runs through hc exec on the target before launch,
using only that machine's repository and trust files. Deploy matching vega binaries on
both machines; an unavailable or incompatible helper fails before creating a terminal.
Host-local $XDG_CONFIG_HOME/vega/trust.toml (default ~/.config/vega/trust.toml) can
create trust for your own checkouts: roots = ["~/src/durandom"]. Roots and the git
toplevel are canonicalized; relative roots and symlink escapes do not match.
Inside these roots, vega creates the selected kind's trust and approves current
Codex .codex/hooks.json declarations, including changes on later launches. Explicit
Codex untrusted entries and disabled hooks are kept. Outside the roots, repos no
kind trusts still ask; only existing hook approvals propagate and changed hooks
still need the user. See docs/design/launch-trust.md. macOS Core file-access dialogs
must be resolved on the target's screen first (docs/design/onboarding.md).

Capacity: `capacity:` is the binding window of the kind's provider from token-burn's
stored sample, its account window with the least left (claude, codex, agy: antigravity, pi: its
--provider, or the provider/ of --model: xai|zai). Under 10% left, or a confident forecast running it out
within 2h, adds a stderr warning; vega never changes the kind. A reset the Slayer planned or an
override (vega capacity) covers it: the line says so and there is no warning.
No token-burn: capacity: unknown. `vega capacity` lists every window.

The brief is passed to the harness at launch (`prompt: passed to harness at launch`);
`vega mux show` shows the startup.
--no-parent records no parent: the brief gets no done-report footer, and vegad and `vega uac`
do not track the agent (for one that reports by its own command, e.g. a gate reviewer).

When hc reports that the first message was not delivered (`brief_not_delivered`), the terminal
and worktree stay and vega saves the brief. Once the user resolved the startup,
`vega mux spawn --resume <pane>` delivers it with the task footer.

On Rex, spawn starts a detached terminal on this host. It needs no herdr-app window.
Children outlive their parent. Lifetime binding, first-turn waits and recovery to a
shell are refused before launch. Use direct spawn with the brief in argv, and
`vega mux show <target>` to inspect startup. Prompt consumption is unknown: vega
retains the brief without declaring it delivered or retrying it automatically.
Only send that brief again after inspecting the terminal.

Rex terminal operations are owner-local for now. Run the command on the owning host;
mail can still cross hosts with `vega post send --host <host> rex:block:<uuid> "<text>"`.
Rex mail is read with `vega post inbox`; vegad never types a terminal pointer,
including for urgent or parent mail. Explicit input uses `vega mux send --now`.
