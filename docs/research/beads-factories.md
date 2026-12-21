# Beads-driven software factories

## TLDR

1. **Recommendation** — Have vegad check for work on a clock and wake a project UAC only when it can act.
2. Yegge describes a Beads-based personal factory called Wheelhouse with named collaborators and headless workers. [Interview, 2026-11-24][talk]
3. He says periodic checks by idle agents cost enough to park some of them. [Interview, 2026-11-24][talk]
4. Gas Town gives each worker an explicit assignment that survives a restart. [Manual, 2026-01-13][manual]
5. Gas City routes work to an agent or pool, then claims a ready bead at startup. [Routing, 2026-12-16][routing]
6. Beads can filter by label and claim the first unblocked match atomically. [Ready, 2026-12-21][ready]
7. vega already looks for one open tracker per project. [Tracker, 2026-12-20][tracker]
8. **Proposal** — Pin an ELI5 and TLDR there, with evidence, a timestamp and the next decision.
9. **Proposal** — Let the Slayer mark tickets for work or hold them in herdr-app. Keep approval separate.
10. **Pilot** — Count missed work, duplicate starts, empty wakes and cost per landed change before expanding.

## ELI5

Imagine one work board per project. The Slayer puts a “go” sticker on a card. Every few minutes
a small program checks whether the parts are there and someone is free. Only then does it call
the coordinator, who gives one worker the job. A card at the top explains what changed and
what needs a decision. If the board cannot be read, the program says so and hands out nothing.
That's the proposed vega workflow.

## What the evidence covers

**Scope, 2026-12-21.** The supplied [epic](vega-bead:vega-kpk7f) asks for ticket-level steering,
one permanent project summary, a dedicated interface and rhythmic UAC wakes. Those are design
goals. Whether Yegge uses labels as his primary human interface or keeps an ELI5 ticket is **unknown**.

**Reading the citations.** Personal practice and numbers below are Yegge's reports, independently
unverified. Product facts describe the cited documents and code, without live trials. Dates are
publication dates for articles and talks, release dates for tagged files, and the public
[vega snapshot date, 2026-12-20][vega] for the comparison. The systems are sampled separately.
Compatibility between these versions is unknown.

## What Yegge actually describes doing

**January, Gas Town.** He cycles through tmux sessions one repository at a time, picks work from
`gt ready`, assigns a substantial task per persistent worker, then returns to answer questions,
accept results or redirect work. His “PR Sheriff” keeps a standing assignment across sessions,
triages pull requests on startup, delegates easy cases and leaves harder ones for human review.
He also reports a supervisor killing active crews after misclassifying them as stale.
[Gas Town Emergency User Manual, 2026-01-13][manual]

**April, Gas City.** Yegge describes a team-built SDK that lets users configure different
arrangements of agents. The published Gas Town roles below are one possible arrangement.
[Welcome to Gas City, 2026-04-24][cityessay]

**By November, Wheelhouse.** Yegge says he built his own next factory directly on Beads.
He talks through design with named agents, with a headless workforce, merge queue and cleanup
jobs behind them. A “seat” preserves a role's scope, authority and history across model sessions.
He describes periodically waking 18 seats to look for work in their lanes, then parking some
to save inference while retaining manual access. The exact interval, assignment schema,
retry limits and merge checks for Wheelhouse are **unknown**.
[Seats and Sunsets, 2026-09-15][seats] · [Software Engineering Daily interview, 2026-11-24][talk]

**What still needs human attention.** In his AI Engineer talk Yegge describes a morning
review that catches both overnight stalls and workers moving too fast for human review.
He gives the example of four workers making no progress overnight.
[Escape from Trash Mountain, 08:44–09:05, published 2026-11-24][summit]

| Scale and cost, self-reported | What the number measures |
| --- | --- |
| [August 24, 2026][fences] | About $5,000/month out of pocket for a 50-agent cluster on discounted subscriptions. |
| [September 15, 2026][seats] | 21 accounts reported. He estimates 55 accounts and about $12,000/month for continuous operation at then-current consumption. This is a projection. |
| [October 27, 2026][counting] | 2,000–4,000 commits per week across machines. Accepted features, defects and cost per useful change are unknown. |

