# One vega binary with PATH plugins

## Approved rubric

> Built-in plugin if at least one holds: (1) needs vega state in-process (mux, registry, post); (2) runs in the vegad tick; (3) is pointless without vega.
> Own CLI if at least one holds: (4) useful without vega, for the Slayer or others; (5) wraps a foreign tool; (6) heavy dependencies or its own release rhythm. On conflict 4-6 win; the own CLI gets its input by env or the vegad API (janitor is the model).

> Agent view: commands, flags, guides and exit codes do not change; built-in only replaces the exec of vega-<name> by a call inside the binary.

**Proposed Unix split: 14 built-in plugin packages, eight own CLIs, zero shims under `plugins/`.** Config and onboard contribute three additional command names. One image runs the umbrella, its 17 built-in names and vegad. The eight companion programs remain discoverable as `vega-<name>`. An independent author can provide one in any language. The extension interface is a process with argv and streams. There is no library loader or WASM runtime.

This follows the Slayer's December 14 direction. One vegad per host owns live state. Mux backends sit below it. UIs and foreign plugins consume its API. Putting code in the same image does not put separate invocations in the same address space. A CLI still needs a client to read daemon-owned memory. Packaging can ship before the API or Rex. Keep today's supported transports until the corresponding API operations exist. Keep Uber.

## Inventory at `827b9c0b`

Each row describes today's state access, the related work in **Unix** vegad, the significant dependencies and the reason for the proposed boundary. “Worker” includes a scheduled thread. “Handler” runs on a request. Neither implies vegad launches the CLI. Dependencies are incremental to the common host stack. For example, `vega-herdr` already pulls bundled SQLite on Unix, and post already uses Tokio, NATS, TLS and age. Calling git as an implementation detail does not make every project command a git wrapper.

| Package | Proposed form | In-process state today | In vegad today | Dependency and standalone evidence |
|---|---|---|---|---|
| bd | Built-in | Project registration, sync locks/status and credential store | Beads sync worker via `vega-bd-sync` | `main.rs::init` provisions a clone for vegad using bd/Dolt. Its public operation is Vega sync administration. The pass-through `bd` is a different program. |
| browser | Own CLI | Session owners, pane identity, local profiles | None | Chromium, agent-browser, CDP/WebSocket, HTTP and SQLite. Named browser sessions work independently. See `src/lib.rs`. |
| capacity | Own CLI | Reset ledger and shared headroom calculations | Capacity metrics worker reads samples | Wraps token-burn for usage and health. The Slayer can inspect subscriptions without a pane. Keep the small shared reader for spawn and status. See `src/health.rs`. |
| ci | Built-in | Watch store, target pane and relay state | CI watch poller via `vega-ci-watch` | Forge adapters use gh/tea. The product is one host poller that mails a verdict to a Vega recipient. See `src/main.rs::watch`. |
| config | Built-in | Project identity, windows, host settings and install evidence | No config CLI or apply loop | TOML, registry and shared theme code. Probes and external tools serve Vega's config units. Includes `project` and `window`. See `src/lib.rs`. |
| deploy | Own CLI | Saved machines, paused hosts, deployment history | None | Wraps SSH, git and the remote installer. Its payload is Vega-specific. Keep fleet rollout and its external toolchain off the daemon path. See `src/main.rs::remote_command`. |
| gate | Built-in | Mux identity, review records, diffs and transcripts | Reads waiting authors and runs bounded GC | Git/bd are backends. Reviewer lifecycle requires Vega's panes and state. The git shim already calls the gate library. See `src/start.rs`. |
| history | Built-in | Local publication evidence and the Vega history stream | Post publishes outbox events. The viewer CLI never runs | Viewer uses the already shared NATS/Tokio stack. Its schema and evidence belong to Vega. Keep the viewer key requirement even inside this image. See `src/lib.rs`. |
| janitor | Own CLI | Checkout index, peer files, live mux inventory and optional secret | Exchanges summaries with peers. No scan CLI | Bundled SQLite, HTTP, git and embeddings. Checkout search is useful offline. See `src/live.rs:11` and `src/search.rs`. |
| lanista | Own CLI | Seat, host and project pins, routes and registry | Catalog worker calls upstream lanista. Request handler uses the host-pin library | Wraps a separately released Python catalog and uv. Keep the pin resolver usable by mux. See `src/lib.rs` and `plugins/post/src/catalog.rs:196`. |
| mux | Built-in | Terminal identity, parent, modes, spawn records and registry | Inventory and event workers use the mux backend | Unix uses transcript and lanista pin libraries. Spawn and messaging implement Vega's mux interface. See `src/hc_spawn.rs`. |
| notify | Built-in | Notes, receipts, seat and registry | Delivery worker links the library. Remote updates invoke the CLI | Shared Tokio/registry plus OS notification adapters. Delivery and settlement use Vega state. See `src/lib.rs::Round`. |
| onboard | Built-in | Install record, changelog cursor and config plan | Upstream worker calls the upgrade library | Reuses config. Onboarding and upgrading have no separate product. Includes `upgrade`. See `src/lib.rs`. |
| orchestration | Built-in | Waits, ownership proofs, gather state, watches and registry | Request handler launches `remote-update` | Shared NATS/Tokio. Waits belong to Vega actors and projects. See `src/update.rs::apply`. |
| post | Built-in | Delivery, broker identities, registry, supervisor and lock | Hosts the relay loop and workers | NATS/JetStream, Tokio, keys and HTTP are core costs. Mail routing and handoff need the host hub. See `src/unix.rs::Carry`. |
| review | Own CLI | Browser sessions, reviewer pane, tool mail | None | CDP, WebSocket and browser library move with Chrome. The overlay is useful for reviewing a web page. Mail is its Vega integration. See `src/main.rs::review_browser`. |
| secrets | Own CLI | Manifest and per-host age identity | Jobs use the shared secret store, e.g. catalog fetch. No secrets CLI | age, password input and 1Password. Scoped injection and direnv work for non-Vega tools. See `crates/vega-secrets`. |
| service | Built-in | Host/project identity and per-port registration | None. The panel scans on refresh | `src/main.rs` ships the panel's own Python backend. Registration serves the Vega Services panel. Keep Python as a child at the CLI boundary. |
| skills | Built-in | Resolved plugin set and library clone/pins | None | The guide index must work in a core-only install. `skills lib` delegates installs to skills.sh. Keep that external engine behind the existing subcommand. See `src/main.rs::load`. |
| theme | Own CLI | Preferences, live journal, control-host registry | Theme worker calls `vega-theme-sync` | OS probes and third-party TUI adapters. Applying dark/light locally is useful independently. Keep the shared sync engine. See `src/main.rs`. |
| uac | Built-in | Coordinator claims, children, lanes, project records and gates | Reconciles UACs, waiting state and badges. No UAC CLI | Shared registry, transcript/gate dependencies. Adoption, land and questions only make sense for Vega agents. See `src/adoption.rs`, `src/land/live.rs`. |
| uber | Built-in | Singleton claim, captures, brief and audit state | Handles Uber mail and claim state through shared types | Shared NATS, Tokio and transcript code. Uber routes estate-wide decisions. Keep its independently invoked capture hook. See `src/ask.rs`, `src/capture_main.rs`. |

