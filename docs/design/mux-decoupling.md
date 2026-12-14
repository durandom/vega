# Decoupling vega from the terminal multiplexer

The Slayer approved the hc interface on 2026-12-09 ([vega-105f.2](vega-bead:vega-105f.2)).
The Slayer approved the per-machine design below on 2026-12-14
([vega-105f.18](vega-bead:vega-105f.18)). See also [hc migration](hc-migration.md).

## Goal

Each machine runs one vegad and uses one mux. AI agent machines use hc. Every other
machine uses Rex, starting with the Linux servers callisto and triton. Neither server is
in herdr. A UI talks only to vegad. The same terminal can appear in several UIs.

The hc adapter, typed inventory and cleanup inventory already exist. Rex support and its
local metadata store are implementation work for [vega-105f.19](vega-bead:vega-105f.19).
The UI-facing API belongs to [vega-105f.16](vega-bead:vega-105f.16).

## Terms

| vega term | hc | Rex |
|---|---|---|
| terminal | terminal (`t7`) | block (`block:<uuid>`) |
| machine | registry host served by hc | registry host served by its local Rex server |
| backend | `hc` | `rex` |
| agent | a terminal running a known harness | the same |
| metadata | labels (`k=v`) | host-local vega store |
| mux viewer | herdr-app can display hc terminals | a Rex client can display blocks independently of vega |
| placement (UI) | herdr-app space / tab (labels `herdr.space`, `herdr.tab`) | session / window / split / detached |

## The interface

One trait in `crates/vega-herdr/src/mux/` (`mod.rs` types and trait, `hc.rs` implementation). All types are
vega's own; no backend JSON crosses it.

```rust
pub struct TerminalId { pub backend: Backend, pub machine: Option<String>, pub id: String }

pub struct Terminal {
    pub id: TerminalId,
    pub name: String,                 // "" if unnamed
    pub state: State,                 // Live | Finished { exit_code: Option<i32> }
    pub agent: Option<Agent>,         // None: a plain program
    pub argv: Vec<String>,
    pub cwd: String,                  // current (foreground) folder, else launch folder
    pub launch_cwd: String,
    pub pids: Vec<u32>,               // root and foreground pid: identity proof
    pub parent: Option<TerminalId>,   // native link if the backend has one
    pub meta: BTreeMap<String, String>,   // vega.* keys; UI keys (herdr.space, herdr.tab) pass through
}
pub struct Agent { pub kind: String, pub status: Status, pub turn: u64 }  // kind: claude | codex | pi | ...
pub enum Status { Idle, Working, Done, Blocked, Error, Unknown }

pub trait Mux {
    fn backend(&self) -> Backend;
    fn caps(&self) -> Caps;

    fn own(&self) -> Result<Option<TerminalId>, Failure>;        // ancestry-verified on the owner
    fn machines(&self) -> Result<Vec<Machine>, Failure>;
    fn list(&self) -> Result<Vec<Terminal>, Failure>;            // inventory in backend scope
    fn list_for_cleanup(&self) -> Result<Vec<Terminal>, Failure>; // complete or error
    fn get_within(&self, id: &TerminalId, timeout: Duration) -> Result<Terminal, Failure>;
    fn get(&self, id: &TerminalId) -> Result<Terminal, Failure>;
    fn resolve(&self, name_or_id: &str, machine: Option<&str>) -> Result<Terminal, Failure>;

    fn spawn(&self, spec: &Spawn) -> Result<Terminal, Failure>;  // argv, env, cwd, name, machine, meta,
                                                                 // parent, outlive_parent, wait
    fn send(&self, id: &TerminalId, text: &str, guard: Guard) -> Result<Sent, Failure>;  // paste + Enter
    fn keys(&self, id: &TerminalId, keys: &[&str]) -> Result<(), Failure>;
    fn read(&self, id: &TerminalId, lines: Lines) -> Result<String, Failure>;            // Visible | Last(n)
    fn wait(&self, id: &TerminalId, until: Until, timeout: Duration) -> Result<Terminal, Failure>;
    fn kill(&self, id: &TerminalId) -> Result<(), Failure>;      // end the program
    fn remove(&self, id: &TerminalId) -> Result<(), Failure>;    // forget a finished terminal
    fn set_meta(&self, id: &TerminalId, changes: &[(&str, Option<&str>)]) -> Result<(), Failure>;

    fn events(&self) -> Result<Box<dyn Events>, Failure>;        // blocking stream, see Events
    fn exec(&self, machine: Option<&str>, cmd: &Exec) -> Result<ExecOutput, Failure>;  // argv, stdin, timeout
}
```

The typed contract also retains the details existing callers need: `Terminal.title`, optional launch
`pid`, optional `foreground: Program { name, pid, argv }`, `launch_shell()` (launch and foreground PID
identity), and `first_message_sent: Option<bool>` (unknown when a backend cannot report delivery).
`Spawn.keep` requests recovery to a shell when the program is lost. `Events::next(timeout)` blocks for
at most that duration and returns `Result<Option<Event>, Failure>`; `None` means the deadline elapsed,
while stream closure is a failure. `Created`, `Changed`, and `Finished` carry complete typed terminals;
`Removed` carries its ID. A spawn's absent `parent` means no native parent; the caller explicitly passes
its ancestry-verified parent when wanted.