**Assessment.** Track idle wake cost separately from productive work. Dividing a September
projection by an October commit count would mix periods, workloads and definitions of success.

## How a ticket becomes work

### Beads supplies the queue

The [steveyegge release URL, 2026-12-21][old] redirects to
[gastownhall/beads v1.4.1, 2026-12-21][bd]. Three operations matter for dispatch.

| Operation | Documented behavior |
| --- | --- |
| Select | `bd ready` finds open work without active blockers. It excludes in-progress, blocked, deferred and hooked items by default. Repeated `--label` means all, `--label-any` means any, and `--exclude-label` vetoes matches. [Ready, 2026-12-21][ready] |
| Own | `bd ready --claim --json` claims the first match atomically. `bd update <id> --claim` takes a specific item, setting assignee and `in_progress`. The claiming actor renews a lease with `bd heartbeat`. After expiry, `bd reclaim` can return work to the queue. [Coordination, 2026-12-21][coord] |
| Repeat | A formula describes steps, variables and dependencies such as “test needs build”. Cooking makes a reusable prototype. Pouring creates a persistent molecule, an epic with child steps. `bd ready --mol <id>` scopes the ready query to those steps. [Formulas, 2026-12-21][form] · [Molecules, 2026-12-21][mol] · [Ready, 2026-12-21][ready] |

### Gas Town v1.2.1 assigns, supervises and lands

1. **Divide responsibility.** The Mayor coordinates the town. Each repository workspace (rig)
   has a Witness to supervise workers and a Refinery for its merge queue. Humans direct persistent
   Crew. Polecats take discrete assignments in transient sessions. The Deacon supervises the town
   with infrastructure helpers called Dogs. [Roles, 2026-06-06][roles]
2. **Dispatch and see status.** `gt sling` attaches a bead to a worker's hook and starts work.
   Targeting a rig can spawn a polecat. A convoy groups tickets across rigs, shows progress via
   `gt convoy status` and can notify when all tracked issues close.
   [Sling, 2026-06-06][sling] · [Convoys, 2026-06-06][convoy]
3. **Start and resume.** The worker checks `gt hook` and acts immediately. `gt prime` can show
   an inline formula checklist, so a separate bead per step is optional here. The Witness can
   restart a crashed session in the existing worktree. [Startup, 2026-06-06][hook] · [Lifecycle, 2026-06-06][life]
4. **Watch the watchers.** At launch Yegge described startup nudges, daemon pings to the Deacon
   every couple of minutes and a helper called Boot checking the Deacon every five minutes.
   The June daemon reads a configurable recovery interval. Treat the January timings as historical.
   [Welcome to Gas Town, 2026-01-01][town] · [Daemon, 2026-06-06][daemon]
5. **Land or return.** In the default queue path, `gt done` pushes the branch and submits a merge
   request bead. The Refinery formula rebases against the target, creates follow-up work on
   conflict, runs configured checks and sends branch regressions back via `FIX_NEEDED`.
   It supports direct fast-forward and PR strategies. An empty test command skips tests and
   the instructions allow recorded pre-existing failures to pass.
   [Sling, 2026-06-06][sling] · [Lifecycle, 2026-06-06][life] · [Refinery, 2026-06-06][ref]

### Gas City v1.5.3 makes scheduling configurable

**Route and claim.** Labels such as `gc:session` classify records. Work goes to an assignee
or carries `gc.routed_to` metadata. A pool looks for unassigned ready work matching its route.
At session startup `gc hook --claim` atomically takes a ready item and preassigns continuation
siblings. [Bead tutorial, 2026-12-16][routing]

**Decide when to run.** Orders can trigger formulas by cooldown, cron, condition, event or
manual request. By default an open batch suppresses another run and a timeout checking for
open work skips dispatch. The documented exceptions include repeat-safe jobs and probes
that consume no bead work. [Orders, 2026-12-16][orders]

