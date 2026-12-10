# Decoupling vega from the terminal multiplexer

Status: approved by the Slayer, 2026-12-09 (vega-105f.2). Follows [hc-migration](hc-migration.md).

## Goal

vega runs on hc + herdr-app today and keeps doing so; no switch is planned. The goal is an architecture in
which both halves are replaceable:

- **Terminals** (`Mux`): another multiplexer, or none, must be one new implementation of one interface, not a
  second branch at every call site.
- **UI** (`Ui`): herdr-app with its mods and windows is one UI. Another UI, including vega's own, must be one
  new implementation plus a client of the same data contract, not a fork of the mods.

Rex 1.0.1 serves as the hypothetical second multiplexer: its mapping below tests that the interface is not
hc in disguise. It is not a plan to build it.

State after vega-105f.1: one backend (hc), but no interface. Callers pass hc verbs (`hc_local(&["get", ..])`,
`hc::rpc("terminal.run", ..)`) and read hc JSON (`labels`, `address`, `status.state`, `turn`,
`foreground.cwd`). Three plugins each carry their own `normalize()` of an hc terminal. herdr-app is called
directly (`herdr-app do space.new|agent.focus`), and the mods read hc labels (`vega.project`, `vega.host`,
`vega.waiting`, `vega.group`) next to `vega … --json` commands.

Out of scope: a Rex backend, another UI, new features, renaming the `vega-herdr` crate.

## Terms

| vega term | hc | Rex |
|---|---|---|
| terminal | terminal (`t7`) | block (`block:<uuid>`) |
| machine | machine (`hc machine ls`) | host (`hosts.list`, `rex -S <host>`) |
| backend | the implementation: `hc` | `rex` |
| agent | a terminal whose program reports a status | the same |
| metadata | labels (`k=v`) | none: vega-side store |
| UI | herdr-app (mods, windows, spaces, tabs) | Rex app (window / split; Lua `init.lua`) |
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

    fn own(&self) -> Result<Option<TerminalId>, Failure>;        // ancestry-verified, see World detection
    fn machines(&self) -> Result<Vec<Machine>, Failure>;
    fn list(&self) -> Result<Vec<Terminal>, Failure>;            // every reachable machine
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

`Guard` is `None | IfIdle | Force`; `Sent` is `{ started: bool, turn: u64 }`. `Until` is `Exit | Status(..)`.
`Events` yields `Snapshot(Vec<Terminal>)`, `Created`, `Changed` (status, turn, title, meta), `Finished`,
`Removed`, `Missed` (the consumer must take the next snapshot) and a heartbeat.

Above the trait, not in it (vega policy, the same for every backend): paused machines
(`paused::check`), the corp-to-private direction check, draft hold, mail pointers, dialog classification,
supervision, the registry, spawn and parent records, tiers, footers.

### Capabilities

A backend fills a gap itself where it can (metadata store, fan-out over hosts). `Caps` names only what
cannot be emulated, so callers ask for a capability, never for a backend name:

| capability | hc | Rex 1.0.1 | effect when missing |
|---|---|---|---|
| `native_meta` | yes (labels) | no | backend uses the vega-side store |
| `native_parent` | yes | no | parent comes from vega's records only |
| `child_bound_to_parent` | yes (default; vega passes `outlive_parent`) | no | children always outlive; nothing to do |
| `status` | native | `Reported` (OSC 7501, only if the program emits it) | agents show `Unknown`; delivery falls back to screen checks |
| `atomic_idle_send` | yes (`send --if idle`) | no | check-then-send race; vega's draft hold still applies |
| `merged_inventory` | yes (one core lists every machine) | no (one server per host) | backend asks each host |

### Operation map

| operation | hc (RPC over `hc connect`) | Rex 1.0.1 (`rex api`) |
|---|---|---|
| `own` | `HC_TERMINAL_ID` + `terminal.get` pids | `REX_BLOCK` + `com.superlogical.terminal.process` pids |
| `machines` | `machine.list` | `hosts.list` |
| `list` | `terminal.list` (all machines) | per host: `session.list` + `session.list_blocks` |
| `get` / `resolve` | `terminal.get` (id or unique live name) | `session.describe_block`; names via `target.resolve` (labels are not unique: several matches are an error) |
| `spawn` | `terminal.run` (`argv`, `env`, `cwd`, `name`, `labels`, `on`, `no_parent`, `outlive_parent`, `wait`) | `session.new_window` / `new_split` / `new_block` with `shell=none`, env, cwd, label, `idempotency_key`; `rex -S host` for a machine |
| `send` | `terminal.send` (`if`, paste, Enter, reports `started`) | `com.superlogical.terminal.write` + `block.event` Enter; guard from `program_status` / `input_mode` |
| `keys` | `terminal.keys` | `block.event` / `client.key` |
| `read` | `terminal.read` (`lines`) | `com.superlogical.terminal.format` (text) |
| `wait` | events (`finished`, `status`) | `rex wait`; events `terminal.child_exited`, `program_status_changed` |
| `kill` / `remove` | `terminal.kill` / `terminal.rm` | `block.close` / nothing (a closed block is gone) |
| `set_meta` | `terminal.label` | vega-side store |
| `events` | `events.subscribe` (snapshot, created, finished, removed, status, turn, title, labels, `missed`, heartbeat) | `rex events --json --all` per host (`block_created`, `block_closed`, `program_status_changed`, `title_changed`, ...) |
| `exec` | `machine.exec` | `rex -S host run --wait` + capture, or ssh |

