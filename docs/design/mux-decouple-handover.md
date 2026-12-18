# Handover: mux decoupling session ([vega-105f](vega-bead:vega-105f))

Written 2026-12-18 by the mux-decouple session (pane t2fb on proteus) for the UAC, which continues the
single-binary conversion as a milestone epic. State of main at writing: `0ee646e9`. No branch of this
session holds a commit that is not on main; every `vega-105f-*` worktree is clean and can be removed.

Designs: `mux-decoupling.md` (mux interface, Rex), `vegad-api.md` (API, UI seam, migration steps),
`single-binary.md` (25 steps), `vegad.md`. This file only adds what those do not say.

## Done and landed

| Area | Beads | State |
|---|---|---|
| `Mux` trait, hc adapter, callers off direct hc | .3, .10, .11, .19.3 | closed |
| vegad API on a Unix socket, `vega api`, health, watches, host identity in `hello` | .17, .23, .39, .40 | closed |
| Login service PATH, delivery probe with "not ready" window | .34, .31 | closed |
| Human input over the API (`ui.event human`) | .27 | closed |
| Mux declaration per host (`mux.toml`, host beat), Rex adapter, callers honour capabilities | .19.1, .19.2, .19.3 | closed |
| CLI contract fixtures and install receipt (single binary step 1) | .29.1 | closed |
| API endpoint recovery after self-exec | .48 | closed |
| Test stability and check time | .41 to .47, .49, .50, .53 | closed |

## Landed, open until a switch or a try

All switches default to off. The Slayer sets one switch per day and host.

| Switch | Beads waiting on it | How to verify |
|---|---|---|
| Login service (installed on proteus 2026-12-14; effective at next login) | .14, then .35 | after a login, before opening herdr-app: `vega post relay check` |
| `ui = true` in `~/.config/vega/api.toml` | .24 | UI registers; `vega api call health` lists it |
| herdr-app shared setting `vega.read-model` | .25, .33, .26, later .28 | sidebar and toasts served by vegad; waiting reconcile runs in vegad |
| Install generations (step 2), installed on proteus 2026-12-16 | .29.2 | `vega install plan` before each further host; back with `vega install rollback --all` |
| TUI proof of concept (`vega tui`) | .20 | the Slayer tries it; nothing depends on it |

## Half done

- **.29.2** is on main and installed on proteus only. Other hosts must first install a main that
  writes the receipt (any main since step 1), then run `vega install plan` (expect `stop=false`), then
  install. Not verified: a real Linux install, the login service after a layout change, Windows (no
  generation publication there). The last fix commit (trusted evidence only, pinned directories) was
  read by this session only, not by an independent reviewer.
- **Rex** (.19): adapter and callers are done against a fake CLI. Nothing ran against a real server.
  Open: .19.4 (Linux smoke test, onboarding callisto then triton), .19.5 (route terminal operations to
  the owning vegad), .51 (batch reads). Do .51 before .19.4: one scan starts 6 + 2S + 6N `rex`
  processes (S sessions, N terminals) and runs on every event.
- **.42** (Windows fixture race) is closed on a macOS proof; watch the next Windows CI runs.

## Decisions not yet in a design doc

- **Ownership in the installer**: the installer never executes a file whose ownership is not proven.
  Proof is only a receipt hash or link target match, an exact byte match with a new artifact, or an
  explicit operator attestation (`vega install attest`). A self-identification probe was built and
  removed again: it executed, adopted and deleted foreign scripts. Do not bring it back.
- **`vega-post` stays a regular file** (hard link into the generation), not a symlink: the running
  vegad re-executes its own path and the login unit names it.
- **vegad strips `VEGA_PLUGIN_*`** at launch and self-exec: an override applies to the invoking CLI,
  never to the daemon.
- **No herdr-app mod reporter for human input**: a mod sees mouse releases only. Human input comes
  over the API; an OS idle source is .36.
- **The sidebar reports only "viewed"**; vegad decides what that means for waiting state (.26).
- **vegad starters stay in the mods** until the login service is verified on every host (.35).
- **Mail on a Rex host stays in the inbox** (no typed pointer); remote terminal operations on a Rex
  host are refused until .19.5.