Two corrections to the first guess change the packaging. Capacity wraps a useful foreign source (rules 4 and 5). The plugin in `plugins/bd` is a candidate for the core (rules 1–3). The actual agent shim is in `shims/bd`. Janitor also illustrates a migration dependency: the dispatcher sets `JANITOR_TERMINALS_CMD`, but this checkout's janitor calls `vega_herdr::mux::live(None)` directly. Wire the input before dropping that dependency. Keep unknown terminal coverage distinct from an empty list in cleanup reports.

## Where processes meet today

The inventory is static, on the revision above. The table counts a caller/callee package pair once even when several commands use it. It includes remote argv and shell snippets that actually run. It excludes printed suggestions, fake executables in tests and invocations of upstream tools such as plain `bd` and `lanista`. Paths in this table are relative to `plugins/` unless stated otherwise.

| Caller | Callee and source site | Boundary to keep or change |
|---|---|---|
| config | browser status/install at `config/src/browser.rs:7`. Skills lib sync at `config/src/lib.rs:1183`. Both names are resolved by the config context. | Browser remains external. Call skills directly. |
| deploy | Remote post relay status/start at `deploy/src/main.rs:228,249`, config apply at `deploy/src/main.rs:579`. The same script probes the umbrella version at lines 266, 540 and 570. | Keep the remote process. Invoke the target's installed generation. |
| gate | lanista pin at `gate/src/start.rs:259` parses the model line. | Use the shared pin resolver with the same lane, tier, cwd, timeout and fallback. Keep a CLI client for an independent implementation where needed. |
| mux | config apply hooks at `mux/src/unix.rs:493` via `vega_plugin::run_plugin`. Post send at `mux/src/unix.rs:1003` and the detached hook copy at `mux/src/hook.rs:75`. | Direct config and post operations. Retain the hook's immediate return and independent lifetime. |
| notify | post send --uber at `notify/src/lib.rs:775`, including the tool sender and ten-second deadline. | Inject the mail sender. Keep the distinction between notification and decision mail. |
| post / vegad | gate gc at `post/src/unix.rs:4288`. Fixed notify and orchestration remote-update handlers at `post/src/cmd.rs:24,27`, spawned at line 164. | Use a bounded job and typed handlers. Preserve deadlines, sender validation, response limits and the fixed allowlist. |
| review | browser dev/ab at `review/src/main.rs:412,415,675`, and post send at `review/src/main.rs:1290`. | Browser stays external. Move tool mail to the API when available. Preserve the existing development override during transition. |
| uac | capacity alias via exec at `uac/src/main.rs:200`, mux send at line 1199, post send/ask at 1411 and 1462. Land calls gate check and mux close at `uac/src/land/live.rs:442,590`. | Keep capacity external. Use direct mux, gate and mail operations with the same checkout and target. |
| uber | post send at `uber/src/ask.rs:181` and `uber/src/answer.rs:149`, post ask at `uber/src/brief.rs:63`. The ask path locates its sibling at `uber/src/ask.rs:169`. | Direct mail operations with the same sender, body, timeouts and reply semantics. |

That is **18 distinct fixed cross-package edges** from nine plugin packages. There are also two dispatchers and several necessary process boundaries:

- The umbrella resolves any name at `vega/src/main.rs:44` and executes it at line 68 on Unix. The skills index probes every discovered name except itself with `--skill` at `plugins/skills/src/main.rs:1570`. The former is one dispatch per invocation, the latter up to one child per other name.
- Upgrade invokes **the newly installed** onboard at `plugins/onboard/src/upgrade_main.rs:112`. Both commands belong to onboard. Keep this exec of the new generation.
- Mux sends its own `prepare`, `mode` and `record-spawn` to another host at `plugins/mux/src/hc_spawn.rs:378`, `remote_mode.rs:30` and `remote_spawn.rs:24`. UAC sends `record-adoption` at `plugins/uac/src/adoption.rs:47`. These cannot become local Rust calls.
- Gate starts a detached close helper and emits a reviewer verdict command at `plugins/gate/src/start.rs:347,857`. Review starts its listener at `plugins/review/src/main.rs:532`. Browser launches its own proxy/share/VPN workers in `plugins/browser/src/dev/proxy.rs:75`, `dev/share.rs:182` and `vpn/supervisor.rs:15`. Preserve the lifetime and executable mode of each child.
- The other plugin packages have no fixed outgoing cross-package CLI edge in this audit. In particular, the janitor environment assignment at `vega/src/main.rs:65` alone never runs a command. No production call trace or external checkout was inspected.

### Existing Rust interfaces

Eight plugin packages already have a Cargo library target. These are callable today, independently of how the CLI ships.

| Library (`plugins/<name>/src/lib.rs`) | Exports used or available |
|---|---|
| browser | CDP, Chrome, dev sessions, installation, legacy sessions, marks, owners, pane/process lookup, real tool and session-name/list helpers. Review and the agent-browser shim already link it. |
| config | `Ctx`, `Unit`, `Env`, selection, plan/state/apply/report, ownership checks, evidence, fleet, profiles, window overlay, infra, merge, sources, SSH and herdr-app helpers. Onboard links it. |
| gate | Author, config, git, push decision, record, segments, start, state and verdict modules, process and path helpers. The git shim, UAC and post already link it on Unix. |
| history | Stream name, `Filter`, viewer `connect` and `scan`, failure mapping. Post's viewer tests use it. Its publisher is separate production code. |
| lanista | Host and project pin resolution, routes and seats, `resolve`, `select`, `select_layers`, `effective_model`. Mux resolves tiers and post handles host pin updates. |
| notify | Note/ask type, channel and receipt types, config, seat selection, suppression, delivery rounds, toast/macOS/Uber channels and delivery tests/probes. Post links the router. |
| onboard | Changelog parser, validation, seen cursor, apply decisions, vegad status and `upgrade` (install record and upstream checks). Post's upstream watcher uses it. |
| orchestration | Public `update` module, including caller/coordinator resolution, apply, submit, remote handler and owner validation. The relay still launches the command. |

The remaining 14 have **no plugin library target**: bd, capacity, ci, deploy, janitor, mux, post, review, secrets, service, skills, theme, uac and uber. Several already have reusable domain code under `crates/`, notably `vega-bd-sync`, `vega-ci-watch`, `vega-secrets`, `vega-theme-sync`, `vega-uber-msg`, `vega-registry` and the mux, notes, capacity and state modules of `vega-herdr`. An own CLI can share a small library. Linking a resolver into vegad is no reason to link its installer or CLI parser.

## Registration, calls and guides