Unknown for Rex, each needs a spike before a backend is written: whether Claude Code and Codex emit OSC 7501;
resume (`OSC 7577`: Claude yes through Rex's hook, Codex not yet); Rex under WSL.

## Metadata without k/v labels

vega's labels are data, not decoration: `vega.role`, `vega.project`, `vega.mode`, `vega.tier`, `vega.model`,
`vega.bead`, `vega.parent`, `vega.worktree-placeholder`, `vega.review` and more. Rex has one non-unique label
string per block.

- The interface exposes `Terminal.meta` and `set_meta`. Callers never know where it lives.
- hc: labels, as today, behind `Mux`; herdr-app mods read the vega inventory below.
- A backend without labels uses a vega-side store on the machine that runs the terminal:
  `$XDG_STATE_HOME/vega/mux-meta/<backend>-<encoded id>.json`, holding the map plus the terminal's start time
  as a guard against id reuse. The backend writes it at `spawn` (remote: through `exec`) and deletes it on
  `Removed`. Reading another machine's metadata goes through `exec` in the backend's `list`.
- The backend's one label string carries the vega name, so a human reading the multiplexer's own UI still
  sees it.
- Filtering by metadata is done by vega after `list`, for every backend.

## Addresses

Grammar: `[<backend>:][<machine>/]<id>`.

| form | meaning |
|---|---|
| `t7`, `io/t7` | hc, by id shape (`t` + digit + alphanumerics) |
| `hc:t7`, `hc:io/t7` | hc, explicit |
| `rex:<short id>`, `rex:io/<short id>` | Rex; the prefix is required, its ids have no reserved shape |
| a name | resolved through the caller's backend, then the others; several hits are an error |

Stored records (state files, registry rows, spawn records, gate state) keep the canonical form with the backend,
as they do today (`backend` field, storage token `hc-<encoded>`). The token becomes `<backend>-<encoded>`;
`hc-` tokens stay valid. Rows of an unknown backend (the retired `herdr`) are stale.

## World detection

Which terminal hosts this process? Environment alone is not proof:

- Trap: a multiplexer server inherits the environment of whatever started it. A Rex server autostarted from an hc
  terminal hands `HC_TERMINAL_ID` to every Rex terminal; the reverse holds for an hc core started in a Rex block.
- Rule: each backend whose variable is set (`HC_TERMINAL_ID`, `REX_BLOCK`) is asked for that terminal's pids;
  the claim counts only if this process descends from one of them (today's hc check, generalized).
- If two backends verify (a server really running inside the other's terminal), the nearer ancestor wins.
- No verified claim: not in a terminal.
- `VEGA_MUX=<backend>` restricts detection to one backend (tests, emergencies).
- Daemons (vegad) strip every backend's variables, as they strip `HC_*` today.

Which backend does an operation use? By address prefix or shape; for a new terminal the caller's own backend,
else the configured default (`VEGA_MUX`, then the only installed one). Inventory is the union over enabled
backends, so both can run during a move.

## The UI seam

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

## Migration (vega-105f.3)

No behaviour change; the fake `hc` in the tests stays the contract.

1. Types, trait and the hc implementation over today's `hc.rs` (`hc_on`, `rpc` become private to the crate).
   One `Terminal` replaces the three `normalize()` copies.
2. Callers, one plugin per commit: mux, post/vegad, uac, gate, then deploy, config fleet, browser, notify,
   review, orchestration, uber, theme-sync.
3. Done when no plugin calls `hc_local` / `hc_on` / `hc::rpc` or reads raw hc JSON, and `mise run check` exits 0.

4. In the same bead, the Rust-side herdr-app calls (`space.new`, `space.select`, `agent.focus`, `ls`) move
   behind `Ui` (herdr-app + `Headless`); `layout.switch`, `vega window` and the config units stay in
   `plugins/config` as herdr-app adapter code.

Not in vega-105f.3: moving the mods off direct hc label reads onto a vega read model. That is JS work with
visible UI risk and gets its own bead after vega-105f.3.

## Decisions (Slayer, 2026-12-09)

1. Crate name: `vega-herdr` stays in vega-105f.3; a rename is a later chore.
2. Metadata store for label-less backends: a local file per terminal and machine under
   `$XDG_STATE_HOME/vega/mux-meta/`, not the NATS registry. Not built in vega-105f.3.
3. Transport error codes stay `hc_*`; callers test them through `Failure::is_unavailable()` and friends.
4. Moving the mods onto the vega data contract is its own bead after vega-105f.3.

Phase B adds `Terminal.keep` (default false) and `resume::record_terminals` for explicit-session scans, `Failure::is_missing_backend()`, a default `Mux::get_within(id, timeout)` with an hc RPC deadline, and the Windows existing-only `mux::hc::core_status()` diagnostic.
