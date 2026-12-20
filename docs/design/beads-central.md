# One Beads SQL server on triton

Status: proposed, 2026-12-20. [Decision](vega-bead:vega-w60ws.4.3) · [Epic](vega-bead:vega-w60ws.4.4).
The Slayer chose the topology. Keep [replication](beads-sync.md) running until design approval,
the Vega UAC's go and a rehearsed cutover. Orrery owns the service. Vega owns the clients.

Every provisioned clone uses the same tailnet SQL endpoint directly, one database per project.
This removes 17 local servers on ganymede, transfer jobs that can outlive a vegad upgrade,
and live Dolt files in iCloud. The December stalls [traced to TCC pressure on ganymede](vega-bead:vega-w60ws.4.1.14).
Both pushes recovered without changing titan. Clients still touch Git and local configuration.

## What works with bd 1.3.4

Checked installed build `7ef2fd05e`, `bd init --help`, `bd dolt --help` and the
[versioned guide](https://github.com/gastownhall/beads/blob/v1.3.4/docs/architecture/dolt.md).
For a new database, one provisioner runs `bd init --server --external --server-host HOST
--server-port PORT --server-user USER --database DB --prefix PREFIX` with today's stealth,
skip-hooks, skip-agents and non-interactive flags. Omit `--remote`. `--shared-server` selects
bd's local shared layout. `--server-tls` lasts only through init. Password lookup prefers
`BEADS_DOLT_PASSWORD` over a host:port credentials file.

The [epic notes](vega-bead:vega-w60ws.4.4) record the rhea trials and Orrery's reply.
In temporary Git repos against disposable loopback Dolt 2.7.2, two inits shared
a project ID and saw the same issue, but the second committed metadata changes including
`clone_id`. A third checkout with only matching server metadata and explicit endpoint
environment could read and create without init. With SELECT, INSERT, UPDATE and DELETE,
create exited 0 but staging failed (1142) and HEAD stayed put. Adding EXECUTE in a fresh
trial produced a commit and empty `dolt_status`. Stopping the test server made list exit 1
with no local PID file. These tests used passwordless accounts. Password/TLS, full grants,
concurrency, real tailnet latency, container and recovery remain unverified.

## Service and access

Orrery agrees in principle. **Slayer decision required** on how hosting every project's data
fits triton's key-poor build role. First record a new Orrery decision amending D25.
Preview each targeted Pulumi apply for Slayer approval, one stack and state at a time.
Finish with a clean untargeted preview per touched stack. Never prune all images on triton.

Propose a digest-pinned
`dolthub/dolt-sql-server:2.7.2` (verify image availability). This exceeds bd's embedded
[2.2.3](https://github.com/dolthub/dolt/blob/796d07497741/go/cmd/dolt/doltversion/version.go)
(`go version -m` reports `796d07497741`). Use Orrery's Pulumi rootless Podman Quadlet pattern,
a dedicated service OS account isolated from build users, persistent local data and
`.doltcfg` including grants and branch control. Give the service its own Tailscale sidecar
and DNS name. Set a dedicated tag and grant in Orrery's `cloud/tailscale` for approved
clients on TCP 3306 only, no published host port or remotesapi.
Use tailnet encryption and test verified SQL TLS (`BEADS_DOLT_SERVER_TLS=1`) before rollout.

Render and test one revocable SQL account per host. Trial SELECT, INSERT, UPDATE, DELETE and EXECUTE
only on assigned databases. Test denial of cross-project access, administrative procedures
and anonymous or root connections through the sidecar before accepting grants.
Orrery retains administration and all DDL. On titan 2.4.0, global CREATE also allows
creating tables in existing databases. One stray table can block pushes. Pin bd across clients.
Keep `BEADS_ACTOR` for attribution. Deliver Pulumi secrets via [Vega secrets](secrets.md)
to the child environment only. Pin host, port and user from trusted host configuration
(`BEADS_DOLT_SERVER_HOST`, `BEADS_DOLT_SERVER_PORT`, `BEADS_DOLT_SERVER_USER`), clear socket
and conflicting overrides before injecting credentials. No values in files, argv or logs.

The triton exception covers only this Dolt service under Orrery control. No Vega container,
k3s or root access. Hosting does not grant sentinels SQL access. Request an explicit
Beads-only host secret and tailnet grant for assigned projects, with no estate credentials
or volume access. Until approved, keep brief-only work and UAC notes there. Once approved,
triton uses the same client path. Supersede the [UAC proxy proposal](vega-bead:vega-w60ws.4.2.1).

## Clients and outages

- `vega bd init` verifies the registered project, database, prefix and project ID before
  attaching. Request provisioning if missing. Write only client metadata outside synced
  folders, shared by worktrees. Keep PRIME and group routing. `deregister` detaches locally.
  Retire `init --adopt` and `resume` with migration guidance. Retire manual sync hints.
- Route agents, human shells, scripts and daemon readers through the same credential lookup.
  Keep shims agent-only. Remove vegad's `bdsync` thread, transfer code, conflict notices and
  journal polling. Preserve the location registry and Git sync. Replace sync counts in
  `status`, UAC and UI with endpoint, database, identity and bounded health checks.
- Offline laptop, server or tailnet outage means no reads or writes. Fail closed with
  a connection deadline (target 3 s), no cache, queue, autostart or local fallback.
  Check uncertain writes after reconnecting before retrying. Keep relay work independent.
  Spellkave previously saw 2–6 s per command. Measure p50/p95 for ready, show and writes
  from each host and get UAC acceptance before switching.

## Recovery and cutover

Orrery takes hourly consistent volume snapshots on triton under a write fence including
config and grants. Titan cannot initiate tailnet connections (D27). Following D61, titan
pulls over LAN with a forced command on triton and runs restic locally. Keep the private key,
encrypted repository and receipts on titan (off-host only). Inventory SSH keys in Orrery's
`security/ssh-keys.json`. Ship the database inventory check, OpenObserve dashboard and
PagerDuty alerts for missing databases or missed backups together (D31). Target one hour of
maximum loss and four hours to restore. Keep 48 hourly and 30 daily copies. Rehearse
isolated restore before migration and monthly thereafter.

1. Inventory titan and every clone including unregistered, stopped and offline copies on
   ganymede, proteus, rhea and other hosts. Map common dirs, database names, prefixes,
   identities, refs and working sets. Include VEGA, SPELLKAVE, RSF_API and BRAINZ.
   Block on missing sources or ambiguous ownership. Stage the new release without activating it.
2. Freeze writers fleet-wide, drain vegad and check for surviving clients and server sessions.
   Stop local servers and fence titan writes. Save verified cold copies, client configs,
   registry and old binaries. Recheck heads. On isolated copies preserve pending changes,
   compare ancestry and reconcile every divergent tip with the project UAC. Never force
   or pick a winner by timestamp. Record every source tip and its disposition.
3. Orrery restores reconciled full histories into empty storage, strips legacy remotes,
   and verifies refs, clean working sets, IDs, issue contents, notes, edges and counters
   against the manifest. Take and restore a backup. With users still fenced, switch all
   clients, quarantine old data outside discovery and verify reads, concurrent claims,
   child creation and commits on a canary. Require zero local servers or replication jobs.
4. Before reopening, any failed check means fence triton and restore the old fleet and
   titan from the saved state. After reopening, freeze again and reconcile all new central
   changes into the rollback copies before restoring replication. Stay frozen on differences.
   Keep titan's old service fenced for 30 days, then retire its Beads routes and CREATE
   account under Orrery's amended plan after restore sign-off. Keep the backup destination.