Use a compile-time table in the `vega` executable. One entry has a public name, the historical program name, a guide accessor and a command entry point. Keep the table in the umbrella and pass a read-only resolver into skills. This keeps the guide index from depending on the crate that links it. Register `project`, `window` and `upgrade` as first-class names with their own guides. Select native implementations at compile time. Reject duplicate public names in a registry test. A simple Rust interface suffices:

```rust
trait Builtin {
    fn name(&self) -> &'static str;
    fn guide(&self) -> &'static str;
    fn run(&self, cx: &mut CliContext, args: &[OsString]) -> CommandStatus;
}
```

The table references modules or statically linked Rust crates. No ABI is published. The umbrella consumes exactly the first word. Each entry supplies its old program name to its parser, preserves `--` and the original argument bytes, and chooses when it needs UTF-8. Clap entries use fallible parsing with explicit argv. Hand-written parsers keep their existing matching and error order. Preserve the terminal-ownership probe at `vega/src/main.rs:35` on its current invocation path. Help and version should need neither a broker nor a running daemon.

`CliContext` carries input, output, diagnostics, cwd, invocation name and the services that command needs. Use the actual terminal streams at the outer boundary, including TTY checks. Domain functions take typed inputs and return values or existing `Failure` types. For example, UAC adopts by saving lineage and calling mux send. Mux can call the mail sender and distinguish a broker failure from a bad recipient without parsing the printed `sent:` line. The outer UAC command still prints its current partial-success message if the notification fails. Keep formatting, buffering, stdin ownership and status translation at the command boundary.

Put shared operations below the command crates and wire them once at the executable root. For example, post needs notify routing while the notify Uber channel needs a sender. Pass a sender into the channel. Keep the delivery loop above both. This avoids a Cargo dependency cycle. An async operation takes the caller's runtime or an async client. CLI and daemon each establish a runtime at their own entry point. Replace nested `process::exit`, process-wide cwd/env changes, unbounded calls and `exec` before invoking a handler from vegad. A caller that currently can kill a stuck child still needs a deadline and cancellation. Keep an isolated worker process for a job until its deadline really bounds the work.

**Discovery and help.** Bare `vega` shows the sorted union of registered names and executable foreign names, once per name. Enumerating names runs no plugin. `vega skills` uses that same resolver. Read a built-in guide from its accessor. For a foreign or explicitly replaced entry, run the resolved executable with `--skill` and preserve today's five-second default timeout, pipe draining and per-row failure report. `vega skills NAME` prints one guide, including support for the `vega-` prefix. Keep the UAC role excerpt, the Windows-specific guides, the separate library index and the global stub.

Use the current help/version behavior as the compatibility fixture. For example, P1 describes `vega help NAME`, but `vega/src/main.rs:26` sends `help` to the home view. The working plugin reference is `vega NAME --help`. Keep nested help, no-arg views, supported version spellings, the structured removal error for `vega --skill`, and the existing stamped program name. `vega_build::version_line!` uses `CARGO_BIN_NAME` today. Pass the logical entry name when rendering it from the new image. A `bin:` field that identifies the running file will now identify the installed vega image.

Keep the guide and help files with their owners. Embed long texts with `include_str!`. Run `vega_plugin::assert_guide(text, name)` for every public entry. It checks the exact `vega-<name>` frontmatter, the third-person what/when description, a nonempty body and the current 400-word budget. Retain the inline Markdown check. Keep structured data/errors on their existing stream and diagnostic hints on stderr. Preserve success (0), runtime (usually 1), usage (usually 2) and command-specific statuses, including the moved-command helper's missing-target 127. Propagate a foreign process's status, stdio and signals. On Unix, top-level foreign dispatch can still exec. On Windows return the native child exit value without narrowing it to a byte. A nested call waits or captures only as its caller did before. [Agent tooling principles](agent-tooling-principles.md)

**Shims.** Ship the five existing agent-only entries separately: `gh`, `tea`, `git`, `bd`, `agent-browser`. Do not register these basenames as plugins. In particular, `vega bd status` and bare `bd status` have different owners. Keep `shims/activate.sh`, the real-tool lookup, recursion marker and hop limit, original argv/stdout/status and current documented exceptions (watch guard, push gate, sync guard, TTY links and named browser sessions). Reuse the gate and browser libraries from their shims. This keeps the browser stack out of a core-only build and preserves independent shim activation.

## Resolution and explicit overrides

Use one resolver for command dispatch, guide lookup and compatibility entry points. Reserve the existing umbrella controls first. For a command name:

1. If this build registers the name, check its per-name override. Proposed precedence is process environment, then user config, then built-in. Example: `VEGA_PLUGIN_MUX=/absolute/worktree/target/release/vega-mux vega mux --help`. For persistent overrides use a user-owned `[plugins.overrides]` table in `$XDG_CONFIG_HOME/vega/plugins.toml`, with platform config-home fallback. Keys are exact public names. An empty, relative, missing or non-executable target fails explicitly. Never fall back after selecting a broken override.
2. On selection print one diagnostic on **stderr** naming the plugin and resolved executable, including during guide loading. Keep stdout machine-readable. Map each registered name to one documented environment key (uppercase, hyphens become underscores). Execute the absolute path directly with the plugin arguments. Reject the current vega image and all links to it as override targets by file identity. Bound recursive delegation by tracking active names across child dispatch, so a wrapper that calls back into itself fails with an actionable diagnostic.
3. For an unregistered name, find the first executable `vega-<name>` on PATH. Use a single filename component, keep PATH order, and honor PATHEXT on Windows. Do not prepend the current exe's directory as `run_plugin` currently does. Ignore copies/links that identify the core image in this foreign lookup. A miss retains `unknown_plugin` and exit 2, including the existing Windows bd-status exception described below. An unregistered independent CLI needs no config or restart.

A stale `vega-mux` at the front of PATH loses to the registered mux, even for discovery. A worktree override works without replacing the installed file. A CLI-to-CLI delegation made on the user's behalf (such as UAC → mux send) resolves that named command too. The default path calls the typed function. For an override, use a small adapter at that edge to pass the established argv, interpret its existing return contract, and preserve the deadline. Shared primitives such as reading a registry snapshot are not command dispatches. Core daemon ticks and authenticated request handlers bind to compiled services. A sentinel's foreground environment must never redirect another session's daemon jobs. Strip session overrides on daemon launch and self-exec. Daemon development uses an isolated state directory and service instance.

Foreign callers can receive an explicit endpoint or data source through env. Pass no daemon credentials implicitly. Use the versioned vegad API for inventory, project lookup, mail submission and other hub operations as those capabilities land. Keep permissions, offline results and timeouts at each boundary. An unavailable hub must not prevent a standalone janitor scan, local theme selection or browser help. Until the API is ready, keep the current narrow integration or a stable CLI adapter. The single-binary migration need not change wire protocols.

## vegad and upgrades in flight

