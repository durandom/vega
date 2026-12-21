# Steering vega from Beads

## TLDR

Pin the project summary on the open tracker. The Slayer selects work in herdr-app.
Go on an epic covers the children shown at confirmation. Hold stops starts and landing.
A running sentinel finishes its current step, commits on its branch and waits.

One vegad checks vega every five minutes. It mails one numbered request to the owning UAC
when work is eligible. The UAC claims, briefs, supervises and decides whether to land.
Run seven days in preview, then open one lane. Any safety violation switches automation off.

**Design, 2026-12-21.** [The decision](vega-bead:vega-kpk7f.2) selects vega for the pilot.
This design builds on the [research](../research/beads-factories.md#staged-proposal-for-the-slayer).
The interfaces below are proposals. The deployed Beads mode and available herdr-app
support for verifying a human click are unknown.

## What the Slayer sees

Open **Work** beside the project inbox in the [sidebar](../../config/herdr-app/mods/vega-sidebar/main.js).
Keep the card above the scrolling lists, even without a live UAC. A preview card might read

> **ELI5** — You can see which fixes are waiting. Nobody has started them yet.
>
> **TLDR** — Preview day 4. Two fixes qualify. A third waits for a test.
>
> **Evidence** — [Pilot scope](vega-bead:vega-kpk7f) · [Limits](vega-bead:vega-kpk7f.2)
>
> **Next decision** — None. The UAC will review the preview on day 7.

### One tracker, two clocks

[UAC claim](../../plugins/uac/src/main.rs) finds or creates the open `uac-tracker` epic
and refuses duplicates. [Tracker helpers](../../plugins/uac/src/beads.rs) read
`metadata.last_status` and fall back to creation time. The status report advances this cursor.

Add `ProjectCardV1` in the tracker field **`metadata.vega_card`**. Store a JSON string
with schema 1, `eli5`, `tldr`, `evidence[]` (caption and bead, commit or check link),
`next_decision` (ID and question, or null), `next_action`, `owner`, `edited_at` (UTC)
and `through_event` (last material event covered). Write just this key via
`update --set-metadata`. Test string round trips on each supported bd version.
Preserve description, notes, comments, other metadata and all children.

The UAC publishes on first claim and after a landing, failure, new blocker, changed plan,
Hold, decision or handover. Add `vega uac card set` with JSON on stdin, the expected
card revision and a current owner check. Require read-back. On takeover verify the
card against the linked evidence. A scan alone never changes the text or its timestamp.
Neither opening Work nor publishing a card may call `report`, `set_tracker_since`
or `vega uac status`. Test two reads and a publish between status reports.

Display editor, edit age, last successful full scan and next due time separately.
Mark **update due** on a newer material event. Mark **stale** after two missed
five-minute checks or ten minutes with a missing or overdue card. Time this in vegad
even with the window shut. On read failure immediately show the error and disable actions.
Keep any already rendered text dimmed with its timestamp. Never serve it as a fresh read.
Zero or multiple trackers block dispatch. Offer claim or repair instructions, never create on read.

### Board and ticket

| List | Rows and actions |
| --- | --- |
| Decisions | Open `slayer-decision` items, answer state and what they block. Open the project in [VegaInbox](../../config/herdr-app/mods/vega-inbox/main.js) for Answer or Dismiss. |
| Ready | Unowned, dependency-ready work. Show eligible items first, then those missing Go or budget. |
| Active | Claims, dispatches, waits and results awaiting landing. Keep held workers visible here too. |
| Held | Direct and inherited holds, checkpoint state, conflicts and unverified intent. |

Provide search across all tickets, including epics, blocked and deferred work.
Expand an epic to inspect included and excluded children. Open a row for status, priority,
dependency edges and blockers, owner, sentinel host/pane, branch and head, last action,
gate verdict and tested SHA. Show direct and effective intent with source, request sequence,
and every reason it cannot run. Missing evidence reads **unknown**. A green verdict
for a different head reads **outdated**.

Add [API methods](../../crates/vega-api/src/lib.rs) `steering.get` and `steering.ticket`
to the [vegad socket](../../plugins/post/src/api.rs). Return versioned `BoardV1`
(project ID, epoch, revision, mode, owner, clocks, errors, card, lists, next page)
and `TicketV1` (detail above, revision, allowed actions and reason codes).
Page by revision and opaque cursor. Restart pagination on change. Resolve projects by
[full ID](project-identity.md). A future TUI can use the same read methods.

Add `vega bd board --project ID [--ticket ID] --json` to [Cmd](../../plugins/bd/src/main.rs).
It reads the owner's socket. Follow the inbox's argv-based local or remote `hc exec`
pattern from the new `vega-steering` overlay. Resolve the host from the project binding.
Refresh on open, after actions and every 15 seconds while visible. Ignore late responses
for a previous project or revision. Never acknowledge mail, edit beads or wake a model on read.
Use the same Rust selection function for the board, preview and dispatcher.

## What a click authorizes

| Control | Effect |
| --- | --- |
| **Go** (`steer:go`) | Permit selection once ready. No approval of a prompt, expense exception, decision or merge. |
| **Hold** (`steer:hold`) | Veto starts, resumes and landing. Cancel unconsumed launch rights. Keep claims. |
| **Clear** | Remove the target's steering labels and intent. Return to manual triage. No automatic start or resume. |

Offer **Go**, **Hold** and **Clear** on each task and epic except trackers and decisions.
Replace only `steer:*` labels. Preview every removal, including malformed labels.
Leave priority, tier, dependencies, owner and [lane labels](../../crates/vega-herdr/src/lanes.rs)
alone. An epic is a control surface. Never spawn the epic.

* **Epic Go** stores a reviewed snapshot on the epic's action record. List all direct
  children by ID, title and revision. Include blocked and active tasks. Show closed items,
  decisions, trackers and nested epics as excluded with reasons. Never recurse for Go.
  Store the included IDs and membership revisions. Do not copy labels onto child beads.
  A child added, moved in or reattached later needs its own Go. Refreshing the board
  never expands the batch. Close or reopen invalidates old Go. Check lifecycle and
  parent-edge history even across missed scans. Unknown history requires reconfirmation.
* **Epic Hold** covers the current subtree and later additions. Preview active workers
  and descendants affected. Any ancestor Hold wins over a child Go. Keep active
  checkpoint obligations even after reparenting. Detect cycles or ambiguous parentage
  and stop selection. A Hold stays binding until verified replacement or Clear.
* **Precedence** after vetoes is direct Go, then snapshot Go. A direct Hold survives
  a batch Go. Clearing a child suppresses its current batch grant by recording that
  batch revision. Clearing an epic retires its batch or veto and retains independent
  child actions. Preview any grants that would become effective again. A checkpointed
  worker always needs explicit UAC review before resuming.
* **Conflict** means both labels, an unknown `steer:*`, a missing receipt or any
  disagreement with the last verified action. Treat raw edits as suggestions.
  Block starts and landing until repaired. Preserve the last verified Hold even if
  someone removes the label. Never turn an unverified label into a Slayer instruction.

### Confirmation and audit

`steering.preview` returns the exact before/after diff, eligible count, exclusions,
vetoes, checkpoints and landing impact. Bind the preview to the project, owner epoch,
target, action, sorted membership and affected revisions. Use a single-use random
challenge with a two-minute expiry. Confirm with a second click. Re-read everything
under the project lock. Any changed input requires a new preview.

[UI registration](../../plugins/post/src/ui_registry.rs) accepts client-supplied fields.
[Human activity](../../plugins/post/src/human.rs) records recency.
[Beads actor names](beads-sync.md#claim-identity-bd-shim) are overridable.
None proves the Slayer confirmed this change.

Require a trusted native herdr-app bridge restricted to the installed steering mod.
It displays the bound diff and requests Slayer verification in the foreground.
Sign the challenge and diff digest with an enrolled, user-verifying platform signer
inaccessible to agent processes. Verify the pinned signer and mod identity at the
owning vegad in `steering.apply`, including for forwarded actions. Never export signing
authority to JavaScript, CLI arguments or mail. Reject synthetic commands, wrong host,
expired proof and replay. If the bridge cannot enforce these boundaries, keep the board
read-only and test with fixtures. Prove this integration before enabling live writes.

Append `SteerEvent` with action ID, UTC time, project, epoch, actor, origin, proof reference,
old and new labels, cause, revisions, batch and outcome. Record refusals too.
In one transaction consume the nonce and store pending intent. Block affected starts and
landings immediately. Write the bd label delta, verify labels and membership, then append
the applied outcome. On timeout or partial success keep the block and reconcile by action ID.
Show **unconfirmed** if the owner cannot be reached. A local click alone has no effect.
A repeated ID returns the recorded outcome. Never replay a write blindly.

## One authority across both Beads modes

Pin one owner host, canonical project ID, Beads database, Git common directory and
epoch in operator configuration. Start with vega on ganymede. Require agreement with
the live local [schema 2 claim and location](../../crates/vega-herdr/src/state.rs),
[Git identity](../../crates/vega-herdr/src/project.rs) and a unique live registry owner.
A group claim alone supplies no checkout. Missing, stale or conflicting evidence stops
dispatch. Show the reason. No election based on a timeout or registry absence.

Give that host's vegad sole write access to a durable SQLite ledger at
`$XDG_STATE_HOME/vega/steering/v1.sqlite`. Hold a process lock for its lifetime.
Use a transaction for each state transition and compare the epoch and expected revision.
Keep immutable events and rebuildable current state. Never start with a blank ledger
after loss. Mirror action and dispatch references in bead notes for handover.
Beads owns work and claims. The ledger owns verified intent, sequence numbers and permits.

| Ledger record | Invariant |
| --- | --- |
| `ProjectState` | One row per project with epoch, mode, kill reason, next sequence, scan clocks and card event watermark. |
| `SteerEvent` | Unique action and nonce. Keep the exact child set and revisions. Each applied event supersedes the last for its target. |
| `Request` | Keyed by project and increasing sequence. Unique pending row per project. Store epoch, revision, reasons, ordered IDs, delivery attempts, deadline and ack. |
| `Dispatch` | Unique ID per attempt. At most one unsettled row per project and bead. Keep claim, epoch, tier, budget day, phase, branch, head, pane, session and receipts. |

Route all steering, claims for pilot work and landing checks through this owner.
Sentinels receive the bead text. The UAC writes notes and owns the lease, including
for hosts without bd. The two storage adapters share the same selection logic.

* **[Replication](beads-sync.md#sync-rules-vegad)** permits independent writers today.
  Designate one registered clone as the only writable authority for pilot work.
  Restrict remote pushes to that clone and disable competing local claims on pilot
  work. Other clones can observe or forward to the owner. A successful pull cannot
  prove exclusivity. An offline claim elsewhere has no launch or landing rights.
  Use [Project::validate_location, State and try_lock_project](../../crates/vega-bd-sync/src/store.rs)
  around bounded reads and writes. Run the [registered binary](../../crates/vega-bd-sync/src/bd.rs).
  Skip busy, stopped, errored, behind or unverified clones. Require a successful pull
  within two minutes. Verify local writes on that clone. Never fail over to a replica.
* **[Central SQL](beads-central.md#staged-client)** uses the assigned attachment and
  [client::run](../../plugins/bd/src/client.rs) through
  [central_bd_command](../../crates/vega-herdr/src/service_config.rs).
  Use [central_reads::command](../../plugins/post/src/central_reads.rs) for background
  reads. Require a healthy schema 2 report and fresh queries. No replication, local
  fallback, offline mutation queue or cached authorization. A timeout after a write
  means unknown until checked on the same server. Keep one dispatcher even with SQL.

For relocation or cutover switch off, drain in-flight effects and fence the old writer.
Transfer the ledger including counters, holds and unresolved work under the fence.
Verify the new store, move the owner binding, increment epoch and invalidate old permits.
Reconcile all claims and receipts before re-enabling. If the old owner cannot be fenced,
or exclusive writes cannot be enforced, stay in preview. Rehearse both directions
alongside the [cutover runbook](beads-cutover.md).

## From eligible to acknowledged

Start a dedicated bounded worker in [Jobs::spawn](../../plugins/post/src/unix.rs)
outside `--once`. Keep it independent of [bdsync::enabled](../../plugins/post/src/bdsync.rs)
and [overview demand](../../plugins/post/src/read_model_worker.rs). Never block the
relay on bd, Git or network I/O. Use four workers at most, one scan per project,
a five-second limit per read and a 30-second scan budget. Incomplete results mean unknown.

1. Schedule each project at `hash(full project ID) mod 300` seconds into every UTC
   five-minute interval. Use a stable hash. Coalesce missed ticks into one scan.
   No quiet hours. Recheck blocked work without waiting for label edits.
2. Read the complete open set, parent edges, revisions, relevant history, outstanding
   decisions and all ready IDs as read-only JSON. Compare the database revision and
   ledger revision before and after the scan. Drop partial, truncated or changing results.
   Cross-check [ready and claim semantics](../research/beads-factories.md#beads-supplies-the-queue)
   against installed bd versions in fixtures.
3. Require a verified Go and an open, unassigned, dependency-ready task, bug, feature,
   chore or research item. Exclude trackers, decisions, epics, vetoes, existing claims,
   live or uncertain dispatches and unresolved blocking decisions. An answer still
   needs the UAC to resolve the blocker. Ignore unrelated questions. Require a scope
   and acceptance criteria. The UAC rejects unclear briefs at ack. Apply lane, tier, host and
   capacity checks below. Sort by numeric priority ascending, oldest creation, then ID.
4. For available slots persist one `Request` before publishing a mail pointer with
   project, epoch and sequence. Include only actionable candidates. If pending, replace
   its candidate set and increment its revision on material change. Preserve the first
   eligible time. A late Hold removes the candidate immediately. Keep urgent reasons.
   Withdraw an empty request. A withdrawn request cannot authorize work.
5. Add `vega uac dispatch show` for the latest request and `vega uac dispatch ack` with epoch, sequence,
   revision and a disposition per candidate or event. Verify the owning pane and claim.
   Accept, defer with a reason and retry condition, or reject with evidence. Commit ack
   and accepted reservations together. Duplicate ack returns the prior result. Reject
   stale acks and reload. Suppress deferrals until their condition changes and rejections
   until a new revision. A mail receipt or inbox read never counts as ack.
6. At five minutes without ack inspect delivery and ownership. Let
   [post delivery](../../plugins/post/src/delivery.rs) handle its unread reminder.
   Retry confirmed failed publication with the same sequence after 5, 10, then 20
   minutes. Surface a persistent note after two missed checks. Stop retries after
   the third retry. For uncertain delivery inspect quietly. Never create a second
   request to recover from silence.

### Immediate events

Enqueue these on observation. Reuse the original mail as the wake. Associate its event
ID with the pending request or open one for review even with no free lane. A busy UAC
gets the new reason on the same sequence. Respect [vegad delivery guards](vegad.md#shape).
Reconcile missed events on the next scan. Deduplicate by source event ID across restart.

| Trigger | Producer and key |
| --- | --- |
| Answered `slayer-decision` | [UAC answer](../../plugins/uac/src/main.rs) or [verified Uber answer](../../plugins/post/src/uber.rs). Use decision and answer revision. Dismissal is distinct. |
| Red CI on main | Maintain a [Watch](../../crates/vega-ci-watch/src/store.rs) for the owner's main branch. Extend [poll::Outcome](../../crates/vega-ci-watch/src/poll.rs) and [ci::Event](../../plugins/post/src/ci.rs) with project, branch, head and verdict transition. Wake on entry to red for that head. |
| Sentinel done or blocked | Correlate [done and send](../../plugins/post/src/client_common.rs) with dispatch, child session and mail ID. Add a typed blocked reason to Send. Keep ordinary parent mail immediate. |

A wake asks the UAC to review, even when dispatch is off. Never infer permission
from mail text. Preserve [completion without a second wake](vegad.md#supervision-from-orca-orchestration).
If the owner is absent, retain the review reason for the next verified claim.

## From ack to landing

### Hard bounds

* Start with **one lane**. Enforce at most **two** concurrent auto-started sentinels
  per project. Count reservations, running, checkpointed and uncertain workers until
  reconciled. A confirmed terminal result frees the slot. Keep the bead locked until settled.
* Limit the pilot to **eight automatic starts per UTC day** across projects. Reserve
  against that counter transactionally. Charge at launch authorization. Recheck the day
  at consumption. Release unused reservations only on proven cancellation. Never refund
  an uncertain launch. Persist through restart, moves and switch changes. The single
  pilot owner holds the counter. Do not split the budget across hosts.
* Use [tier::Policy and Selection](../../plugins/mux/src/tier.rs) from `--bead` on
  the owner checkout. Require exactly `tier:flagship` for flagship. Reject ambiguous
  tiers, unlabelled flagship defaults, model overrides and `--why` bypasses on auto work.
* Require at least **20% Codex capacity** for every automatic start. Use
  [capacity::read and for_provider](../../crates/vega-herdr/src/capacity.rs) for
  the binding Codex account window. Compare unrounded `Headroom.left`. Reject absent,
  future, stale, invalid or ambiguous samples. Check observation times on `Reading`.
  No credit or reset-plan override. Recheck at launch. Today's
  [hc spawn warning](../../plugins/mux/src/hc_spawn.rs) runs after terminal creation.

### Launch once

1. The UAC rereads the selected bead under the owner fence. Verify the same scope,
   intent, blockers, owner, budgets and available target. Claim that exact ID with
   `update ID --claim`. Verify assignee and in-progress status. A lost race cancels
   the reservation. Record the dispatch ID on the bead. Have vegad run `heartbeat`
   for that UAC actor before half the lease expires while ownership is verified.
   On loss or expiry freeze and investigate.
2. Bind a single-use launch permit to epoch, dispatch, bead, UAC, target, branch,
   model and brief digest. Use [mux spawn](../../plugins/mux/src/unix.rs) with
   `--bead`, a feature worktree and a [self-contained brief](uac-rules.md#sentinels).
   Include the ID, Hold protocol, expected result and gate. Follow host placement rules.
3. Serialize final permit consumption with Hold and off at the owner. Check again
   immediately before `mux.spawn`. Persist `launching` before the call. Add optional
   `dispatch_id` to [SpawnRecord](../../crates/vega-herdr/src/state.rs) and verify
   [target persistence](../../plugins/mux/src/spawn_record.rs). Record pane, session,
   branch and brief delivery before declaring `running`.
4. A crash, missing receipt or failed brief can leave a live terminal. Mark uncertain.
   Compare inventory, spawn records, mail, claim and branch before any manual recovery.
   Never auto-retry a launch. A failed gate returns to the UAC with evidence.
   Record blockers as dependencies. Refresh the card on each material outcome.

### Hold and landing races

A confirmed Hold fences new work immediately. Notify the UAC and have it send the
checkpoint instruction through parent mail. The sentinel finishes the current safe
step, commits on its feature branch, reports dispatch, branch and SHA, then waits.
If a safe commit is impossible, report blocked and wait. The UAC records the checkpoint,
keeps the lease and uses [UAC hold](uac-role.md#keep-the-state-in-beads) to park the pane.
This [park record](../../plugins/uac/src/main.rs) suppresses attention. New parent
work can clear it. Check the steering veto independently before sending new work.
Show **checkpoint pending** until verified. Escalate after one missed tick. Never
treat silence as success. Clear alone cannot restart a worker.

Require the same veto check for manual starts on enrolled work, brief retries,
unpark and landing. Match by project and bead or bound branch. Reject ambiguous matches.
Add dispatch identity to [land::Receipt](../../plugins/uac/src/land.rs).
Check before merge, on resume and before **each** Git push inside `push_using`.
That function can retry an SSH timeout within one call from `step_inner`. Extend
[Live::validate](../../plugins/uac/src/land/live.rs). Keep [vega's landing policy](../../.vega/land.toml),
the [current-head gate](uac-rules.md#landing) and existing merge authority.
Record the integrated SHA and gate evidence before close. Never auto-land from Go.

Order each irreversible call and Hold through the same project lock. Give mux and land
a scoped guard on the owner's socket. Persist the attempt before allowing submission.
On disconnect with no receipt mark it uncertain. Never hold the lock through builds
or gate waits. A Hold that wins cancels the effect. If launch or push
was already submitted, show **in flight** until reconciled. Checkpoint a launched worker.
Report an already completed push with its SHA. Never promise rollback. An unknown
push result blocks further effects. The pilot requires all starts and target updates
for steered work to use the guarded paths. Direct Git writes outside them cannot be
prevented by a label.

Example with a zero-offset project. At 09:01 the Slayer selects an export fix.
At 09:05 the board names its dependency. The dependency closes at 09:07. At 09:10
vegad sends request 41. Hold at 09:11 invalidates the candidate. A delayed ack for
the old revision fails. The refreshed view shows Hold and zero starts.

## Pilot on vega

Add `mode = "off" | "preview" | "live"` per project in
`$XDG_CONFIG_HOME/vega/steering.toml`. Missing or invalid configuration means off.
Expose mode, lane count, last scan, next tick and the last refusal on Work.
Provide **Stop dispatch** there and `vega uac dispatch off` on the owner.
Persist the stop before acknowledging. Recheck it at every effect boundary.
Cancel pending starts and unused permits. Keep holds, existing claims, checkpoint
handling, ordinary mail and the audit log. Reconcile outstanding work manually.

A duplicate start, unauthorized action, exceeded limit or lost Hold trips a durable
kill switch for the whole pilot. Freeze launches and landing, record the offending
IDs and notify the UAC and Slayer. A restart or config edit cannot clear it.
Require reconciliation, an incident record and explicit operator reset to preview.

1. Collect a seven-day manual baseline. Record the UAC's pickup times, interventions,
   landed heads and usage coverage. Exercise steering with fixtures first.
2. Run **seven full days in preview**. Use the same scans, event stream, eligibility
   and budget rules. Record would-wake, candidate order, reasons and would-start in
   an isolated simulation log. The dispatcher sends no mail, writes no beads, claims
   nothing, consumes no real budget and invokes neither mux nor land. Existing mail
   continues. The Slayer can explicitly publish intent and the UAC can edit the card.
   A real Hold still binds manual work. Label simulated effects clearly.
3. Review the report and replay failures with the UAC. Require working stop and
   provenance checks, a fenced authority, zero violations and no unexplained misses.
   Otherwise stay in preview. Discard simulated reservations. Revalidate each Go.
   Enable **one live lane on vega** explicitly. Compare the first live week using
   the same definitions. Any expansion needs a separate review.

Report sample size, period, mode and missing observations with every metric.
Do not count unavailable evidence as zero. Group by project, bead and eligibility
episode. An episode starts at the first qualifying observation and ends on pickup
or loss of eligibility.

| Measure | Calculation |
| --- | --- |
| Eligible to ack | Median and p95 from first eligible observation to durable UAC ack. Report open ages separately. Show manual pickup and simulated request latency separately. Preview ack latency is unknown. |
| Missed | Independently replay scan inputs and change history. Count continuously eligible episodes with no request by the next successful tick. Track unacked requests after ten minutes separately. |
| Duplicate starts | Count excess worker identities for one assignment, including retries with a new dispatch ID. Compare inventory and receipts. |
| Empty wakes | Count dispatch-induced UAC turns with no actionable candidate or review event on reread. Split late Holds from stale data. |
| Stale card time | Sum stale intervals until successful verification and publication catch up. Report minutes and share of wall time. |
| Interventions | Count manual corrections, stops, claim repairs and forced reroutes by cause. Exclude ordinary Go and decision answers. |
| Cost per landed change | Divide measured UAC and worker spend, including idle wakes and failed attempts, by distinct integrated main SHAs. Report unknown for incomplete pricing, missing usage or no landings. |

## Implementation tasks in order

1. **Establish the owner and storage boundary.** Add `plugins/post/src/steering/store.rs`,
   `steering/source.rs` and the SQLite dependency in [post Cargo.toml](../../plugins/post/Cargo.toml).
   Wire [Jobs](../../plugins/post/src/unix.rs) and [central reads](../../plugins/post/src/central_reads.rs).
   Accept when two daemons, a stale clone, broken SQL, an unfenced move and an old
   epoch cannot obtain competing rights. Test restart and mode switch with retained counters.
2. **Publish the tracker card.** Extend [beads.rs](../../plugins/uac/src/beads.rs),
   [UAC commands](../../plugins/uac/src/main.rs) and [the role guide](uac-role.md).
   Accept when missing and duplicate trackers are visible, unrelated fields survive,
   the stale clock works offline and repeated reads leave the report cursor unchanged.
3. **Implement and verify steering actions.** Add `plugins/post/src/steering/intent.rs`,
   `steering/proof.rs` and the native herdr-app confirmation bridge. Its upstream
   file path is unknown. Extend [api.rs](../../plugins/post/src/api.rs) and
   [METHODS](../../crates/vega-api/src/lib.rs). Accept when spoofed, stale, replayed and
   partial writes fail closed. Test late children, reopen, Clear, nested Hold and races.
4. **Expose the board and selection reasons.** Add `plugins/post/src/steering/board.rs`,
   `steering/select.rs` and `plugins/bd/src/board.rs`. Extend [bd Cmd](../../plugins/bd/src/main.rs).
   Accept when both adapters produce identical paged results on equivalent fixtures.
   A later reader can explain a blocked Go with no write or wake.
5. **Ship the herdr-app Work overlay.** Add `config/herdr-app/mods/vega-steering/{main.js,mod.json}`.
   Wire the [sidebar](../../config/herdr-app/mods/vega-sidebar/main.js),
   [Unit](../../plugins/config/src/lib.rs), [sources](../../plugins/config/src/sources.rs)
   and [mod mapping](../../plugins/config/src/herdr_app.rs).
   Extend [mod tests](../../scripts/herdr-app-mods.test.mjs). Verify remote failure,
   stale refresh, exact batch preview, confirmation and navigation to the inbox.
6. **Schedule requests and immediate reviews.** Add `plugins/post/src/steering.rs`,
   `steering/request.rs` and `plugins/uac/src/dispatch.rs`. Wire Jobs, UAC answer,
   Uber, CI and post producers linked above. Accept when a fake clock proves staggering,
   coalescing, late Hold, ack replay, backoff and one wake per urgent event.
   Preview must produce only simulation records.
7. **Guard claims, starts and limits.** Add `plugins/post/src/steering/dispatch.rs`.
   Extend [mux Cmd](../../plugins/mux/src/unix.rs), [tier](../../plugins/mux/src/tier.rs),
   [hc spawn](../../plugins/mux/src/hc_spawn.rs) and SpawnRecord on both hosts.
   Race two claims. Test a third slot, ninth start, UTC rollover, 19.99% versus 20%,
   flagship without a label, expired leases and a crash before the receipt.
   Accept when every unsafe start is refused and uncertainty survives restart.
8. **Enforce Hold and stop through settlement.** Extend [land.rs](../../plugins/uac/src/land.rs),
   [live.rs](../../plugins/uac/src/land/live.rs), [landing tests](../../plugins/uac/src/land/tests.rs),
   [parent send](../../plugins/post/src/client_common.rs) and [UAC rules](uac-rules.md).
   Verify a checkpoint on the feature branch, held resume, failed gate, Hold during
   checks, stop before push and persistent shutdown on an injected violation.
9. **Measure and open one lane.** Add `plugins/post/src/steering/metrics.rs` and
   `docs/design/beads-steering-pilot.md`. Record the manual and preview weeks,
   recovery drills, stop test and go/no-go verdict. Accept only with all seven
   measures or explicit unknowns. Record the one-lane comparison before expanding.