- **Delivery probe**: a core NATS publish with `Nats-Expected-Stream: *`, so it is never stored.
  "not ready" for the first 180 s of a vegad is omitted from the verdict, not a failure.
- **API start**: first attempt (3 s retry window) before identity preparation, then a background retry
  every 30 s. A socket that accepts connections is never unlinked.
- **Rex server deployment** belongs to orrery; host changes on callisto or triton need the Slayer's
  word sent to orrery directly. Open question to the Slayer: a separate Rex test server on callisto
  (recommended, after .51).

## Known traps

- **Host load.** Timing tests fail at load averages above about 80; the load often comes from other
  projects. Check `uptime` before a check, run it once, never in a loop. Flake briefs must cap the
  load proof (at most 8 CPU hogs and 4 test copies, below load 50). Uncapped briefs of this session
  drove proteus to load 320 to 420 on 2026-12-16.
- **Still open flake**: .52 (gate cleanup contract test, fixed 70 x 100 ms wait).
- **Large changes on live paths need an independent review sentinel before landing.** It found real
  defects four times (.19.3: six behaviour changes; .29.2: P1 twice; .48: three P2), each time after
  the implementer had reported the change as safe.
- **Contracts**: after an intended help or guide change run `mise run contracts-refresh` and read the
  fixture diff. Plugin guides have a 400 word budget. `scripts/cli-contracts.py` must run on
  Python 3.9 (no `tomllib`); argparse titles differ by Python version and are normalised there.
- **Linux CI is the reference for socket and file timing** (coarse file timestamps: `waiting_test.rs`
  needs its 50 ms gap).
- **Real Rex on proteus**: the CLI is inside `Rex.app` (not on PATH). Read-only calls with
  `REX_AUTOSTART=0` are fine. `rex __internal skill` hangs.
- **A dropped listener can outlive its drop** while a concurrently forked child has not yet called
  exec. Tests must not use a listening socket as a "stale socket" fixture (.46).
- **Install-time relay check** runs while vegad restarts; under load the restart takes about a minute.
  The "not ready" window exists for this; do not turn it into a failure.

## Single binary: order and parallelism

Steps as numbered in `single-binary.md`. Step 1 and 2 are done; the registry is empty.

Order: follow the numbering. It is sorted by coupling: leaf plugins first (3 to 12), then mux (13),
then post with vegad (14), then the plugins that call them (15, 16), then the companions (17 to 24),
then retirement (25).

Can run in parallel (separate packages; the shared files are the registry table, the install package
list and the contract fixtures, so expect small rebase conflicts there):

- Steps 3 to 7 (skills, history, service, ci, bd): independent of each other.
- Steps 8 to 12 (config/project/window, onboard/upgrade, gate, orchestration, notify): independent of
  each other; start after the first registered plugin has run some days on proteus.
- Steps 17 to 24 (companions): independent of each other and of 3 to 12. They change inputs, not
  registration, and several need a vegad API method first (inventory for 17 and 23, session ownership
  for 20, mail for 21). They can start now where the API already serves the input.

Must be serial, each as its own switch with an independent review:

- 13 (mux): worktree hooks and remote argv are live paths on every host.
- 14 (post and vegad into the core): the daemon generation changes; needs old/new handoff
  compatibility staged one release earlier, and a quiet point for rollback.
- 15 and 16 only after 14.
- 25 last, after every host ran the converted generation and a rollback was exercised once.

Per step: one bead, contract fixtures unchanged unless the step says so, `vega install plan` on
proteus before the install, one host for a day, then the others. Keep at most three sentinels.

## Other open beads under the epic

- .7 (vegad on rhea drops CI watches for unresolvable panes), .12 (herdr-app leftovers): not touched
  by this session since the plan of 2026-12-14.
- .15 (drop `spawn --at` split): needs the Slayer's word.
- .28 (remove direct hc calls from the mods): after the read model ran some days.
- .30 (Windows named pipe), .22 (web UI), .36 (OS idle input), .38 (terminal attach API): not started.