Expose the worker through a private, fixed mode of the same installed `vega` image. `vega post relay`, `start`, `stop`, `install`, `status --json` and `--once` keep their existing meanings. The foreground entry and detached starter call the same worker implementation. The service manager can start that mode directly. The future login-service change owns start policy. Installing this design must not require restarting a mux backend or reloading a UI.

On Unix, keep the per-host flock, pinned daemon env, state paths, log, readiness and image identity. Capture the **stable installed path** on startup, even when it points into a versioned release directory. Record the running image separately. Compare the stable path with the running inode after the existing settle interval. At a quiet point, write the handoff atomically. Preserve delivery retries and pointers, supervisor state and queued tool mail. Pass the lock fd through exec. Re-exec the stable path with explicit worker argv. Consume the same-PID, fresh handoff once. On save or exec failure keep serving on the old image, restore close-on-exec and log the cause. The existing code is in `plugins/post/src/service.rs:258,326,354` and `plugins/post/src/unix.rs:1653,1689`. [vegad lifecycle](vegad.md)

The **first upgrade** is special. Today's worker watches its original `vega-post` path and replays its arguments after argv[0], normally just `relay`. Publish a working `vega-post` compatibility entry there. Entry detection uses the invoked basename before resolving symlinks. The new image must accept the old argv, lock fd and handoff format. A worker launched through an alias then monitors the stable core path. On rollback to a legacy generation, follow its manifest to the stable `vega-post` entry (not a saved release file) and exec `vega-post relay` with the legacy lock and handoff. Keep the old image and compatible writer format through this bridge. Exercise both directions with a queued pointer. Replacing only a hashed release file would leave the old worker watching an inode that never changes.

Today `scripts/vegad-refresh.sh` can stop/start a worker still stale after its wait. During migration, report a busy running worker as pending, leave its current generation available and retry the handoff at a quiet point. Keep stopped hosts stopped during local install/upgrade. A separate explicit deploy already has its own “start a stopped target” policy. Do not attach this handoff to hc-core or a herdr client lifecycle.

## Install names and compatibility

**Keep compatibility entries.** Make each previously shipped built-in basename resolve directly to its compiled entry. On Unix a relative symlink to `vega` is enough. An invocation as `vega-mux` must select mux before ordinary argv parsing. Reject a `vega-*` invocation basename that has no compiled entry in that image. This also terminates a renamed copy that would otherwise rediscover itself on PATH. Keep the real programs for the eight own CLIs. Keep `vega_uber_capture` as its own hook executable: its name and independent allowlist boundary are deliberate. Never add a public capture subcommand. [Uber capture contract](uber-uac.md)

| Consumer in this checkout | Names to keep working during rollout |
|---|---|
| Installed agent hooks | `plugins/config/src/lib.rs:55,488`, `merge.rs:136` and `claude_plugin.rs:74` select, generate and recognize absolute `vega-mux hook ask-parent` commands for Codex/Claude. Keep the installed path through hook review and mixed sessions. The separate Uber project supplies the Claude capture hook. |
| Installer and refresh scripts | `scripts/install-cli.sh:77,107,144` calls `vega-config apply hooks`, `vega-lanista install` and passes `vega-post` to `scripts/vegad-refresh.sh:17`. The latter runs `relay status/stop/start`. Windows replacement recognizes `vega-post.exe` at `scripts/windows-replace.ps1:8,14`. |
| Loaded herdr-app mods | `config/herdr-app/mods/vega/main.js:111,129,432,490` probes/starts the remote Unix relay, starts and checks the local relay by absolute path, and starts native `vega-post.exe`. Existing loaded JS can outlive an install. The Services mod calls `vega service __forward` for tunnels. The scanner uses `vega-service` as a displayed fallback name (`plugins/service/helper.py`). |
| Remote targets and detached jobs | Old coordinators send `vega-mux prepare/mode/record-spawn` and `vega-uac record-adoption`. The daemon starter, native scheduled task (`plugins/post/windows/relay-task.ps1`), gate closer and generated reviewer instructions keep old exe paths. See the call-site table above. |
| Other installed package callers | Config calls `vega-browser` and `vega-skills`. UAC calls `vega-capacity`. Uber and review call `vega-post`. Review calls `vega-browser`. Post calls `vega-gate`, `vega-notify` and `vega-orchestration`. Upgrade calls `vega-onboard`. Skills probes every public basename. |
| Already on umbrella argv | The browser forwarding scripts in `plugins/browser/forward/` exec `vega browser …`. The direnv helper in `plugins/secrets/direnv/vega.sh` runs `vega secrets run`. `githooks/wt-guard` prints a hint. None needs a new shim or rewritten user config. |

Keep all former public entry names initially, including `vega-project`, `vega-window` and `vega-upgrade`. A repository search cannot establish that an operator's shell scripts or an offline machine have switched. An old binary elsewhere on PATH cannot affect a built-in reached through `vega`. Someone directly invoking that other binary is running a separate installation.

**Publication.** Keep `mise run install` and its clean-tree check stamp, VS Code, skill links and agent-only shim activation. Keep `scripts/install-cli.sh` usable from deploy without mise or a GUI. Build once with the locked release profile. Stage the core, companions, private capture helper, shims and compatibility names in a new generation. Verify version/help, guide resolution, required modes and file identities using that staged prefix. Serialize publication per prefix. Switch a stable pointer by atomic rename on Unix. Public paths, including the shim paths, lead through it. Keep the previous generation until handoff completes and a rollback window expires.

For an existing flat install, first stage a complete working old generation and seed a receipt. Convert each verified managed path to an indirection still selecting the same old program. Only then switch the generation. Update the install record atomically after publication. Journal the previous pointer and pending receipt so a retry can finish or roll back after an interruption. Keep state formats readable by the previous generation. Roll back by restoring the pointer and receipt under the same lock. Read the selected manifest to choose the old worker path and argv, then let a running worker hand off. Never overwrite the bytes of a mapped executable.

Record managed names, target identities/digests, prefix and commit. Replace or retire only a proven owned file/link in that prefix. Without a matching receipt, require exact new-artifact bytes or explicit operator attestation. Never execute an existing prefix file to infer ownership: a printable identity string is forgeable. Historical Cargo metadata alone is insufficient. Leave an unidentifiable file alone and report its path and reason. If it occupies a required compatibility path, leave the old generation active until ownership is resolved. No wildcard deletion on PATH. Carry forward existing retirements (`vega-skill`, `vega-board`, `vega-open`, old `herdr` shim) for proven legacy artifacts. For retired binaries also exclude known managed artifacts from discovery. Unrelated third-party plugins keep working.

`vega upgrade` retains the install-record checkout, clean-tree and fast-forward checks, deploy-managed refusal and existing ancillary steps. Build and verify before activation. Run onboard using the published path so it reports the new changelog. Keep local-only plugin overrides out of deployment evidence and generation selection. [Upgrade flow](upgrade.md)