**Size and observe.** Each tick a pool's `scale_check` measures demand. The orchestrator
respects minimum and maximum active sessions and retires idle ones. A dashboard and
`gc events --follow` expose activity. Sequence numbers allow replay after disconnects.
[How Gas City works, 2026-12-16][gc]

**Assessment.** The useful split for vega is human intent, dependency readiness, exclusive
ownership and a separate landing verdict. A single “go” label can only express the first.

## Comparison with vega

The middle column describes the public vega revision. The last column is my assessment
against the Slayer's goal. “Keep” identifies an advantage for this workflow.

| Concern and external reference | vega evidence | Assessment |
| --- | --- | --- |
| [Town roles, 2026-06-06][roles] | A project UAC coordinates headless sentinels. `mux spawn --bead` already considers tier labels and issue type. [UAC, 2026-12-20][uac] · [Mux, 2026-12-20][mux] | Keep a single accountable coordinator per project. Give it a durable brief before adding supervisor roles. |
| [City routing, 2026-12-16][routing] | `uac-lane` identifies sentinel work. `slayer-decision` children carry questions. [Rules, 2026-12-20][rules] · [UAC, 2026-12-20][uac] | Add a separate vocabulary for human intent. Keep lane, model selection and decision ownership independent. |
| [Convoys, 2026-06-06][convoy] | Claim can create a missing `uac-tracker` epic and refuses duplicates. `uac status` writes the last report time. [Claim, 2026-12-20][tracker] · [Tracker fields, 2026-12-20][beads] · [Status, 2026-12-20][status] | Reuse that permanent identity. A reader needs a current explanation and must leave the reporting cursor alone. |
| [City dashboard, 2026-12-16][gc] | herdr-app groups projects and agents in the sidebar. The inbox mod offers Answer and Dismiss on decisions. [UI, 2026-12-20][ui] · [Mod, 2026-12-20][mod] | Keep the decision path. Add ticket browsing and steering beside it. |
| [City orders, 2026-12-16][orders] | The schedule type covers one-shot, daily and weekly slots. vegad already limits reminders for unchanged unread mail. Rex mail stays pending for manual inbox reads. [Timer, 2026-12-20][timer] · [Delivery, 2026-12-20][delivery] · [Post, 2026-12-20][post] | Add a short project check with explicit acknowledgement. Pilot on hc. A successful post alone cannot establish that the UAC acted. |
| [Erroneous cleanup, 2026-01-13][manual] | vegad treats missing or stale evidence as unverifiable. Completed work arrives by mail without an extra attention wake. [Supervision, 2026-12-20][vegad] | Keep this stronger safeguard. Lease expiry alone should trigger investigation. |
| [Refinery, 2026-06-06][ref] | Project merge rules prevail. The default asks for a green gate on the current head and prohibits rebasing pushed history. [Landing, 2026-12-20][rules] | Adopt a visible landing queue. Keep vega's gate and branch rules, including human decisions for risky changes. |
| [Atomic claims, 2026-12-21][coord] | Replication is the documented default. Central SQL is approved with a staged client and a disposable recovery rehearsal. The runbook requires a separate cutover decision. [Sync, 2026-12-20][sync] · [Design, 2026-12-20][central] · [Drill, 2026-12-20][cut] | Actual rollout is unknown. A local claim cannot establish exclusivity across disconnected copies. Require one authoritative dispatcher and store for the pilot. |

## Staged proposal for the Slayer

Everything below is a recommendation. The labels, UI and timings are proposed behavior.

### 1. Publish one project card

Use the open `uac-tracker` epic itself. Pin it even when the UAC is asleep. On first claim
create it if missing. Surface duplicates for repair and stop automatic dispatch. Let the UAC
update a dedicated summary field after a material change, preserving decisions, human notes
and `last_status`. Show the time of the last successful scan separately from the last edit.
After two missed checks mark the view stale and retain the last good text.

> **ELI5** — The export works on small files. A large file still crashes it.
>
> **TLDR** — One fix landed. One test is red. Next up is a memory limit test.
> The Slayer needs to decide whether to delay release.
>
> **Evidence** — Link the landed commit, failing check, ticket and decision. Show owner,
> update time, last verified time and next scheduled check.

