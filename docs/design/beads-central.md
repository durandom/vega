# One Beads SQL server on triton

Status: design approved, 2026-12-20. The [Slayer chose tailnet transport and isolated build users](vega-bead:vega-w60ws.4.4.11). [Decision](vega-bead:vega-w60ws.4.3) · [Epic](vega-bead:vega-w60ws.4.4).
The [Vega UAC recorded the Slayer's approval](vega-bead:vega-w60ws.4.4.1) including
Orrery's five amendments (Vega Post messages 1961 and 1963 on rhea).
Keep [replication](beads-sync.md) running until the Vega UAC's go and a rehearsed cutover.
Activation also requires [moving all triton sentinels off the admin account](triton-builder.md).
Orrery owns the service. Vega owns the clients.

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
`clone_id`. Attach subsequent checkouts with matching metadata and explicit endpoint
environment. Stopping the test server made list exit 1 with no local PID file.

### Direct access probe

Run `cargo test -p vega-bd-sync --test external external_server -- --ignored --nocapture` on Linux with
bd 1.3.4, Dolt 2.7.2, Python 3.9+ and OpenSSL 3. The [probe](../../crates/vega-bd-sync/tests/external.py)
uses temporary Git repos and loopback servers. The normal check skips this installed-tool test.
Verified on rhea with separate passworded users and a temporary private CA:

- Init and list rejected wrong passwords, an unknown CA, a mismatched IP in the certificate,
  expiry and plaintext servers. The server also rejected a plaintext client. An unavailable
  port and mismatched project ID failed without starting a local server.
- After privileged provisioning, SELECT, INSERT, UPDATE, DELETE and EXECUTE on the assigned
  database sufficed for ready, show, create, claim and append. Cross-database reads and
  CREATE TABLE failed. Removing any one DML grant broke create. **Without EXECUTE, create
  exited 0** with a post-transaction warning. The issue was visible but absent from HEAD.
  Verify a committed canary write and clean `dolt_status` before admitting each account.
- In paired writes one claim won and both appended notes survived. Concurrent child creation
  produced either distinct IDs or an explicit duplicate error for one writer. Inspect the
  committed children before retrying. The probe checks titles, parent edges and working sets.

These are sampled races on loopback. The [canary notes](vega-bead:vega-w60ws.4.4.9)
track separate measurements against Orrery's isolated database, including client latency,
concurrent commits and outage checks. Fleet access, alerting and recovery need separate sign-off.

## Service and access

Orrery [confirmed agreement](vega-bead:vega-w60ws.4.4) on the amended design
(Vega Post 1964 on rhea). Hosting every project's data on a key-poor build machine
requires isolating the service from its build users. First record a new Orrery decision amending D25.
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

**Tailnet only.** The [transport decision](vega-bead:vega-w60ws.4.4.11) relies on Tailscale
for encryption. Set `tls = false` only for `beads-sql.tailc66a3b.ts.net:3306`.
The plugin checks this exact name and port and sets `BEADS_DOLT_SERVER_TLS=0` for
attachment, health checks and project commands. It does not verify the network route.
Check each client's DNS and tailnet route. Orrery must verify LAN isolation and denied
hosts before rollout. Other endpoints require `tls = true` and use the system trust
store. Missing `tls` fails configuration. A TLS failure never selects another mode.

Orrery plans **no CPU reservation** at today's [measured runner limit](#rhea-canary).
Keep `CPUWeight=500`, `MemoryMin=4G`, `MemoryHigh=8G` and `OOMScoreAdjust=-500` as
proposed service settings. Orrery checks effective limits on the server process
and its [parent cgroups](https://www.freedesktop.org/software/systemd/man/latest/systemd.resource-control.html).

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
  Keep shims agent-only. In central mode vegad skips replication, conflict notices and
  journal polling. Git sync keeps the location registry. UAC status and the overview use
  the bounded SQL health report. Retain the replication code through migration.
- Offline laptop, server or tailnet outage means no reads or writes. Fail closed with
  a connection deadline (target 3 s), no cache, queue, autostart or local fallback.
  Check uncertain writes after reconnecting before retrying. Keep relay work independent.
  Spellkave previously saw 2–6 s per command. Measure p50/p95 for ready, show and writes
  from each host both idle and during a representative triton CI job. Record load and
  get UAC acceptance of the loaded p95 before switching.

### Staged client

**Off until coordinated cutover.** Absence of `$XDG_CONFIG_HOME/vega/bd-central.toml`
(default `~/.config/vega/bd-central.toml`) keeps replication. Its presence selects central
access for the whole host, even if unreadable or malformed. Example layout for the UAC:

```toml
host = "beads-sql.tailc66a3b.ts.net"
port = 3306
user = "client"
tls = false
bd = "/opt/bin/bd"

[projects."example.org/team/project"]
database = "PROJECT"
prefix = "project"
project_id = "identity-from-inventory"
```

Use the original bd binary. The agent shim, Vega callers
and `vega bd run -- -C <checkout> ready --json` share one route. Require a registration
matching the Git common directory or a unique registered coordination project.
Client metadata lives under `$XDG_STATE_HOME/vega/bd/clients/v2`. The plugin checks
the metadata and the explicit host grant for `beads-sql-<short-hostname>`, then supplies
the credential to bd. Missing attachment, invalid TLS settings or denied access stop
the call. See [shim exceptions](agent-tooling-principles.md#p2-extend-known-clis-do-not-replace-them).

For each registered clone, `vega bd init` uses the Git common directory to share one
client across worktrees. It rejects a remaining replication registration. Only publish
the new registration after a [read-only identity query](../../crates/vega-bd-sync/src/central-identity.sql)
matches all three assigned values. Repeat the query on every init. The direct access
probe verifies that fresh, repeated and mismatched checks leave HEAD and the working
set unchanged. Checkout PRIME files stay in place. `deregister` removes the host
registration and client metadata without SQL. During migration, save the old registry
and deregister each replicated location under the write fence before attaching.

`vega bd status` checks up to four clones at a time with a shared five-second budget
and a three-second cap per bd probe. The [schema 2 report](../../plugins/bd/README.md#central-sql-after-cutover)
distinguishes confirmed reads from unavailable or unchecked registrations. Replication
keeps schema 1 until the host opts in.

Drain vegad before switching. On startup and self-exec the central file suppresses
the replication scheduler and vegad drops unsent replication mail. A running scheduler
stops on its next tick if the file appears. For rollback restore the saved registrations
and restart vegad under the write fence. A direct registration has no replication remote
and cannot start a transfer. See [daemon reads](vegad.md#beads-sync).

The [client fixture](../../plugins/bd/tests/fixtures/central-client.sh) checks that the
child receives both explicit TLS settings at the tailnet endpoint and 3 s pool read/write
timeouts. The [direct probe](#direct-access-probe) tests certificate rejection with real bd.
Pool timeout enforcement remains unverified.
The plugin caps ordinary project commands at 30 s. For vegad's background reads it
budgets 3 s including setup before the daemon's outer 5 s deadline.
It writes two unlabeled counters to `$XDG_STATE_HOME/vega/bd/client.prom`
(default state root `~/.local/state`). `vega_bd_client_attempts_total` counts launched
project commands. `vega_bd_client_connection_failures_total` counts timeouts and
failures with recognized connection, authentication or TLS diagnostics. These are
command-level estimates. A long command can time out after connecting, and bd can
change its diagnostics. Check the ratio against server telemetry during the canary.

### Rhea canary

On 2026-12-21 the staged client attached a disposable checkout to Orrery's isolated
Dolt 2.7.2 database. The [canary notes](vega-bead:vega-w60ws.4.4.9) record exact UTC
intervals and checks. Each window interleaved 40 calls per operation. Times include
Vega, credential lookup and bd 1.3.4. Each append was verified at HEAD.

| Wall ms, p50 / p95 | Ready | Show | Append note |
| --- | ---: | ---: | ---: |
| Low load during Vega CI | 145.3 / 177.4 | 146.1 / 175.4 | 186.6 / 235.4 |
| Six windows pooled during the Spellkave trial | 126.8 / 175.3 | 145.6 / 175.3 | 186.0 / 214.8 |

Orrery observed at most two runner pods on triton during four parallel reruns.
One-minute load rose from 1.1 to 7.23 at 17:40:48 UTC on 32 threads. The nearest
sample ended at 17:40:47.431 UTC. The UAC judged p95 flat at the current CI ceiling
(Post 2013 on rhea, Orrery D63). Revisit CPU reservation if the runner cap rises
or p95 exceeds twice the idle baseline. This small database does not establish
fleet capacity. Other clients, alert drills and recovery remain separate checks.

## Backup and restore

Orrery reports XFS on thick LVM with 34 GiB unallocated. A classic LVM snapshot consumes
that space as blocks change. Prefer per-database [Dolt backup](https://www.dolthub.com/docs/sql-reference/version-control/dolt-sql-procedures/#dolt_backup)
to a private local directory on a separate LV sized after inventory. On disposable Dolt
2.7.2 on rhea, two `CALL DOLT_BACKUP('sync','local')` calls to a configured `file://`
backup followed by restore into another database preserved both test rows and commit hashes.
Separate calls alone give no common recovery point or server configuration.

1. Hourly, pre-sync each database into an unpublished generation while online. Confirm
   space for staging and the last good copy. Never modify a generation titan is reading.
2. Block new writer connections and admin changes, drain existing sessions and require
   clean working sets. Repeat sync under the fence, checking every procedure status and
   capturing the inventory, refs, config, grants and branch control together.
3. Bound the entire fence including drain to **10 seconds** with an independent watchdog.
   On timeout or error reopen access, invalidate the generation, alert and wait for any
   server-side work to finish before retrying. On success release the fence, verify staged
   refs against the manifest and atomically publish the generation for transfer.

Titan cannot initiate tailnet connections (D27). Following D61, titan
pulls over LAN with a forced command on triton and runs restic locally. Keep the private key,
encrypted repository and receipts on titan (off-host only). Inventory SSH keys in Orrery's
`security/ssh-keys.json`. From day one, show SQL health, client connection failures per
attempt, inventory and backup age in OpenObserve. Page via PagerDuty for server down,
elevated client failure rate, missing databases or missed backups (D31). Test all four
before cutover. Target one hour of maximum loss and four hours to restore. Keep 48 hourly
and 30 daily copies.

Keep titan's Dolt container definition as a documented cold standby, disabled and fenced.
Before migration and monthly thereafter, restore a restic copy there into isolated storage
using the compatible pinned server image. Verify refs, grants, branch controls and bd reads
without exposing production routes. Record recovery time and stop the drill instance.

## Cutover and rollback

Use the [cutover runbook and disposable rehearsal](beads-cutover.md) to verify each handoff.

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
   After 30 days and restore sign-off retire only titan's legacy Beads routes and CREATE
   account. Retain the cold standby definition, restore runbook and backup destination.