**Windows.** Build a native core with the current supported subset: post's native client/worker, mux target, UAC's native commands and skills. Ship the standalone secrets CLI. Use `scripts/windows-packages.json` as the build/CI allowlist. Keep platform dependencies under target cfg, including Unix-only service and gate code. Preserve the current unsupported bd status/text/JSON result when the command is absent. Continue PATH/PATHEXT discovery for foreign names. Test mixed-case executable suffixes and paths with spaces.

Use native `.exe` compatibility entries where old coordinators or tasks name them. Stage hard links to the new image on the same volume, or verified copies if links are unavailable. Replace each generation's entries together under the installer lock. Use the staged/old rename and recovery journal for stable paths where an atomic directory switch is unavailable. Each intermediate path must accept both generations' argv. An executable in use may keep the old image mapped. Retain it until release. Windows has no POSIX exec handoff. Preserve the current worker identity/status/stop protocol, persisted delivery state, scheduled-task readiness handshake and current-user scope. Restart only a worker verified as running from this installation. If an old foreground worker lacks the stop protocol, keep it and report the existing manual step. Do not change core autostart registration. [Windows worker](vegad-windows.md)

## Build and size budget

Step 1 baseline at `e0e068ed` (2026-12-14): proteus, Apple M5 Max,
`aarch64-apple-darwin`, rustc 1.94.1. The worktree had no `target/` directory.
Ran `/usr/bin/time -p nice -n 10 mise run build`, then the same command with
no source changes. The shared sccache and downloaded dependencies were available;
this is a clean **local target**, not a cold compiler-cache benchmark. Cargo used
16 jobs, release opt-level 3, stripping and no LTO. `CARGO_INCREMENTAL=0` in this
worktree; “incremental” below means reuse of the existing target, not rustc's
incremental compilation mode. Other host workloads were not controlled.

| Quantity | Current measurement | Proposed target (estimate) |
|---|---:|---:|
| Clean local target, full release build, wall clock | 98.46 s | 40–65 s on the same host/cache conditions |
| No-change repeat, wall clock | 0.57 s | 0.3–1 s |
| Existing target after touching `vega/src/api.rs`, wall clock | 4.31 s | Measure after each conversion |
| Umbrella executable | 1,815,536 B (1.73 MiB) | 22–32 MiB including built-ins and vegad |
| Full Unix executable set, logical file bytes | 136,016,432 B (129.72 MiB) | About 65–75 MiB before retaining a rollback generation |

The earlier `827b9c0b` baseline was 50.76 s / 0.44 s and 131,198,992 B.
These are host/cache observations, not enforced time limits. Counted the 33
executable regular files directly under `target/release/`, excluding libraries,
deps and dSYMs: the umbrella, 26 `vega-*` programs, five shims and the separate
capture hook. TUI is new and remains a separate binary. `vega api` is now built
into the umbrella. Windows copies, debug files, rollback generations, downloaded
browsers and upstream tools are outside this budget. Logical bytes count a
symlink target once.

| Shipped executable | Release bytes |
|---|---:|
| `agent-browser` | 3,771,488 |
| `bd` | 2,500,464 |
| `gh` | 423,712 |
| `git` | 1,884,208 |
| `tea` | 423,616 |
| `vega` | 1,815,536 |
| `vega-bd` | 2,328,512 |
| `vega-browser` | 6,554,320 |
| `vega-capacity` | 993,920 |
| `vega-ci` | 2,418,624 |
| `vega-config` | 8,141,264 |
| `vega-deploy` | 2,082,432 |
| `vega-gate` | 1,900,832 |
| `vega-history` | 4,273,968 |
| `vega-janitor` | 6,632,544 |
| `vega-lanista` | 7,929,856 |
| `vega-mux` | 8,309,888 |
| `vega-notify` | 7,396,736 |
| `vega-onboard` | 2,836,192 |
| `vega-orchestration` | 9,342,400 |
| `vega-post` | 18,571,488 |
| `vega-project` | 1,155,856 |
| `vega-review` | 2,524,480 |
| `vega-secrets` | 1,905,424 |
| `vega-service` | 743,600 |
| `vega-skills` | 779,920 |
| `vega-theme` | 6,296,864 |
| `vega-tui` | 1,080,272 |
| `vega-uac` | 8,221,440 |
| `vega-uber` | 7,485,216 |
| `vega-upgrade` | 1,119,056 |
| `vega-window` | 2,729,504 |
| `vega_uber_capture` | 1,442,800 |

Fewer links can shorten a full build. A change to a small built-in will relink a larger core. Cache hits, linker parallelism and shared code elimination dominate these rough ranges. Repeat the two measurements on the same profile after each conversion. Also time a touched single module and compare core-only, complete and previous-generation rollback sizes. No target binary was built for these estimates.

## Step 1 contract fixtures and receipt

`nice -n 10 mise run check` runs `scripts/cli-contracts.py`. It discovers the
workspace's executable `vega-*` targets through Cargo metadata and captures each
one directly and through `vega NAME`. It also covers the umbrella and built-in
`vega api`. Each JSON file in `tests/cli-contracts/` records argv, exit status,
stdout and stderr for help, guide, version, unknown command and bad flag. Current
behavior is the contract, including existing errors or empty stderr.

To refresh deliberately, run **`nice -n 10 mise run contracts-refresh`** and review
the fixture diff. Both comparison and refresh build the debug workspace first, offline with the
locked dependencies already fetched by the normal build.
`--bin-dir target/release` can compare an existing release build with the same
fixtures. The harness clears inherited session variables, uses scratch HOME/XDG
and cwd, and exposes only the tested programs and Python (service's embedded
backend) on PATH. It needs no daemon, hc core, broker or network. A ten-second
per-invocation deadline catches accidental blocking. Non-TTY streams, disabled
color, `TERM=dumb` and width 80 fix terminal presentation. Only executable/root/
scratch paths and the version build stamp are normalized; program names,
argument errors, streams and statuses remain visible.

The receipt lives beside the existing install record at
`$XDG_STATE_HOME/vega/install-receipt.json` (default
`~/.local/state/vega/install-receipt.json`). Schema 1 records the installation
prefix, commit, absolute paths, kinds and per-file revision, with SHA-256 for
regular files and the literal target for links. `scripts/install-cli.sh` writes
it atomically after portable files and `install.json` are installed, before
health checks. It needs no previous receipt. `mise run install` appends the
workstation wrapper/config and located VS Code extension files after its
ancillary steps. The optional writer uses Python 3.9+ and its built-in hashlib;
it needs no external hash tool. `scripts/install-receipt.sh` prints one stderr
note and continues if Python is absent or the writer fails (including an
unwritable state directory). Receipt failures never change the install status.
The old `install.json` format and all public paths stay as before. No resolver,
cleanup or retirement reads this receipt.