Where a terminal is shown and how the human is pointed at it is not the multiplexer's business: see
[The UI seam](#the-ui-seam).

`Guard` is `None | IfIdle | Force`; `Sent` carries `started: Option<bool>`, `turn: u64` and `status: Option<Status>`. `Until` is `Exit | Status(..)`.
`Events` yields `Snapshot(Vec<Terminal>)`, `Created`, `Changed` (status, turn, title, meta), `Finished`,
`Removed`, `Missed` (the consumer must take the next snapshot) and a heartbeat.

Above the trait, not in it (vega policy, the same for every backend): paused machines
(`paused::check`), the corp-to-private direction check, draft hold, mail pointers, dialog classification,
supervision, the registry, spawn and parent records, tiers, footers.

## Selecting a machine and its mux

Use one host-local declaration. The file `$XDG_CONFIG_HOME/vega/mux.toml`
(default `~/.config/vega/mux.toml`) contains `backend = "rex"` on callisto and triton,
and `backend = "hc"` on each agent host. The machine key is the existing registry/mail
identity from `state::post_host()`. Onboarding writes the file and pins that identity
for the login service. vegad publishes its machine, selected backend and availability
with its existing host presence. The file is authoritative even when the registry is down.

`mux::current()` reads the local declaration and selects the adapter in one place.
`Backend` includes `Hc` and `Rex`. Rex selection returns the owner-local adapter
without probing the server. Terminal operations report availability separately. During
migration an absent file retains the existing hc default on legacy installs. New installs declare
their mux explicitly. A malformed file or unknown value fails with the file path and
the accepted values. A conflicting `VEGA_MUX` fails with the declared machine and mux.
Keep the environment selector for isolated tests with no declaration. Never select by
installed binaries, inherited pane variables or whether either server happens to answer.

The implemented discovery channel is the existing `<host>.beat` registry value.
Its `mux` object carries `machine`, `backend`, `explicit`, `available` and `at`
(Unix seconds), plus an error code while its backend is unavailable or config is invalid.
The declaration published there comes from the file, never a process-local `VEGA_MUX`
test selector. A failed inventory refreshes `mux.at` with `available = false` while
preserving the outer `at`: it cannot renew stale agent records or prove closure.
`View::mux_host` reads the declaration even while offline; `View::select_mux` checks
direction, pause, backend assertions and availability. Old beats without `mux` retain
implicit hc. Existing hc peer operations keep their current route during migration;
owner vegad terminal dispatch and fleet composition follow with the adapter and ports.

For an operation on another machine, resolve its registry identity and apply existing
direction and paused-host checks first. Route to the owning vegad, which verifies the
requested backend and uses its local adapter. An unknown host gives `unknown_machine`.
An offline host or conflicting advertisement gives an unavailable or mismatch error.
An explicit prefix asserts the expected mux. It cannot change the destination's mux.
A disagreement between `--machine` and a qualified address fails before dispatch.
Keep existing hc peer routing working through migration. Filter hc's merged rows to
their declared owners and deduplicate by canonical ID when composing a fleet view.
A failed host stays visible as unavailable. A failed fleet read cannot prove local absence.

### Addresses and caller identity

| Input | Resolution |
|---|---|
| `t7`, `io/t7`, `hc:t7`, `hc:io/t7` | Preserve existing hc address forms and storage tokens. |
| `rex:block:<uuid>`, `rex:callisto/block:<uuid>` | Local or named Rex host. Store the complete `block:<uuid>` returned by Rex. |
| Name or Rex ID suffix | Resolve once on the selected host. Report all ambiguous matches and ask for a full address. Never persist a suffix or a label as identity. |

A local `TerminalId` may have `machine: None` inside the adapter. At a host boundary
fill it with the owner's registry name. Store or transmit backend, machine and full ID
together in new mail routes, parent links, spawn records and land receipts. On the owner,
normalize its own machine to local scope for existing lookups. Keep `hc-<encoded address>`
keys readable, including old local keys. Interpret an old bare hc ID only in its original
host context. Use the same component encoder with the `rex-` prefix for new Rex keys.

`TerminalId::on_owner` fills an absent owner for a boundary; `local_on` normalizes
an owner's own qualified IDs for local lookups. The state store uses that normalization
so `hc:<this-host>/t7` reads the existing `hc-<encoded t7>` file. It also reads and
writes `rex-<encoded address>` keys without dropping the `block:` portion. Full Rex
IDs, unique name/suffix lookup and verified Rex ancestry are implemented by the
adapter. Qualified mail/spawn/receipt writers remain in the mail/cleanup slice.

For example, a spawn from `hc:proteus/t7` with `--machine callisto` goes to
callisto's vegad. It returns `rex:callisto/block:<uuid>` and records
`hc:proteus/t7` as the parent. A reply uses that original parent address.

For `own()`, the caller on the owning host checks its actual process ancestry against
the live terminal's PIDs. A vegad lookup can supply those PIDs, but vegad's own ancestry
cannot identify a CLI caller. Check only the configured backend. An inherited
`HC_TERMINAL_ID` in a Rex block, or an unrelated `REX_BLOCK`, proves nothing. Clear
inherited terminal, client and server selectors in the login service. Address the local
Rex server explicitly under the service account.

## Rex capability and operation map

Surveyed on proteus on 2026-12-14 with `REX_AUTOSTART=0`. The bundled CLI's
`rex version` and the running server's `server.version` both reported 1.0.1, API
revision 31 (darwin_arm64). Evidence below comes from `rex --help`, the installed
skill (`rex __internal skill --feature-session-naming=false`), `rex api list`, and
the named `rex api describe METHOD` schemas. `terminal.*` in the tables abbreviates
`com.superlogical.terminal.*`. The shell flavor and event names come from the read-only
`rex api call block_creator.list '{}'`. The hc column records the existing adapter. The last column describes proposed Rex behavior.

| `Caps` field | hc today | Rex evidence | Rex behavior |
|---|---|---|---|
| `native_meta` | true | `session.set_block_label` takes one string. `session.describe_block` has no key/value map. | false. Keep the display name in the label and vega keys on the owner. |
| `native_parent` | true | `session.new_block` takes a session. `list_blocks.owner` names a client. | false. Record the verified parent terminal at spawn or explicit adoption. |
| `child_bound_to_parent` | true | `session.new_block` has no parent or lifetime field. A detached block runs on its own. | false. An independent child can outlive its parent. Refuse a requested lifetime binding before spawn. |
| `status` | Native | `terminal.program_status` returns OSC 7501 records with state, owner and update time. An empty set is valid. | Reported. A known agent without a usable report has status Unknown. |
| `atomic_idle_send` | true | `block.event` takes a target and one event. `terminal.write` acknowledges queued bytes. Neither accepts a status condition. | false. Refuse `Guard::IfIdle` before writing any input. |
| `merged_inventory` | true | `session.list` covers one server. `hosts.list` lists configured destinations. | false. Each vegad serves its local rows. The hub can combine host results. |
| `first_turn_wait` | true | No turn counter or prompt-consumption proof. | false. Refuse first-turn waits; keep unknown-consumption briefs for inspection. |
| `shell_recovery` | true | No reliable in-place lost-shell recovery signal. | false. Refuse recovery; direct spawn with harness resume arguments remains available. |

| `Mux` method | hc today | Rex evidence | Rex adapter contract |
|---|---|---|---|
| `backend` | `Backend::Hc` | `server.version` reports `rex_version` and `api_revision`. | Return `Backend::Rex` from the declaration, including while offline. |
| `caps` | `Hc::caps()` | `rex api list`, `session.new_block`, `terminal.program_status`, `block.event`. | Return the six values above. Check API compatibility on connect. |
| `own` | `HC_TERMINAL_ID` and `terminal.get` | Rex skill identifies `REX_BLOCK`. `terminal.process` supplies child and foreground PIDs. | Resolve the full block and verify local host, live state and ancestry. No verified claim yields `None`. |
| `machines` | `machine.list` | `hosts.list` lists saved Rex connections. Its labels belong to that server. | Use declared registry machines for vega routing. Advertise the local machine even if it has no saved Rex peers. |
| `list` | `terminal.list` | `session.list` then `session.list_blocks` includes detached blocks, creator and host ID. | Enumerate every session on this server. Include terminals started outside vega. Load terminal details as for `get`. |
| `list_for_cleanup` | Strict parse of `terminal.list` | `session.list_blocks` distinguishes placement, creator and host. `terminal.process` can omit unreadable cwd. | Require a fresh, complete owner scan. Skip positively identified nonterminal creators. An unclassified block, wrong host, failed session or unstable enumeration invalidates the scan. Preserve rows with unknown paths. |
| `get` | `terminal.get` | `target.resolve` finds the containing session. `session.describe_block`, `terminal.process`, `title` and `program_status` describe the occupant. | Read the block by full ID, join its sidecar, map child, foreground and last exit. Re-resolve once on a session move. Of the process arguments, Rex exposes only argv0. Use recorded launch argv where known. |
| `get_within` | `terminal.get` with RPC deadline | Global `rex --timeout DURATION` bounds each request. | Share one deadline across resolution, detail calls and retries. Cancel the CLI at expiry and report `rex_timeout`. |
| `resolve` | `terminal.get` by address or unique name | `target.resolve` returns `not_found` or `ambiguous` per query. It searches detached blocks too. | Search block targets across the selected host's sessions with neutral caller context. Require a unique terminal. Return its full ID. |
| `spawn` | `terminal.run` | `session.new_block` takes flavor, label, options and a short-lived idempotency key. The shell flavor takes command array, shell, env, cwd and exit policy. | Use a known session and direct argv. Store lineage and metadata on the owner. See spawn rules below. |
| `send` | `terminal.send` | `block.event` supports paste and key, ordered on one connection. `rex send --help` documents a separate Enter. | For permitted direct sends, paste once then send Enter to the same full ID. Report `started: None`. Never replay uncertain input automatically. |
| `keys` | `terminal.keys` | `block.event` delivers directly to the block. `client.key` gives bindings first chance. | Map supported key names to block key events in order. Validate the entire sequence before sending. |
| `read` | `terminal.read` | `terminal.format` returns screen plus scrollback, `blob_read` continues by byte offset and `terminal.size` supplies rows. | Tail the complete plain text for Last(n). For Visible, keep the last screen-height physical rows with wrapping and blanks preserved. Verify resize and alternate-screen behavior in the fixture. |
| `wait` | `events.subscribe` | `rex wait --for DURATION --json` returns the terminating payload. `terminal.process.last_exit` and `program_status_changed` are available. | For Exit use the payload or retained exit record. For Status subscribe before checking current state, then follow reports until the deadline. Distinguish timeout, removal, disconnect and unknown exit code. |
| `kill` | `terminal.kill` | `block.close` by block ID ends its program and emits `block_closed`. Undoable close may keep it running. | Close the exact block with undo disabled. Wait for confirmed closure. Retain the last typed terminal as finished, exit code unknown unless observed. |
| `remove` | `terminal.rm` | `block.close` also closes a retained block. The skill documents that a kept-open exited block accepts no input. | Reject a live block. Close an exited retained block if present, then forget its finished record. A repeat on a confirmed removed ID is harmless. |
| `set_meta` | `terminal.label` | `session.set_block_label` only changes the display label. | Apply key updates and deletions atomically in the owner store. Emit a typed Changed event. |
| `events` | `events.subscribe` | `rex events --all --json`, `session.attach_all` and shell flavor events cover block lifecycle, process, title and status. Slow subscribers can disconnect. | Subscribe before listing. Buffer changes, reconcile by full ID, emit Snapshot then typed changes. Emit Missed then a fresh Snapshot on a gap. On disconnect fail the stream. Resubscription starts with a fresh Snapshot. Generate heartbeats while connected. |
| `exec` | `machine.exec` | `rex run --wait` opens a PTY block and returns its child's status. `capture` yields formatted terminal text. | Execute direct argv with pipes on the owning host through vegad's authorized command path. Preserve binary stdin, separate stdout/stderr, exit code or signal, duration, truncation and timeout. |

Keep `Mux::exec` internal to authorized vega operations. If a remote
operation has no authorized route to the owner, return `host execution unavailable on <machine>`. A PTY capture cannot reconstruct separate byte streams.

## State owned by the Rex host

The Rex adapter serializes owner-local writers with a bounded advisory lock for files in
`$XDG_STATE_HOME/vega/mux-meta/` (default `~/.local/state/vega/mux-meta/`).
Use one `rex-<encoded full block ID>.json` per terminal on its owner. Store the
qualified ID, Rex host ID, server instance, start identity when known, vega keys,
launch cwd and verified parent. The sidecar also retains direct launch argv so native
argv0-only details do not erase it. Existing spawn records hold harness session and
brief. Exclude credentials and explicit environment values. A native Rex
block initially has empty metadata and no known parent. Its label remains a display name.

Use one owner lock across CLI processes as well as vegad. Owner dispatch can later
centralize writes without changing the file contract. Replace files by atomic rename,
fsync the file and containing directory, and serialize read-modify-write under the lock.
Journal a spawn intent before creating the block, then bind its full ID before success.
Revision 31 describes a short-lived idempotency key but gives no duration. The adapter
sends each creation request once with its journaled key and retains an uncertain
intent rather than retrying beyond an unverified window. An unresolved intent blocks
subsequent spawns on this owner until reconciled, including uncertain session creation.
The session ID is stored separately with its host and server instance.
A metadata write failure after creation must surface the created
ID for recovery. Never adopt a block by matching its label alone.

`server.status` exposes host and instance IDs. Revision 31's block description has
no creation timestamp. On restart or reconnect, validate records against a complete
inventory and the stored incarnation. Quarantine uncertain matches, including a reused
ID from a different server instance, until identity is proven. Preserve state while the
server is down. For a tracked terminal, confirmed exit or closure produces Finished.
Keep the last typed row for list/get/wait, including any known exit result. Omit it
from live inventory. Clear the active metadata and parent link when the block closes.
Explicit remove forgets the finished record and emits Removed. A closed native block
with no retained record emits Removed directly.

### Implemented Rex transport and recovery

The adapter uses the account-local CLI with `REX_AUTOSTART=0`, `--autostart=false`
and no inherited server, client, session, window or block selector. It checks that
`server.version` supports API revision 31, then reads `server.status` identity.
One monotonic deadline covers CLI startup, resolution, detail calls, one session-move
retry and lock acquisition. Each subprocess is isolated and killed at expiry.
Mutations use `rex do - --json` and verify the host and server instance on that
same connection before creating, closing or writing a block. Direct sends then use
sequential `rex.call("block.event", ...)` calls. Paste and Enter are acknowledged separately;
uncertain input requires inspection, with no automatic replay.

`rex events --all --json` exposes raw sequence numbers but no attach acknowledgement
or snapshot sequence. Its process starts before enumeration. The adapter emits an
initial Snapshot, reconciles each event with a complete scan, and also reconciles
once per second while a consumer waits. That periodic scan covers metadata writes
and the CLI startup race; this is eventual reconciliation, not an atomic subscribe/list
barrier. A sequence gap emits Missed followed by a fresh Snapshot. A disconnect
fails the stream; resubscription starts with a new Snapshot. Heartbeats are generated
every ten seconds while connected. Short event-read deadlines can report `rex_timeout`
if reconciliation cannot complete in their remaining budget.

A complete scan enumerates all sessions twice around detail reads and checks the
server incarnation again. Changed membership, missing classification or host proof,
failed sessions and malformed rows fail the scan. Native nonterminals are skipped
only by a positive creator name. Confirmed absence of a tracked ID retains a Finished
row and clears active metadata and parentage; no transport error proves absence.
Old-instance records are quarantined before a new occupant receives any sidecar state.
The schema supplies no block creation timestamp, so a same-instance ID that reappears
after confirmed closure is refused. No start identity is invented.

Internal `Mux::exec` runs direct argv with pipes on the owner, preserving binary
stdin and separate byte streams. Each output stream is capped at 8 MiB while its
pipe continues to drain. It reports exit code, signal, elapsed time, timeout and
truncation. Remote execution needs an authorized owner route and is refused here.

## Rex host behavior

- **Spawn.** Run in a vegad-owned Rex session identified by full session ID. Create it
  lazily with `session.create` and remember it. Start a detached terminal with
  `shell=none` and a command array. Validate the requested cwd on the owner first
  because Rex falls back to the home directory. Set `exit.on_completion=false` for
  vega spawns so even a fast exit can be observed. Supply the harness brief as its
  supported argv input. Preserve unknown first-message delivery and any pending brief
  across startup dialogs. Explicit first-turn wait and recovery to a shell
  (`Spawn.keep`) need stronger signals than `rex run --wait` and `--keep-open` offer.
  Refuse those requests before launch with “first-turn wait unavailable on Rex” or
  “shell recovery unavailable on Rex”. Explicit parent binding gives “Rex children
  outlive their parent”. A cross-host parent is always a vega record.
- **Send, read, wait and kill.** Default `vega mux send` uses post. Direct input
  (`--now`) is available to an explicitly selected
  terminal under the existing draft and blocked-agent rules. Handle None and Force
  according to the caller's existing policy. A failure between paste and Enter reports
  “partial send, inspect the terminal before retrying”. IfIdle gives “Rex cannot send
  atomically when idle”. Reads and bounded waits use the mappings above. A target
  without a known reporter gives “agent status unavailable on Rex” for a status wait.
  A known reporter that does not reach the requested state times out.
  Kill acts on one block, including a detached block.
  Transcript accepts an owner-qualified local target and reads its local session files; other owners and explicit `--machine` remain unsupported.
- **Agent status.** Map the five known OSC 7501 states and update time of the current
  agent's root report. Match its owner to the current process where available. Treat
  missing, stale-owner or unrecognized reports as Unknown. A plain shell has no agent.
  A child task's status describes that task only. Rex supplies no turn counter or
  proof of first-prompt consumption. Use zero for an unknown turn in today's numeric
  field and never use it as delivery evidence. [Rex program status](https://www.superlogical.com/rex/docs/build/program-status)
- **Post pointers.** Persist mail and route by full backend, host and ID. The owner
  verifies live identity. In the first release Rex recipients read pending mail with
  `vega post inbox`. Report `mail queued on <machine>, read with vega post inbox`.
  Hold automatic terminal pointers, including parent and urgent pointers, since no
  guarded write can protect a human draft. A screen read or `terminal.input_mode`
  (echo, canonical mode, signals) cannot close that race. CLI input explicitly requested
  by a human is a separate operation. A timeout keeps mail pending. Only confirmed
  closure can mark the terminal gone.
- **Live inventory and janitor.** `vega mux live [--machine …] --json` uses the
  owning vegad's fresh `list_for_cleanup`. Include every live terminal, including
  ordinary shells and detached blocks. Canonicalize paths on that host. Keep unknown
  cwd and launch cwd as nulls. Janitor may use its existing launch-cwd fallback.
  A complete empty list exits zero. On scan failure, return nonzero with empty stdout.
  On missing locations or incomplete inventory show “live location unknown, retain
  checkout”. A cached UI list or a failed scan cannot authorize cleanup.
- **UAC land and prune.** Prune needs a fresh complete inventory with known current
  paths and no occupant of the checkout. Land also proves the same sentinel, session,
  success report, brief, parent and worktree, and idle/done status before closing it.
  Carry qualified IDs into receipts and recheck before each destructive step. On a
  Rex host with missing proof report “sentinel identity or status unknown, retain
  terminal and worktree”. Existing Git, bead, gate and Worktrunk checks still apply.

## Running headless

[vega-105f.14](vega-bead:vega-105f.14) makes `vega post relay install` install the
Linux systemd user unit or macOS launchd login job. It pins the registry identity and
service environment. The unit starts one vegad at login, independently of any app.
Install configures the next login without starting, stopping, restarting or signalling
an existing daemon. Linux reads the unit on the next user-manager start. The way
back, `vega post relay uninstall`, removes future startup and preserves the daemon
and its pins. macOS automatic startup needs GUI login; SSH-only hosts can explicitly
run `relay start`. Linux lingering for boot before login is opt-in, never enabled
by the installer. A second start is idempotent. Put the matching vega CLI, vegad/relay and required
plugins on the service PATH. Install the Rex CLI and a compatible personal Rex server
for the same OS user. Make its local socket, vega config and state available to the
service. Configure broker identity and grants for remote mail and peer routing. Install
the requested harness and project tools only for workloads that use them. The Linux
hosts need neither hc nor a herdr-app window. [Rex server modes](https://www.superlogical.com/rex/docs/linux/server-modes)

Provision the Rex server separately. vegad connects with `REX_AUTOSTART=0`.
If the server is absent, keep vegad and its mailbox available, report `rex_unavailable`
and retry with backoff. `vega post relay status` should distinguish a running vegad,
configured mux, connected Rex server and unavailable inventory. Preserve the existing
failure predicates for missing binary, disconnect and deadline. Only a confirmed missing target gives `pane_not_found`.

### Implemented caller contract (vega-105f.19.3)

The local CLI and vegad select the declared mux. Rex inventory is published by the
same `mux::inventory` writer to `inventory.json`, `inventory.get` and
`inventory.watch`; Rex IDs carry the registry owner. The existing `<host>.agent.*`
registry entries publish the Rex backend and qualified address, so remote readers
can discover these rows without a terminal connection. hc keeps its established
snapshot, mail and state-key spellings.

Mail retains the Rex prefix with the full block ID; its broker subject also names
the owning host. The delivery decision and final transport both check guarded idle
send before any automatic pointer. Urgent, parent, done and unknown-status mail
stay pending for `vega post inbox`. The existing vegad UI notification path remains
available without terminal input. Inbox-only direct terminal delivery is refused
where guarded idle send is absent; use broker mail instead.

The herdr-app adapter requires hc and does not probe hc or launch herdr-app on a
Rex host. Shell recovery is a separate capability; boot recovery does no work when
it is unavailable. Direct spawn preserves an unknown-consumption brief without
calling it failed or consuming it. Explicit input and terminal reads remain direct
Mux operations on the owner. Gate's existing reviewer identity schema requires
native terminal lineage; on Rex it returns `mux_unsupported` before reads, launch
or verdict input. Run the gate on an hc host; direct Rex tasks can use mux spawn.

For `vega post relay check`, a healthy mux means that a fresh, complete inventory
read succeeds within the probe budget. On Rex this checks the supported API revision,
server incarnation and every terminal enumeration/detail read; it is stronger than
finding a server process. An empty complete inventory is healthy. A failed session,
unsupported schema, restart, disconnect or deadline fails the mux check. A missing
UI is healthy. The other five checks retain their existing meanings; delivery is
the broker-to-vegad loopback, not terminal input. `relay status` remains the process
and service view; `relay check` and API health report mux/inventory availability.

Remote terminal dispatch and fleet inventory composition are still unavailable on
Rex. Refusals say to run the command on the owning host; broker mail and registry
publications work across hosts today. The API has inventory and UI methods but no
authenticated terminal dispatch method. Follow-up
[vega-105f.19.5](vega-bead:vega-105f.19.5) owns that route, destination assertions,
per-host inventory composition, hc deduplication and unavailable-host retention.
Remote cleanup is refused before a local scan can be mistaken for remote absence.

## The UI seam

**Target.** All vega UIs consume vegad. The Rex adapter needs the hub to route commands
to the owning host, expose host capabilities and availability, carry qualified terminal
IDs, publish typed snapshots and changes, and surface pending mail or refused actions.
Layout and focus belong to the UI. A headless spawn needs no UI response. Transport,
versioning and commands are designed in [vega-105f.16](vega-bead:vega-105f.16).

**Existing hc path.** The following describes the interface being migrated.

A UI is where the human sees terminals and vega's state: herdr-app today, perhaps vega's own UI later. Two
directions cross the seam, and they get two different shapes.

**vega → UI: a small trait** for what vega asks of the screen. It sits next to `Mux` in
`crates/vega-herdr/src/ui/`, with herdr-app as the only implementation and `Headless` (no UI: a remote host,
vegad, CI) as the fallback.

```rust
pub enum Place { Tab, NewSpace { name: String }, Background }   // where a new terminal should appear

pub trait Ui {
    fn kind(&self) -> UiKind;                                    // HerdrApp | Headless
    fn place(&self, spec: &mut Spawn, place: &Place, mux: &dyn Mux) -> Result<Placed, Failure>;
                                                                 // before spawn: add UI meta, open a space
    fn placed(&self, t: &Terminal, placed: &Placed) -> Result<(), Failure>;  // after spawn: confirm adoption, clean placeholders, warn
    fn focus(&self, id: &TerminalId) -> Result<(), Failure>;     // bring it in front of the human
    fn toast(&self, note: &Note) -> Result<(), Failure>;         // today: channel_unavailable
}
```

For herdr-app, `place` writes `herdr.space` / `herdr.tab` into the spawn's meta and runs
`herdr-app do space.new` and restores the previously shown space with `space.select`. After spawn,
`placed` confirms remote adoption and cleans up placeholder shells; `focus` runs `agent.focus`: exactly
what `hc_spawn.rs` and `remote_space.rs` do now. `Headless` returns `Placed::Unplaced` and the message vega prints today
("placement: child remains unplaced …"). `ui::detect(machine)` picks the UI per target: a reachable local
herdr-app socket, or for a remote spawn a reachable herdr-app window on a saved hc host. For local spawns,
a verified caller carrying `herdr.space` selects the herdr-app adapter in offline mode: it preserves that
space label without a window and prints the existing tab fallback message for a new-space request.
Otherwise detection selects `Headless`. Detection only reads; the herdr-app adapter owns remote discovery and placement, and Headless
always returns `Placed::Unplaced`. The UI is independent of the multiplexer: herdr-app needs hc, but hc
does not need herdr-app.

**UI → vega: a data contract, not a trait.** The mods already get most of their data from `vega … --json`
(`notify list`, `post notes`, `project config`, `bd status`, `ci`, `capacity`, `browser ls`) and act through
`vega` commands (`uac answer`, `mux dismiss`, `window …`, `notify <action>`). That is the contract: a UI is a
client of the `vega` CLI and, for live updates, of vegad. What breaks it is the mods reading hc terminal labels
directly (`vega.project`, `vega.host`, `vega.waiting`, `vega.group`, `terminal.parent`). Those reads move to a
vega read model (`vega mux ls --json` or a vegad stream, in `Terminal` terms), so a second UI needs no hc
knowledge. vegad's `native_sidebar` (labels written for the mod, `doc.get herdr-app`) is herdr-app adapter
code and runs only when that UI is present.

`vega mux ls --json` returns `{schema: 1, at, rev, stream, terminals}`: `at` is epoch milliseconds,
`rev` is a hash over the terminals that ignores spinner frames in titles, `terminals` are complete typed
`mux::Terminal` values (including remote and finished terminals), and `stream` is the local vegad snapshot
file, `$XDG_STATE_HOME/vega/mux/inventory.json`. Vegad rewrites it only when `rev` changes, at most every
2 s, and refreshes the tiny `inventory.rev` (`{rev, at}`) next to it every 5 s as its heartbeat; a missed
stream is replaced with a fresh inventory. In herdr-app one mod per app (the first installed of `vega`,
`vega-window-tabs`, `vega-sidebar`, …) watches the folder, reads the snapshot only for a new `rev` and
shares it with `setShared`; the other mods read the shared value and take over only when it stays behind
the heartbeat. The CLI remains the initial read and recovery path when the heartbeat is older than 15 s. `Terminal.status_ms` preserves the
reported state's age, and `Terminal.template` preserves a launch template's display fallback.
The herdr-app adapter keeps only app placement/order and its customizable `Program` descriptors;
terminal identity, state, title, cwd, ancestry and metadata all come from this contract. Its console and
keychain helpers use `vega mux run --json` and `kill` for background program lifecycle as well.

**Stays herdr-app-specific**, by nature: the mods themselves, `vega window` profiles and overlays,
`layout.switch`, and the `vega config` units `herdr-app.*`. They are the herdr-app adapter, grouped under that
name, not spread through plugins. Another UI brings its own equivalents and reuses the contract above.

## Errors

`Failure` codes that callers match on stay as they are: `pane_not_found`, `unknown_machine`, `agent_blocked`,
`usage`, `not_in_terminal`. Transport codes stay backend-prefixed (`hc_not_found`, `hc_unavailable`,
`hc_timeout`, `hc_bad_output`); callers test them through `Failure::is_unavailable()` and friends instead of
comparing strings.

## Original hc migration ([vega-105f.3](vega-bead:vega-105f.3))

No behaviour change; the fake `hc` in the tests stays the contract.

1. Types, trait and the hc implementation over today's `hc.rs` (`hc_on`, `rpc` become private to the crate).
   One `Terminal` replaces the three `normalize()` copies.
2. Callers, one plugin per commit: mux, post/vegad, uac, gate, then deploy, config fleet, browser, notify,
   review, orchestration, uber, theme-sync.
3. Done when no plugin calls `hc_local` / `hc_on` / `hc::rpc` or reads raw hc JSON, and `mise run check` exits 0.

4. In the same bead, the Rust-side herdr-app calls (`space.new`, `space.select`, `agent.focus`, `ls`) move
   behind `Ui` (herdr-app + `Headless`); `layout.switch`, `vega window` and the config units stay in
   `plugins/config` as herdr-app adapter code.

The mods moved to the vega read model in [vega-105f.5](vega-bead:vega-105f.5).

## Decisions (Slayer, 2026-12-09)

1. Crate name: keep `vega-herdr` for the hc migration.
2. Metadata store for label-less backends: a local file per terminal and machine under
   `$XDG_STATE_HOME/vega/mux-meta/`, not the NATS registry. Deferred to the second backend.
3. Transport error codes stay `hc_*`; callers test them through `Failure::is_unavailable()` and friends.
4. Moving the mods onto the vega data contract is a separate change after the hc migration.

Phase B adds `Terminal.keep` (default false) and `resume::record_terminals` for explicit-session scans, `Failure::is_missing_backend()`, a default `Mux::get_within(id, timeout)` with an hc RPC deadline, and the Windows existing-only `mux::hc::core_status()` diagnostic.

## Contract tests and rollout

Extend [the existing mux contract](../../crates/vega-herdr/tests/mux.rs). Run the same
typed assertions in two isolated subprocesses, each with a temporary host config, state
directory and fake binary first on PATH. Keep the fake `hc connect` wire checks. Add a
fake `rex` using JSON from the described revision 31 schemas (read-only build 2275
`api describe` output, reduced to structural fields in `tests/fixtures/rex/schemas.json`). Set `REX_AUTOSTART=0`
and reject unexpected server or client commands. Exercise differences by capability.

| Case | Required observations |
|---|---|
| Host and caller identity | Both host declarations, legacy hc keys, conflicting prefix/env, unreachable owner, equal labels on different hosts and an ambiguous suffix. Verify own with child/foreground ancestry and reject inherited or finished IDs. |
| Terminal lifecycle | Direct argv with spaces and shell characters, env, cwd, parent and metadata. Assert get/list/resolve for a native shell and a detached block. Exercise visible/last reads, keys, exit before wait, retained exit, close and repeat remove. |
| Input and status | Assert hc's atomic guard. On Rex, IfIdle writes zero events. A direct paste precedes Enter. A partial failure never auto-replays. Unknown status keeps mail pending. A real reported state can satisfy a bounded wait. |
| Failure and recovery | Bound get and wait across multiple calls. Test child exit versus transport failure, slow snapshots, event gaps, disconnect/reconnect, metadata changes, concurrent updates, uncertain spawn replies and a recycled ID after restart. |
| Cleanup and execution | Preserve binary stdin and distinct stdout/stderr, signals and timeouts. Reject incomplete scans, retain unknown paths, cover janitor, land and prune with local, remote, finished and nonterminal rows. |

After the fake contracts pass, run an opt-in smoke test on an isolated Linux Rex
server with its own account and state. Verify physical screen rows, events, exit
retention, restart identity and login-service recovery. Then onboard one host at a time.
The design survey verified CLI help, published documentation and read-only server
schemas on macOS. It did not exercise terminal input, spawn, exit, event streams,
Linux services, either target host, or OSC 7501/7577 support in individual harnesses.
The adapter's fake contracts cover terminal lifecycle, input/status, bounded reads
and waits, metadata updates, restart quarantine, uncertain spawn replies, event
gaps/disconnect/resubscription and direct owner execution. The original hc wire
assertions share the lifecycle/input helpers and keep the same requests. Cleanup,
mail, janitor, land and prune caller ports remain [vega-105f.19.3](vega-bead:vega-105f.19.3).

Read-only schema verification used the bundled macOS CLI (build 2275): `api list
--json`, `api describe` for six terminal detail/read methods, and the parent's dump
of server/session/target methods. These confirmed `undoable: false` for `block.close`,
`format.content`, byte-offset `blob_read.data` and complete keyboard record fields.
Newer published docs use `undoable_for_secs`; this adapter follows the captured
boolean schema. No real terminal, input, event subscription, session or block was
created or closed. [vega-105f.19.4](vega-bead:vega-105f.19.4) must verify the live
event envelope and sequence baseline, CLI/Lua same-connection input and partial
failure, actual shell flavor options, physical screen rows after wrapping/resize/
alternate-screen changes, immediate exit retention, actual idempotency duration and
unresolved-intent reconciliation, restart identity, OSC reporter ownership in each
harness, Linux process/signal behavior and login-service recovery before onboarding.

### Proposed bead titles in order

1. **Start vegad at login** — deliver the service and headless status in [vega-105f.14](vega-bead:vega-105f.14).
2. **Route terminal operations to the owning vegad** — use the hub design and implementation in [vega-105f.16](vega-bead:vega-105f.16) and [vega-105f.17](vega-bead:vega-105f.17).
3. **Declare one mux per machine** — add host declarations, discovery, qualified IDs and legacy hc reads under [vega-105f.19](vega-bead:vega-105f.19).
4. **Implement Rex terminal operations and local metadata** — add the adapter, owner-side state, event recovery and both fake contracts.
5. **Use Rex capabilities in mail and cleanup** — port guarded callers, inventory, janitor and UAC receipts and test their refusals.
6. **Onboard callisto, then triton** — pass the isolated Linux smoke test, verify login and local CLI operations on callisto, then repeat on triton.

Steps 3–6 are proposed slices of the existing implementation bead. The release check is
`nice -n 10 mise run check` with exit code zero.

### Decisions (were open questions)

The Slayer approved the recommendation in each item on 2026-12-14.

- **When should the implicit hc default end?** Keep it for existing installs until every
  agent machine publishes an explicit declaration. Require declarations at new onboarding.
- **How should a Rex recipient learn about mail?** Start with inbox reads and vegad UI
  notifications. Enable automatic terminal pointers only with a tested guarded input path.
- **Which agent features belong on the first Rex hosts?** Ship direct spawn and explicit
  sends. Leave bound children, first-turn wait and recovery to a shell unavailable until
  their semantics can be demonstrated. Use the agent machines for tasks that need them.
- **Must these Linux servers serve requests before any login?** Start with the login
  service in [vega-105f.14](vega-bead:vega-105f.14). If boot-time availability is needed,
  enable user lingering and arrange the personal Rex service under the same account
  during host onboarding.
