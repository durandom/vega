# Steering vega from Beads

## TLDR

Pin a short project update above the work list in btui or herdr-app. The Slayer marks tasks
or a reviewed set of epic children Go. Hold stops starts and landing. A running
sentinel finishes its current step, commits on its branch and waits.

The owning vegad checks every five minutes. It asks the UAC to act only when there
is work. Run vega in preview for seven days, then enable one lane with an off switch.

**Guarded implementation, 2026-12-21; live activation remains manual after the pilot.** [Pilot decision](vega-bead:vega-kpk7f.2) ·
[Research](../research/beads-factories.md#staged-proposal-for-the-slayer)

## Work in btui and herdr-app

For [Work in btui](vega-bead:vega-kpk7f.13), use the selected project on its owner host.
The [fork task](vega-bead:vega-kpk7f.10) follows the [upstream survey](../research/beads-tui.md).
In herdr-app, use the [sidebar mod](../../config/herdr-app/mods/vega-sidebar/main.js).
For vega, show **Work** in the existing Board tab. Keep the `board` ID for deep links.
Reuse `readBoard`, `boardTab` and `inCheckout`. Refresh on open, after actions and
every 15 seconds while visible. Ignore late replies for the previous project.

Pin the one open `uac-tracker` epic above the lists, even while the UAC sleeps.
[UAC claim](../../plugins/uac/src/main.rs) creates a missing tracker and refuses
duplicates. Show missing or duplicate trackers as errors and suspend dispatch.

Add `vega uac card set`. The UAC publishes on first claim and after a material change
such as a landing, failure, blocker, decision or handover. Accept JSON on stdin.
Write only **`metadata.vega_card`** with `update --set-metadata` and verify by reading
it back. Keep the tracker description, notes and [status cursor](../../plugins/uac/src/beads.rs)
intact. Neither reading nor publishing calls `vega uac status` or changes `metadata.last_status`.

| Card field | Example |
| --- | --- |
| ELI5 | Two fixes are ready. We are testing the queue before it can start anyone. |
| TLDR | Preview day four. One blocked ticket still needs a test. |
| Evidence | [Pilot scope](vega-bead:vega-kpk7f) and links to the relevant commits and checks |
| Next decision | None. The UAC will review the preview on day seven. |

Store those four fields, editor and UTC edit time in `ProjectCardV1`. Show edit age,
last successful scan and next check separately. On read failure show the error and
disable controls. Mark the last displayed card **stale** 30 seconds after the last successful Work read, on render.
A successful scan never advances the edit time.

* **Decisions** shows open `slayer-decision` items. Open [VegaInbox](../../config/herdr-app/mods/vega-inbox/main.js)
  for Answer or Dismiss.
* **Ready** shows unowned, unblocked work, including tickets awaiting Go.
* **Active** shows claims, workers and results awaiting landing.
* **Held** shows direct and inherited holds, pending checkpoints and conflicts.

Keep blocked tickets and epics accessible by ID and through dependencies. A ticket shows
priority, status, blockers, owner, branch, head, last action, gate verdict and tested SHA.
Show effective intent, its source and why the ticket cannot run. Missing facts read **unknown**.

Add read-only `steering.get` to the [vegad socket](../../plugins/post/src/api.rs) and
[API method list](../../crates/vega-api/src/lib.rs). Pass the full project ID and optional
bead ID. Return `BoardV1` or `TicketV1` JSON with revision, mode and reasons.
Use [vega api call](../../vega/src/api.rs) on the owner in both clients. The sidebar
uses `inCheckout`. In btui, use the local socket and disable controls on other hosts.
Reads never acknowledge mail or wake a model.

## Go, Hold and Clear

Only the Slayer steers through Work in btui or herdr-app. The owner trusts
requests on its socket, as for the inbox Answer button. The socket cannot
prove who confirmed. Both clients rely on agents following [PRIME](../../.beads/PRIME.md#rules).

> Agents never add, change or remove `steer:*` labels or call `steering.apply`.
> Ask the Slayer to use Work in btui or herdr-app.

Offer all three controls on tasks and epics. Exclude trackers and decisions.
`steering.preview` shows the label diff, affected children, exclusions, blockers and
running workers. On separate confirmation `steering.apply` rechecks the revision and child
set. If either changed, show a fresh preview. Replace only the target's `steer:*` labels.

| Action | Effect |
| --- | --- |
| Go | Set `steer:go`. Allow selection once ready. No approval of prompts, spending exceptions or merges. |
| Hold | Set `steer:hold`. Cancel pending starts. Veto new work, resumes and landing. Keep the claim. |
| Clear | Remove steering labels on the target. Leave it for manual triage. Never start or resume it automatically. |

Epic Go records the direct child IDs shown at confirmation, including blocked tasks.
Exclude closed children, nested epics, trackers and decisions. Never spawn the epic.
Later children need their own Go. Reopened tasks need fresh Go. Epic Hold covers the
whole subtree, including later additions. Any Hold wins. Clearing a child opts it out
of the current batch. Clearing an epic retires its batch or Hold and preserves direct
child actions. Preview any child Go that would become effective again.

## One owner and one state file

Set the owner by [project ID](project-identity.md) in `$XDG_CONFIG_HOME/vega/steering.toml`.
Vega runs on ganymede. Only that vegad dispatches. If the owner is missing or differs
from the [live UAC claim and checkout](../../crates/vega-herdr/src/state.rs), automation is off.
For relocation switch off, move the closed state file, change the owner and switch on by hand.

Configure the owner explicitly before using Work. Mode defaults to `off`:

```toml
[projects."github.com/durandom/vega"]
owner = "ganymede"
mode = "off"
```

The dispatcher accepts `off`, `preview` and `live`. Preview records evidence;
live also requests UAC review. To begin measuring, set `mode = "preview"` on the owner.
After seven preview days and a successful stop drill, the UAC enables live by hand.
Missing owner configuration disables manual controls too. Reads can still show
the board. The local UAC claim/checkout and registered Beads binary are checked on
each read/write; the owner is rechecked before a label write and after a preview
scan's Beads read. Scans release the journal file lock during the time-bounded
Beads read, reacquire it and reject the snapshot if a steering event changed in
between. Journal reconciliation and admission then serialize under the lock.
Manual preview/confirmation still hold the lock during their own Beads operations;
a concurrent read may return `steering operation already running; retry`.
No state or Beads access falls back to another clone.

A preview is a durable event with outcome `preview`. Confirm sends its ID; changed
revision or membership saves a new preview, without writing labels, and needs
another confirmation. Pending commits before the write; verification records
applied, pending or conflict. Recheck uses that same ID. A new explicit confirmation
on the target may resolve an uncertain/conflicting write; a verified receipt then
supersedes older uncertainty on that target. The last Hold persists until then.
Unexpected steering-label edits are saved as `unknown`-actor conflict observations
in the same journal. Restoring the previous labels does not silently clear that
conflict or a Hold that was observed. Work reports `steering_blocked` and unresolved
action IDs for the project until a new explicit confirmation verifies the target.
These are local journal changes only; a read never changes Beads labels.


**Pilot lifecycle limit (UAC accepted):** a scan retires a Go grant when it observes
the member closed or its `closed_at` changed. Retirement persists across restart
and reopening. Closing and reopening entirely between scans can escape detection
if `closed_at` returns to the same value. No Dolt history or extra lifecycle marker
is read in this pilot. A fresh direct Go on the child is the remedy when it matters.


Read and write Beads only in the owner's clone. With [replication](beads-sync.md),
use the [registered binary](../../crates/vega-bd-sync/src/bd.rs) and check
[sync health](../../crates/vega-bd-sync/src/store.rs). A claim on another copy cannot
authorize a start. After [central SQL cutover](beads-central.md#staged-client), the same
[command helper](../../crates/vega-herdr/src/service_config.rs) routes through
[client::run](../../plugins/bd/src/client.rs). On errors stop and show the reason.
Never fall back to another clone.

The owner's vegad keeps `SteerEvent` and preview evidence in
`$XDG_STATE_HOME/vega/steering.sqlite`. The implemented `preview_signal` table
uniquely records project/event IDs across restarts; `preview_scan` appends the
scan time, revision, triggers, qualification reasons and would-wake result,
including failed reads. Review hints wait durably in `vega/steering-signals`
beside the database until a scan is recorded. Reads reconcile only the local
journal. Live adds request, dispatch, UTC-day counter, consumed event and stop/reset
audit tables in the same file:

* `SteerEvent` records action ID, UTC time, project, bead, Slayer via Work, old and new
  labels, revision, child IDs and outcome. Record pending before writing labels and
  verify before marking applied. On timeout reconcile by ID. A `steer:*` label without
  a matching event is a conflict. So are both labels, unknown labels in that namespace
  and missing expected labels. Show conflicts and block dispatch and landing on pending
  or conflicting writes. Keep the last Hold until resolved.
* `Request` stores sequence, revision, candidates, reasons, timestamps and ack. Allow one pending
  request per project. Increase the sequence for each new request across restarts.
* `Dispatch` stores ID, project, bead, start time, phase, pane, branch and result.
  Allow at most one unsettled dispatch per bead. Reserve a concurrent slot and
  UTC-day start atomically with the ack. A launch on a later UTC day consumes a
  start on that day too. Reservations and uncertain launches keep their counts.

## When vegad acts

Start a worker in [Jobs::spawn](../../plugins/post/src/unix.rs) outside the relay loop.
Stagger five-minute checks by a stable hash of project ID modulo 300 seconds.
Coalesce missed ticks into one scan; do not replay every missed interval. No quiet
hours. Recheck blocked Go tickets on every scan. The worker runs once per second
outside the relay loop, reading Beads only for a due tick or queued explicit event.
Intake callbacks read existing local claim/parent files on the relay thread to
resolve project and lineage; durable queue writes and Git/Beads scans run on the
worker. A slow read coalesces events on the next pass. A failed journal or queue
operation leaves its hints pending, logs once per changed error and waits five
minutes before retry; other projects continue. Channel hints whose queue writes
fail stay in an in-memory retry buffer until persistence succeeds; a daemon crash
before that first successful write can lose them. Invalid hints are logged and
rejected individually. A failed Beads read instead records an error scan and
acknowledges its hints in preview; live retains them and backs off five minutes.

Work exposes `next_check` (the nominal scheduled tick; a failure backoff can delay
the scan), the latest scan and the last successful dispatcher check, separately
from card edit time and the Work view's own last read. A successful dispatcher check older than ten
minutes is marked stale; before the first success its timestamp is unknown.

Select open, unassigned [ready work](../research/beads-factories.md#beads-supplies-the-queue)
with effective Go. The implemented pure selector skips epics, trackers, decisions,
holds, conflicts, unresolved blockers, owned work, and unknown priority or creation
time. Sort by priority, oldest UTC creation time first, then ID. Work and preview
use the same selector and per-ticket reasons, excluding unsettled dispatches.
Preview's provisional `would_start` applies current slots, UTC-day counts, fresh
Codex headroom and default bead tiers. Unknown capacity leaves it empty/unknown.
This evidence never reserves a slot or authorizes a launch.

Review these explicit events immediately, without waiting for the next tick.
Deduplicate by event ID across restart. In preview this records evidence only;
existing mail already wakes the UAC and gets no second wake.

* An open `slayer-decision` answered successfully via [UAC answer](../../plugins/uac/src/main.rs)
  or [verified Uber answer](../../plugins/post/src/uber.rs). The local answer queues
  a hint; remote answers piggyback a typed but unauthenticated review hint on
  their existing mail. Any sender can supply that header: it proves neither a
  Slayer answer nor permission to act. Live rereads comments in the owner checkout:
  the current last comment must be a nonempty Slayer answer on an open decision.
  The canonical event ID comes from that fact, not the sender's hint ID.
* Red CI on main. A silent `steering:<project>` [Watch](../../crates/vega-ci-watch/src/store.rs)
  follows head/verdict changes from [poll::Outcome](../../crates/vega-ci-watch/src/poll.rs)
  through [ci::Event](../../plugins/post/src/ci.rs). It sends no agent mail and remains
  watched beyond the ordinary idle cutoff while preview or live is enabled. Head and
  transition time identify an event; cached red state is recovered after restart.
* A validated sentinel done report, with any outcome, or explicit blocked status
  from the local waiting ledger or fresh registry lineage. Ordinary child mail is
  not a dispatcher event. Keep [one wake per report](vegad.md#supervision-from-orca-orchestration).

* A successful Work action queues an immediate review hint. Live revalidates the
  latest applied Slayer-via-Work event and current labels. A Hold can therefore
  request a UAC checkpoint even when the ready queue becomes empty.

Live also revalidates red main against fresh cached CI, and done/blocked events
against the done ledger, parent records and fresh native or registry state.
Canonical event IDs deduplicate repeated hints across restart.

**Preview** records what qualifies and why, plus whether an immediate review event
or a nonempty qualified queue would request review. `would_start` is provisional
under current admission evidence and default tiers; fresh launch guards still apply. Failed reads record an
error and unknown queue evidence. Preview sends no mail, changes no beads, claims
nothing and starts nobody. Existing mail and explicit Slayer actions continue.
Real Holds still apply.

**Live** saves a request before mailing the current UAC its sequence/revision.
Coalesce candidate, authoritative event and admission changes on that sequence.
`vega uac dispatch` reads it; `vega uac dispatch ack SEQUENCE REVISION --action start
--bead ID --tier T` reserves an ID, or `--action refuse --reason TEXT` records refusal.
The current owner UAC must acknowledge explicitly. Exact replay returns the same
receipt; stale or different acks fail. Inbox reads do not count. After refusal,
unchanged work and admission evidence stay quiet until a fresh fact arrives.
Withdraw empty requests without another wake. Missing ack becomes visible after
ten minutes, including when a later Beads read fails.

Mail has a stable project/sequence/revision ID. Confirmed broker rejection or a
known closed destination may retry after 5, 10 and 20 minutes. Accepted, queued,
timeout and uncertain delivery never trigger an extra dispatcher send. Existing
decision/done/blocked wakes expose the pending request without a second wake.
A crash before delivery evidence is saved leaves `attempting` and requires review.

**Ack never claims or spawns.** The UAC rereads the ticket, claims it with `bd update
ID --claim`, and launches through `vega mux spawn ... --bead ID --dispatch ID`.
It renews the lease with `bd heartbeat ID` and writes notes for workers without bd.
Mux checks owner, mode, effective Go/Hold, blockers, UAC claim, tier, limits and fresh
capacity immediately before launch. It persists a launch nonce first, then carries
the dispatch ID in the brief, native labels and
[SpawnRecord](../../crates/vega-herdr/src/state.rs). Automatic launches require a
tracked parent, a supported harness, headless mode and pinned model; trailing
harness arguments are refused.

A receipt needs the launch nonce and a native live pane with matching name,
dispatch and bead labels. Missing/failed receipts retain the slot: inspect pane,
mail and branch; never infer a replacement from a timeout. Dispatch terminal reopen
is refused pending UAC reconciliation. Kept-brief delivery rechecks Hold, while
in-place harness recovery also consumes another daily start, checks fresh admission
and retains an uncertain recovery slot if input confirmation is lost. A closed
bead with recorded landing result settles the dispatch after the landing guards.

* Cap automatic work at **two concurrent sentinels per project** and **eight starts per UTC day**.
* Require `tier:flagship` for flagship in [tier::Policy](../../plugins/mux/src/tier.rs).
* Before launch require fresh [Codex headroom](../../crates/vega-herdr/src/capacity.rs)
  of **at least 20%**. Compare unrounded `Headroom.left`. Unknown capacity blocks launch.

Hold takes effect immediately. The UAC asks the sentinel to finish the current step,
commit on its feature branch, report the SHA and wait. Show checkpoint pending until
confirmed. Retain the claim and [park the pane](uac-role.md#keep-the-state-in-beads).
Recheck Hold before launch, resume, merge and each push attempt, including retries in
[push_using](../../plugins/uac/src/land.rs). Keep the [current-head gate](uac-rules.md#landing).
Record merge evidence before closing and settle the ledger after the closed-bead
receipt. A verified duplicate pane, changed receipt identity, accounting invariant
violation or Hold arriving during launch persists a stop latch, writes mode off
and queues a UAC review notice. Ordinary denied attempts do not turn off automation.
Claims and uncertain slots remain. `vega uac dispatch stop "reason"` uses the same
path. Only the current UAC can `dispatch reset "review evidence"`, with mode already
off; the reset is audited and neither enables live nor frees retained slots.

## Vega pilot

Set `mode` in `steering.toml` to `off` by default. Run seven days in `preview`. Review
the log and test the off switch. With no violations enable `live` by hand with one lane.
Check mode before every start. Both manual stop and the kill switch persist `off` across
restart and leave Holds in force. Report unknown when measurements are unavailable.

| Measure | Calculation |
| --- | --- |
| Eligible to ack | Median and p95 from first eligible scan to UAC ack. Preview has no real ack. |
| Duplicate starts | Count extra workers for the same assignment across restarts. |
| Empty wakes | Count dispatcher wakes with no actionable work or review event on reread. |
| Cost per landed change | Divide UAC and worker spend by distinct landed main SHAs. Report unknown for missing usage, pricing or landings. |

## Implementation tasks in order

1. **Publish the card and read-only Work view.** Extend [beads.rs](../../plugins/uac/src/beads.rs),
   [UAC main](../../plugins/uac/src/main.rs), the sidebar, API files above and new
   `plugins/post/src/steering.rs`. Verify `card set`, stale display, inbox links and two
   reads with unchanged `last_status` in [mod tests](../../scripts/herdr-app-mods.test.mjs) and Rust.
2. **Steer from Work.** Add `plugins/post/src/steering/store.rs`, update [post dependencies](../../plugins/post/Cargo.toml),
   sidebar controls and PRIME. Test separate confirmation, late children, Hold precedence, Clear,
   conflicting edits and restart with an unfinished write.
3. **Run preview in vegad.** Wire Jobs and the three event producers above to
   `plugins/post/src/steering/dispatch.rs`. Prove staggered ticks, immediate events,
   identical selection in Work and zero dispatcher side effects beyond recording.
4. **Enable guarded live dispatch.** Extend dispatch, UAC main, mux spawn, tier,
   SpawnRecord, [landing checks](../../plugins/uac/src/land/live.rs) and land.rs.
   Test ack replay, limits, missing receipts, Hold during checks and shutdown on violation.
5. **Measure and open one lane.** Add `plugins/post/src/steering/metrics.rs` and report
   the four measures in `docs/design/beads-steering-pilot.md`. Record seven preview days,
   a successful stop drill and the one-lane result.