**Exit test.** A new UAC can recover the work, next action and pending decision from the
card and linked tickets. Opening the view twice leaves the report cursor unchanged.

### 2. Add steering in herdr-app, initially in preview

Start with a pinned summary and four lists for decisions, ready work, active work and holds.
Opening a ticket shows its dependencies, owner, last action, branch, gate and why it would
or would not run. Offer **Go**, **Hold** and **Clear** with a preview of the resulting state.
Keep answering decisions in the inbox. Give the mod a read-only project query that a standalone
TUI could reuse if the Slayer needs it away from herdr-app.

| Proposed control | Meaning and limits |
| --- | --- |
| `steer:go` | Allow this ticket to enter selection once ready. No implicit approval of children, spending overrides, permission prompts or landing. |
| `steer:hold` | Veto new starts and landing. For active work, ask the UAC to checkpoint safely and acknowledge. Keep the existing owner until reconciled. |
| Clear | Remove both steering labels. Leave the ticket visible for manual triage. No automatic start. |
| Both or unknown `steer:*` | Show a conflict and block dispatch until corrected. Preserve unrelated labels. |
| Existing fields | Use native priority, dependencies, state and assignee. Reserve `tier:*`, `uac-lane`, `uac-tracker` and `slayer-decision` for their existing purposes. |

Only accept steering changes attributable to the Slayer through an authorized write path.
If provenance is unknown, show a suggestion for confirmation. Record actor, previous state,
new state and revision. Reject stale edits. A reopened ticket needs fresh intent.

**Exit test.** Replay a blocked “go” ticket, a late hold and two conflicting edits in preview.
Show the same selection and explanation after restart, with zero spawns.

### 3. Wake one UAC on demand

1. **Every five minutes**, stagger checks by project on the owning vegad. Coalesce missed ticks
   into one check. Read current intent, dependency readiness, outstanding decisions and unfinished
   dispatches. Recheck blocked tickets even if no label changed. Keep existing urgent mail immediate.
2. **Filter before spending.** Skip tracker and decision beads, held work, already owned items and
   ambiguous data. Sort remaining ready tasks by priority, then oldest first. Start with one
   active lane. If the owner, store or capacity is unknown, expose the reason and wait.
3. **Wake once.** Persist one pending request per project with a sequence number and candidate IDs.
   Mail the current UAC a pointer. Coalesce later changes while busy. Require a recorded UAC
   acknowledgement. On timeout inspect the same request, back off and surface it after two missed
   ticks. Never start a second worker on an uncertain delivery.
4. **Revalidate before acting.** The UAC rereads the ticket and checks current ownership, scope
   and hold state. Claim in the authoritative store, record a dispatch ID and renew the lease as
   the claimant. Bind the sentinel brief and spawn receipt to that ID. On a crash between spawn
   and receipt, reconcile against mux inventory, mail and branch evidence before any retry.
   If a sentinel lacks Beads access, the UAC owns all ticket updates.
5. **Settle.** Record the result and head, recheck holds and the gate, then land under project
   rules or file a decision. Record landing evidence before closing and refreshing the summary.
   For a new blocker, record the dependency and release capacity. Keep uncertain work visible.

**Example.** The Slayer marks a blocked export fix Go at 09:01. At 09:05 the board names the
missing dependency without waking a model. The dependency closes at 09:07. At 09:10 vegad sends one
request. A hold arriving before the UAC acts cancels selection. The UAC records the reason
and acknowledges the request without spawning.

### 4. Expand only after a measured pilot

Run one project in preview for a week, then enable one lane with an off switch. Compare
eligible-to-acknowledged latency, missed tickets, duplicate starts, idle model turns, stale
summary time, human interventions and cost per landed change against the manual week.
Report cost as unknown where usage is unavailable. Test restart, UAC relocation, stale reads,
claim races, missing receipts and a failed gate. Require zero duplicate starts, unauthorized
actions or lost holds before adding projects. Disable new dispatch on any violation, preserve
claims and let the UAC reconcile outstanding work manually. Consider direct sentinel pulls
only after proving shared claim and recovery behavior across hosts.

