# Central Beads cutover and recovery drill

Status: disposable rehearsal, 2026-12-20. [Design](beads-central.md) ·
[Rehearsal](vega-bead:vega-w60ws.4.4.8) · [Canary](vega-bead:vega-w60ws.4.4.9).
Leave replication running until the Vega UAC authorizes a coordinated change.
Orrery alone operates the service, storage, network and standby. The steps below
are a checklist for those owners. The scripts cannot perform a fleet cutover.

## Run locally

```sh
python3 scripts/beads_manifest.test.py
cargo test -p vega-bd-sync --test external cutover_rehearsal -- --ignored --nocapture
```

The first command also runs in `mise run check`. The second requires Unix, Python
3.9+ and Dolt 2.7.2. It runs [beads_rehearsal.py](../../scripts/beads_rehearsal.py)
in a temporary home. It accepts no paths and uses only new repositories and
`file://` backups. It starts no SQL server. Allow several minutes on a busy
host. A nonzero exit blocks acceptance.

On rhea, two synthetic databases each had a remote and a divergent clone with
staged and unstaged work. Dolt preserved both histories, a branch and a tag.
The drill rejected a missing clone, a tip outside restored main, an incomplete
generation and a stale hourly restore. It restored the original dirty copies
and then recovered all four locations including writes made between backup
passes and after publication.

These are real Dolt commits, backup procedures and restores. The tables model
issues, notes, edges and counters. The test models sessions, transfer drain and
writer admission in Python, uses synthetic service files and substitutes a local
copy for restic transport. Its watchdog reopens the simulated gate on timeout.
It cannot verify fleet completeness, actual grants, server isolation, bd
compatibility, alert delivery, the production fence or recovery time. Require
Orrery's canary results and the UAC's sign-off before scheduling migration.

## Freeze and reconcile

1. **Inventory first.** Each UAC lists every host, checkout and Git common
   directory, including linked worktrees, stopped, offline and unregistered
   stores. Compare host searches with registrations, group manifests and
   titan's databases. Count linked worktrees once per common directory.
   Include VEGA, SPELLKAVE, RSF_API and BRAINZ. Record owner, project ID,
   prefix, database, version and replication state. Block on any missing host,
   unexpected database, identity mismatch or ambiguous assignment.
2. **Freeze.** Record a generation ID and stop new work, automation and admin
   changes. Quiesce vegad on every host and drain transfers. Check child
   processes, listeners and SQL sessions independently. Orrery fences titan.
   Require zero writers, sessions and transfers before stopping local servers.
   An unreachable client or a changed tip restarts inventory. Keep the freeze
   across backup attempts and approval waits.
3. **Save originals.** Preserve read-only cold copies of all stores including
   pending changes, registry and sync state, host configuration and binaries.
   Keep sensitive recovery material in Orrery's controlled storage. Record
   checksums and verify independent copies before working on duplicates. Record
   every branch and tag, main tip, HEAD, STAGED and WORKING database roots.
   Resolve in-progress merges, other dirty branches or colliding secondary
   refs separately with the owner before proceeding.
4. **Reconcile on scratch copies.** Commit a changed staged root first, then
   a changed working root including untracked tables. Match each new HEAD
   root to the frozen root and record its tip. Compare ancestry. Fast-forward
   descendants and retain both parents for divergence. Stop on conflicts or
   constraint violations for explicit project UAC review. Never force a tip
   or choose by timestamp. Keep the cleaned preservation copies for rollback.
   Review the resulting rows against every input, including deletions,
   concurrent notes, parent edges and next-ID counters. Record all decisions.
5. **Validate.** Orrery imports full histories into empty isolated storage
   without legacy remotes. Compare identity, schema, refs, ancestry, roots
   and reviewed row digests. Require clean working sets. Restore a verified
   backup before switching. Under the freeze, quarantine old stores, change
   registrations and restart vegad. Check client identity, group routing,
   zero local servers or transfers, read visibility and committed canary writes
   in a separate test database. Record the opening tip and time for each
   database. Reopen only on joint approval and keep the old endpoint fenced.

## Consistent backup and isolated restore

- Check free space and preserve the last good generation. Pre-sync each
  database to a new unpublished generation. Check both process exit and the
  single zero procedure status. Never reuse failed staging.
- Start the independent **10 s** watchdog before blocking new writers and
  admin changes. Drain sessions, require clean stores, repeat sync for every
  database and capture exact refs, roots, inventory and service controls.
  Release only this backup's fence. On error or timeout invalidate staging,
  alert and wait for server-side work to finish before retrying. A late
  success cannot rescue the generation.
- Verify staging against the captured plan outside the fence. Publish by
  atomic rename on one filesystem only after all checks pass. Titan pulls
  the immutable generation over LAN and records its encrypted restic snapshot
  ID. Keep the independent plan and transport receipt off the source host.
- Restore that exact snapshot to a fresh `standby/<generation>/` on titan
  with sibling `data/<database>/` trees and `.doltcfg/`. Keep legacy data
  separate. Use the pinned image without production routes or listeners.
  Verify configuration, grants and branch control, compare the manifest,
  and test authorized and denied bd reads in isolation. Record elapsed
  recovery time and generation age against the [targets](beads-central.md#backup-and-restore).
  Stop the drill instance and retain the evidence.

## Offline manifest check

`python3 scripts/beads_manifest.py PLAN.json RECEIPT.json` reads two files.
Exit 0 means the supplied evidence agrees. Missing or inconsistent evidence
exits 1 and wrong argument count exits 2. The checker cannot discover an
omission from both files or authenticate them. Keep the reviewed plan independent
of the restore, and collect the receipt from the isolated copies. Use the
[portable test](../../scripts/beads_manifest.test.py) for a complete example.

- Both files have `generation`, `controls` (SHA-256 digests of `config`, `grants`,
  `branch_control`) and `databases` keyed by database name. Use only digests
  of controlled artifacts. Never include credentials or raw configuration.
- Each plan database has `sources` keyed by stable location ID and a reviewed
  `target`. A source records `host`, `location` (absolute Git common directory
  or remote database identifier), `identity` (`project`, `project_id`, `prefix`),
  `refs` (`heads/main`, other `heads/…` and `tags/…`), `root`, `staged`, `working`.
  Use Dolt hashes for tips and roots. The target records `identity`, `refs`,
  `root` and `content` with SHA-256 digests for `issues`, `notes`, `edges` and
  `counters`. Agree on columns and value encoding before export. Sort rows
  by primary key and hash compact, key-sorted JSON arrays as in the drill.
- The receipt records `writers_blocked`, `sessions_drained`, `transfers_drained`,
  `timed_out` and integer `fence_ms` rounded up. Each database supplies the
  measured `target`, boolean `clean`, integer `pre_sync` and `resync` statuses,
  `history` mapping each main ancestor including HEAD to its direct parent
  hashes (empty array for a root), and `sources` with each measured cold
  `copy` plus `staged` and `working` preservation records (`tip` and `root`).
  Unchanged roots reuse the previous tip. A detached commit does not count.

## Rollback

**Before reopening**, fence the central endpoint. Verify no production writes
were accepted. Restore titan and every original clone from the cold copies,
including staged and working roots, old binaries, registry and configuration.
Verify all snapshots against inventory before restarting replication.

**After reopening or if uncertain**, freeze and drain again. Capture all current
central tips and dirty state, including writes since the latest backup.
Reconcile them into isolated copies of the saved histories. Fast-forward only
when ancestry proves it safe. Otherwise repeat owner review. Verify every
restored target and all accepted writes before restoring titan, the clones and
their old client settings. Keep central access fenced. Stay frozen on any gap.