The receipt covers direct binaries (including optional Cargo packages), shims,
activation, git hooks, direnv, lanista seats, skill links/forwarders and the local Claude
marketplace. Shared agent/git/editor configs are marked `shared-config`;
recording their hash does not claim the user's keys. External package managers
(uv and Claude's registration/cache) retain ownership of their own outputs.
The receipt is evidence only: later steps must validate ownership before
replacing or removing anything, including recorded shared files. The portable
installer's existing retirements and health/refresh policy are unchanged.
Scratch installer tests exercise a pre-receipt host, repeated install, build
failure, custom XDG dirs, paths with spaces, shim placement, link targets,
workstation append and an unrelated executable that must survive.

## Step 2 implementation and operator review

This changes the Unix installation layout. It must not land before the Slayer
approves the switch. No plugin becomes a built-in in this step. The compile-time
registry in `vega/src/resolver.rs` is empty; API and the new install administration
entry are reserved umbrella controls. The existing contract fixtures stay unchanged.
`vega install --help` embeds the operator page at `vega/help/install.md`.

Overrides apply to foreign names too, so developers can use and test them before
the first registration. Environment wins over `[plugins.overrides]` in
`$XDG_CONFIG_HOME/vega/plugins.toml`, then the registry, then PATH. A selected bad
override fails without fallback. Selection prints one stderr diagnostic, including
`vega NAME --skill`. The environment key is `VEGA_PLUGIN_<UPPERCASE_NAME>`, with
hyphens replaced by underscores. `VEGA_INTERNAL_PLUGIN_STACK` bounds recursive
wrapper delegation. File identity rejects self-links and hard links to the core.
Foreign search skips those entries and continues in PATH order. The registry
also owns historical parser names, guide accessors and command functions.
Skills index integration is step 3; its standalone executable is unchanged here.
Installed cores consult the selection receipt for registered names: a rollback
executes that name's previous real executable or previous core image, without a
developer-override diagnostic. Selecting this core invokes its compiled entry.
Worktree cores use their own registry unless explicitly overridden. Publication
maps registered compatibility names to the staged core artifact, so later
registrations inherit the same basename and rollback behavior without extra copies.
Basename dispatch accepts registered names only. With the empty registry a renamed
or linked `vega-NAME` core fails with `unknown_entry`; all installed compatibility
names still select their real legacy executables.

The before/after tree, using default XDG paths, is:

```text
before:
~/.local/bin/{vega,vega-mux,vega-post,...}                 regular executables
~/.local/share/vega/shims/bin/{git,bd,gh,tea,agent-browser} regular executables

after:
~/.local/bin/vega      -> ~/.local/share/vega/install/current/vega
~/.local/bin/vega-mux  -> ~/.local/share/vega/install/current/vega-mux
~/.local/bin/vega-post                                    regular executable
  (hard link to generations/<id>/vega-post, or verified copy across filesystems)
~/.local/share/vega/shims/bin/git -> .../install/current/shims/git
~/.local/share/vega/shims/activate.sh                     same path and activation
~/.local/share/vega/install.lock                         prefix-wide lock
~/.local/share/vega/install/
  current -> selections/<selection-id>
  journal.json                                         only during publication
  generations/<build-id>/{vega,vega-mux,vega-post,...,shims/git,...}
  generations/legacy-<id>/{previous flat executables,...}
  selections/<selection-id>/receipt.json                targets, hashes, revisions
  selections/<selection-id>/vega-mux -> .../generations/<build-id>/vega-mux
  selections/<selection-id>/shims/git -> .../generations/<build-id>/shims/git
```

Only absolute, nonempty XDG base directories are accepted; invalid values use
the defaults under an absolute HOME. Developer override paths must be absolute.
`XDG_DATA_HOME` relocates `vega/install`; public executable and shim paths stay
fixed. The prefix lock stays under `~/.local/share/vega` even with custom XDG,
so installers with different environments serialize changes to the same prefix.
Each immutable selection records current entries, per-name predecessors, the
previous whole-install snapshot, and current/previous `install.json` records.
Its receipt is authoritative for generation selection. The Python receipt from
step 1 remains optional evidence for ancillary files and the latest install;
it is not rewritten by a rollback. Selected artifact hashes and revisions live
in the selection receipt. No new Python requirement is added to installation.

The portable script builds once, then invokes that newly built umbrella's
private `install publish` operation. It verifies ownership before replacement,
copies immutable artifacts, checks modes and SHA-256, and probes version/help/
guide in scratch HOME/XDG with five-second deadlines. Shims are not executed by
the probes. Service help is skipped if its existing Python runtime is absent.
A first migration saves verified flat files into a legacy generation and seeds
the old selection before public files become indirections. Each conversion still
selects the old bytes until the atomic current-pointer switch. **vega-post is the
exception:** `ls -l ~/.local/bin/vega-post` shows a regular executable with no arrow,
normally with link count two. Other public names and all shims show symlinks.
After switching current, publication atomically replaces this one public file with
a hard link to its selected artifact. Across filesystems it uses a verified copy
to a fresh inode. It never unlinks the old public entry first. This refinement was
approved during implementation: pre-step-2 daemons use canonical `current_exe` and
would watch an immutable generation forever if rollback launched them through a
symlink. Keeping the public inode path preserves their watcher in both directions.
Receipts must match the present hash/link target. Other ownership evidence is an
exact match to the new artifact or explicit operator attestation. There is no
self-identification probe: the installer never executes an existing file to infer
ownership. Cargo's historical package/bin list and printable version strings prove
nothing about present bytes. A required unowned or changed path blocks publication
before staging and is preserved. Retired `vega-skill`, `vega-board`, `vega-open`
and the old herdr shim are removed only with matching receipt evidence; unproven
paths stay and are reported. A host that never runs this installer keeps its layout.

`vega install plan --artifacts <list>` reads publication inputs without creating
files, taking the install lock, recovering a journal or executing installed programs.
Public paths and all five shims show receipt/hash/link evidence, exact-byte evidence
or unowned status, plus the intended action. Unowned required paths definitively
stop publication. Only pending journal recovery makes its result undetermined.
Staging smoke tests remain outside this preview and run only on new artifacts
copied into the new generation, after the existing-path ownership preflight.

Flat hosts without receipts stop at every existing vega file differing from the
new artifacts, including all public executables, five shims and capture hook.
install.json alone proves no present file hash. The normal migration first installs
a build from before this step: builds since 7742ca78 write receipts when the optional
Python writer succeeds. The reviewed fallback is operator attestation. Blocked
publication prints every collision and the filled-in command using the running
newer core, `vega install attest --reviewed <name>...`. Attestation hashes the
reviewed regular executables without executing or changing them. For the entire
artifact set, `vega install attest --reviewed-all --artifacts <list>` lists physical
paths and hashes without writing; repeating it with `--yes` records all present
regular executables in that set, without typing 33 names. Symlinks, special files
and nonexecutables are excluded from the bulk set and refused by named review.
Other receipt entries are preserved. Receipt writes serialize under the prefix lock.

Public bin and shim directories are physically resolved once. A symlink in either
directory or an ancestor inside the prefix refuses attestation and publication,
with the resolved physical directory in the error. An operator can explicitly
consent with `--allow-physical <that-exact-absolute-directory>`, repeated for both
directories if necessary. This flag is needed on each operation, including plan,
rollback and recovery; attestation does not store a standing waiver. Attestation
receipts record physical file paths and selection receipts record both physical
public directories. All public file opens, identities, legacy copies, symlinks,
atomic replacements and retirements are relative to pinned directory descriptors.
Physical paths are opened component by component with no-follow semantics; a
symlink swap during opening fails, and later ancestor swaps cannot redirect the
operation. Leaf symlinks remain ineligible for attestation even with this flag.
No automatic trust comes from Cargo metadata or the old install record.

The durable journal records old/new selections and expected public-file identities
before conversion. Retry finishes publication after validating the entire pending
generation and public paths again. `vega install recover` does the same without a
build. Recovery accepts both sides of the atomic switch, including a switched
current with the previous public vega-post inode still in place. Missing/changed artifacts
or an operator-modified public path leave the journal in place with an actionable
error. After a successful switch, `install.json` is atomically restored or updated.
`vega install rollback --all` can instead abort a pending publication, including
one with missing new artifacts. It verifies the old snapshot and public ownership,
then journals restoration of the previous install and removes only proven newly
introduced public paths. It does not need to activate the broken build first.
Artifacts stay for seven days, with at least three recent generations; current,
per-name previous, previous whole-install and recorded worker images remain pinned.
Collection runs after successful publication. Old/malformed worker evidence defers
it. A hard-linked worker records the immutable selected image separately from the
public watch path. A cross-filesystem copied worker conservatively defers collection
when its image cannot be identified. Small selection receipts remain
as an audit journal; they are not all retained rollback targets.

Exact rollback commands:

```sh
vega install rollback mux         # also accepts vega-mux
vega install rollback shims/git   # one shim; bare bd still means the plugin
vega install rollback vega        # umbrella alone
vega install rollback --all       # core, plugins, capture helper and shims
vega install recover              # finish an interrupted publication
```

A full rollback uses the previous install snapshot even after a one-name rollback.
Names without any predecessor stay usable. Rollback restores the old dispatcher
and executables through the stable links; it does not flatten paths again. This
is a deliberate refinement of proposed bead 2: flattening would discard the
indirection needed for future mixed generations. If the restored umbrella predates
`vega install`, use the saved newer `generations/<id>/vega install ...` or reinstall
to administer generations again. Installed help also gives a manual rescue without
any vega binary: select an intact selections/<id> with current, restore public
links through current, and replace the regular vega-post from that receipt's
artifact (hard link or copy). Keep the journal for later reconciliation; manual
rescue does not restore install.json. A repeated one-name rollback swaps that name's
current and predecessor; full rollback swaps whole-install snapshots.

The legacy daemon watches exactly its historical path on a flat host. In a
generation it keeps watching `~/.local/bin/vega-post`, records its immutable running image
separately, and re-execs the stable entry after the existing quiet/settle checks.
The image identity and watch baseline are captured at process start, before
command parsing or any daemon-lock wait, and carried into the watcher. Linux
uses the mapped /proc/self/exe inode. Platforms with only pathname evidence mark
it uncertain and defer generation collection, keeping both image candidates.
A replacement during the lock wait still differs from the startup watch baseline.
Detached start and newly generated login
units use the stable entry too. Existing units already pin that public flat path:
**no service-unit reinstall is needed**. Tests use an actual exec with the lock FD,
same PID and a queued pointer surviving even after the old image file is removed.
Refresh now waits and reports running/installed versions when activation is pending;
it never forces a restart or starts a stopped worker. Shell `VEGA_PLUGIN_*` and
the recursion stack are stripped on detached launch and self-exec. Any future
daemon-job override needs explicit daemon configuration, never the launching
shell's environment. Compiled worker binding remains part of the post conversion.

Operational risks: disk usage includes all programs for seven days and can grow
when a worker stays pinned or its evidence is stale. An interrupted install can
leave a safe mixture of old flat paths and links until recovery; the generation
switch and `install.json` update are separate journaled writes. Ancillary hooks,
config, skills, editor extensions and state-schema changes are not transactional
with the executable switch and are not undone by rollback. A busy daemon can run
older code indefinitely while CLI commands use the new build. The unchanged health
check can return nonzero while that version difference is pending. Unidentified
files on older hosts require ownership review before upgrading. Every pre-receipt file needs a matching receipt, an exact new-artifact match or
operator attestation. Redirected public directories need explicit physical-path
consent on each operation. Unproven human links stay; required-name collisions
stop before publication. External code that
canonicalizes a public executable can cache a generation path and must not assume
that path lives forever. Changing HOME/XDG changes installation identity. No
Windows generation layout ships in this step; its native installer stays intact.
Live upgrades, service managers and external hooks were not exercised on this host.

## How to register a built-in

1. In `plugins/<name>/src/lib.rs`, expose a guide accessor and a command accepting
   the logical program name and the remaining `Vec<OsString>`. Return `ExitCode`.
   Use `env!("VEGA_VERSION")` with that program name, and keep help and guide files
   with the plugin. Retain the old Cargo binary as a thin adapter for contracts
   and native builds (see `plugins/skills/src/bin/vega-skills.rs`).
2. Add the library path dependency to `vega/Cargo.toml` (target-specific where
   needed) and update `Cargo.lock`. Append a `Builtin` to `REGISTRY` in
   `vega/src/resolver.rs` for each public name. Set `name`, `program` (`vega-<name>`),
   `guide` and `run`. A leaf can use `run: |program, args, _| plugin::run(program, args)`.
   Skills uses the third argument for read-only access to the same resolver.
3. Drop the standalone package from `pkgs` in `scripts/install-cli.sh` once all
   its programs are covered. Keep packages with separate helpers such as capture.
   The generation manifest in `vega/src/generations.rs` needs no second name list.
   `artifact_sources` adds every registered program and `Store::publish` selects
   the staged core for it. Public links go through `current/<program>` to the
   selected artifact. The receipt retains the previous artifact for rollback.
4. The registry test in `vega/src/resolver.rs` checks uniqueness, program names
   and `vega_plugin::assert_guide`. Cover guide lookup in `vega/tests/resolver.rs`
   and both invocation forms, overrides and rollback in `vega/tests/generations.rs`
   using its temporary `Host`. Keep standalone plugin tests. Compare the direct
   and umbrella contracts in `tests/cli-contracts/` with `nice -n 10 mise run check`.

## Test layout

- Keep domain tests beside the crate or module. Keep standalone CLI subprocess tests and the five shim suites. Use temporary HOME/XDG directories, fake tools, fixture muxes and local test brokers. Keep byte-level stdout, stderr, status, stdin and no-args/invalid-args assertions at the outer boundary.
- Add umbrella integration cases for each registered name. During conversion run the same fixtures through the existing executable, the new `vega NAME` and its compatibility basename. Compare help, nested help, version name, guide, JSON/text, forwarded argv and exit status. Normalize only the recorded executable path and build stamp. Move `CARGO_BIN_EXE_vega-*` consumers to this harness before retiring the target.
- Test the resolver with a foreign program before and after a duplicate on PATH, a stale same-name built-in, an explicit worktree override, broken override, self-link, nested override, unknown name, missing guide and slow guide. Assert the selected guide matches the selected implementation. Allow the override diagnostic only on stderr.
- Test remote handlers with authorized and denied sender fixtures, queues with a failing/busy job, and process lifetime for hook copies. Exercise isolated old → new → old daemon handoffs with mail pending, a disconnected broker, a failed exec, a duplicate start and a stopped worker. Assert the lock, pending delivery, status and old/new argv still work.
- Exercise interrupted/repeated installs under a temporary prefix. Cover an active old worker, a pre-receipt flat install, a user-supplied executable and an already loaded old mod. Preserve the native package CI lanes, `target-only`/`client-only` fixtures, PowerShell replacement and scheduled-worker tests. Do a real Windows CI run before publishing the Windows generation.
- Keep `nice -n 10 mise run check` as the per-step repository check. The implementation beads should include staged install, parity and rollback fixtures relevant to their change. A source build or an in-process unit test alone cannot check a mixed-version host.

## Proposed beads under [vega-105f](vega-bead:vega-105f)

Each numbered item is a proposed title and one change. Land and release each independently. Keep the legacy executable in the previous generation during every conversion. A one-command rollback for a built-in means pointing **that name** at the previous generation's real executable by absolute path. A full rollback selects the old generation. Keep developer overrides separate from normal release selection. Run mixed-generation fixtures before publishing. Exercise the new image in a temporary prefix first. No step requires stopping hc-core, typing into a terminal, or reloading a live UI.

1. **Record CLI contracts and install ownership** — capture fixtures, executable receipts and build baselines. Roll back by continuing to read the old install record.
2. **Stage generations and add the registry resolver** — ship an empty registry, foreign dispatch, overrides and basename tests while the legacy executables still serve all names. Roll back by restoring the old dispatcher and flat paths from the generation journal.
3. **Register skills** — read guides from the registry or PATH and preserve the library commands. Roll back skills to the previous executable.
4. **Register history** — move the viewer/status parser onto the existing reader library. Roll back history alone.
5. **Register service** — pass argv, identity, streams and status to the Python backend through a child. Roll back service alone.
6. **Register ci** — reuse the watch store and forge adapters. Roll back ci alone with the same watch records.
7. **Register bd sync administration** — reuse provisioning and sync state, including the native status fallback. Roll back the plugin while the bare bd shim keeps its path.
8. **Register config, project and window** — move one package with its three existing entry points. Keep hook paths and foreign browser calls valid. Roll back its three names to the same previous generation.
9. **Register onboard and upgrade** — retain install records and run the new generation's onboard after upgrade. Roll back the two names together.
10. **Register gate** — reuse its library and preserve detached reviewer paths and time bounds. Roll back gate while the git shim retains its compiled integration.
11. **Register orchestration** — expose the typed remote update alongside its existing CLI form. Roll back orchestration. The old relay can still invoke its compatibility entry.
12. **Register notify** — inject a sender and expose its typed update handler. Roll back notify while the previous delivery library remains usable.
13. **Register mux** — preserve worktree hooks, remote target argv and model resolution. Use a legacy post adapter until post lands. Roll back mux, including its hook entry.
14. **Register post and move vegad into the core** — convert the two fixed handlers, local mail calls and worker start/re-exec. Stage old/new handoff compatibility before activating. Roll back the whole daemon generation at a quiet point.
15. **Register uac** — convert local mux/post/gate calls and keep the external capacity alias. Roll back uac alone.
16. **Register uber** — use direct post calls and keep capture separately invocable. Roll back uber alone with the same capture records.
17. **Move janitor inventory to an independent input** — consume a versioned API or injected inventory and preserve unknown coverage. Roll back to the existing executable and inventory source.
18. **Decouple capacity inputs** — keep the token-burn CLI boundary and shared sample/ledger representation. Roll back its companion to the previous version.
19. **Decouple lanista inputs** — separate the shared resolver/host-pin contract from catalog administration. Roll back the companion and keep old pin schemas readable.
20. **Decouple browser inputs** — pass session ownership through the API or explicit context. Roll back browser together with its matched agent-browser shim.
21. **Decouple review mail** — retain CDP and independent listener lifetime, with API mail and the existing CLI adapter during rollout. Roll back review alone.
22. **Decouple secrets inputs** — ship the CLI separately with existing direnv behavior and library store. Roll back secrets alone.
23. **Decouple deploy inventory** — use a supported host inventory input and leave target-side install in the SSH process. Roll back deploy alone.
24. **Decouple theme inputs** — keep local OS/TUI adapters and exchange control-host state through the hub. Roll back the CLI with the previous sync format.
25. **Retire legacy build targets and surplus owned files** — stop shipping duplicate implementations after parity and rollback tests pass. Retain compatibility names and the last usable generation. Roll back by republishing the saved manifest and artifacts.

The own-CLI steps can land as their API capabilities become available. They need no bulk conversion. A pre-API release keeps its working adapter. Windows entries move with the corresponding package only when the native subset and replacement tests pass.

## Decisions

The Slayer approved every recommendation below on 2026-12-14. The migration starts after the vegad API exists.

| Question | Recommendation |
|---|---|
| Ship companions by default, or make users install them individually? | Keep all eight in the normal Unix install. Offer a core-only build for constrained hosts. Agent commands stay available after an ordinary upgrade. |
| How long should compatibility names live? | Keep the cheap links for every former built-in on supported platforms. Remove a name only after auditing external hooks and the oldest supported remote peer. |
| Should a developer override affect a running daemon? | Scope it to the invoking CLI, guides and its named delegations. Use a separate instance for daemon experiments. Keep ordinary worker handoff tied to the installed generation. |
| If a busy worker misses the installer's refresh window, should install force a restart? | Report pending activation and the running/installed versions. Defer retirement of the old generation until quiet handoff succeeds. Leave a forced restart to the operator. |
| Should an own CLI lose its shared library at the same time? | Keep small domain APIs for pins, theme sync, capacity and secrets. Move live hub access behind the vegad API incrementally. This avoids turning a direct read into a CLI exec. |
| Fold the tool shims and capture hook into the core too? | Keep their separate install paths and binaries. This preserves current activation, capture permissions and the independent browser release. |

**Verification limits.** The inventory, call sites, platform branches and installers were checked against this checkout. Only the current macOS release build and repository check were run. The proposed dispatcher, API adapters, target times/sizes, Windows replacement, live daemon handoff and hooks outside this repository have not been verified. 