## Open questions for the Slayer

- Should Go cover individual tasks only, or should the UI offer a reviewed batch for an epic?
- Is herdr-app enough for the first release, or is terminal-only steering essential on day one?
- Is five-minute pickup acceptable, and which events merit an immediate wake or quiet hours?
- Should a hold on active work request a checkpoint or simply prevent landing?
- What per-project spend and concurrency limits should stop new work?

[summit]: https://www.youtube.com/watch?v=SRhXgeNluIk&t=524s
[talk]: https://aitinkerers.org/explore/topics/episodes/436-steve-yegge-on-building-software-factories/transcript
[manual]: https://steve-yegge.medium.com/gas-town-emergency-user-manual-cf0e4556d74b
[old]: https://github.com/steveyegge/beads/releases/tag/v1.4.1
[bd]: https://github.com/gastownhall/beads/releases/tag/v1.4.1
[vega]: https://github.com/durandom/vega/commit/24fcd49bc0c977e99eef22d29bf4101377cc4739
[seats]: https://yegge.ai/essays/seats-and-sunsets/
[cityessay]: https://yegge.ai/essays/welcome-to-gas-city/
[town]: https://yegge.ai/essays/welcome-to-gas-town/
[counting]: https://yegge.ai/essays/the-counting-house/
[fences]: https://yegge.ai/essays/fences-not-sandboxes/
[roles]: https://github.com/gastownhall/gastown/blob/v1.2.1/docs/overview.md
[life]: https://github.com/gastownhall/gastown/blob/v1.2.1/docs/concepts/polecat-lifecycle.md
[sling]: https://github.com/gastownhall/gastown/blob/v1.2.1/internal/cmd/sling.go
[ref]: https://github.com/gastownhall/gastown/blob/v1.2.1/internal/formula/formulas/mol-refinery-patrol.formula.toml
[hook]: https://github.com/gastownhall/gastown/blob/v1.2.1/docs/concepts/propulsion-principle.md
[convoy]: https://github.com/gastownhall/gastown/blob/v1.2.1/docs/concepts/convoy.md
[daemon]: https://github.com/gastownhall/gastown/blob/v1.2.1/internal/daemon/daemon.go
[ready]: https://github.com/gastownhall/beads/blob/v1.4.1/docs/cli-reference/ready.md
[coord]: https://github.com/gastownhall/beads/blob/v1.4.1/docs/multi-agent/coordination.md
[mol]: https://github.com/gastownhall/beads/blob/v1.4.1/docs/workflows/molecules.md
[form]: https://github.com/gastownhall/beads/blob/v1.4.1/docs/workflows/formulas.md
[routing]: https://github.com/gastownhall/gascity/blob/v1.5.3/docs/tutorials/06-beads.md
[orders]: https://github.com/gastownhall/gascity/blob/v1.5.3/docs/tutorials/07-orders.md
[gc]: https://github.com/gastownhall/gascity/blob/v1.5.3/docs/getting-started/how-gas-city-works.md
[tracker]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/plugins/uac/src/main.rs#L858-L887
[status]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/plugins/uac/src/main.rs#L1697-L1751
[beads]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/plugins/uac/src/beads.rs#L263-L340
[uac]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/docs/design/uac-role.md
[rules]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/docs/design/uac-rules.md
[mux]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/plugins/mux/SKILL.md
[post]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/plugins/post/SKILL.md
[vegad]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/docs/design/vegad.md#supervision-from-orca-orchestration
[delivery]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/docs/design/vegad.md#L108-L122
[mod]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/config/herdr-app/mods/vega-inbox/main.js#L72-L100
[ui]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/docs/design/herdr-app-ui.md
[sync]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/docs/design/beads-sync.md
[central]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/docs/design/beads-central.md
[cut]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/docs/design/beads-cutover.md
[timer]: https://github.com/durandom/vega/blob/24fcd49bc0c977e99eef22d29bf4101377cc4739/crates/vega-schedule/src/when.rs#L1-L26
