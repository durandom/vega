# Agent statusline: low-overhead statusline across claude, agy, pi and codex

Status: approved by the Slayer on 2026-12-16 (vega-s40nh); implemented in vega-m7q6m
Date: 2026-12-16
Bead: vega-s40nh
Builds on: [config.md](config.md), [vegad-api.md](vegad-api.md), [single-binary.md](single-binary.md), [theme-symbols.md](theme-symbols.md)

## Goal

Replace today's high-overhead `ccstatusline`-via-Bun setup in Claude Code with one low-overhead statusline
design managed by `vega config` across **Claude Code**, **Antigravity CLI (`agy`)**, **Pi**, and **Codex**.
Show what the human actually needs inside a pane — model, reasoning effort, visual context fill (`%` and window
size), git branch/state, and vega lineage/attention (`bead`, `parent`, unread mail, UAC badges) — with near-zero
CPU and zero child processes per refresh.

## Problem and measured baseline

### Current Claude Code setup on `proteus`

`~/.claude/settings.json` (lines 160–164, with `$HOME` collapsed to `~`) configures:

```json
"statusLine": {
  "type": "command",
  "command": "~/.bun/bin/bun run ~/.bun/install/global/node_modules/ccstatusline/dist/ccstatusline.js",
  "padding": 0
}
```

Inspection of the installed package (`ccstatusline@2.2.28`) and `~/.config/ccstatusline/settings.json` shows
four compounding costs on **every** refresh of **every** Claude session:

1. **Bundle startup and evaluation:** `dist/ccstatusline.js` is a **3.1 MiB (`80,952`-line)** bundle pulling in
   React `19.2.8`, `react-dom` `19.2.8`, Ink `6.2.0`, Zod `4.0.17`, and Chalk `5.5.0`, parsed and evaluated in a
   fresh `bun` process on every call.
2. **Subprocess fan-out for terminal width:** `~/.config/ccstatusline/settings.json` uses two `flex-separator`
   widgets. `getTerminalWidth()` (`dist/ccstatusline.js:53325–53365`) spawns `/bin/sh` to run `ps -o tty=`,
   then `stty -F /dev/ttys… size | awk '{print $2}'` (fails on macOS because `-F` is GNU/Linux), and then
   `stty -f /dev/ttys… size | awk '{print $2}'` — three shells and five child processes just to learn `ws_col`.
3. **Custom helper and git subprocesses:** the two configured rows define 19 widgets, including 8 git widgets
   (`git-branch`, `git-staged-files`, `git-unstaged-files`, `git-untracked-files`, `git-insertions`,
   `git-deletions`, `worktree-name`, `git-ahead-behind`, cached for `gitCacheTtlSeconds: 5`) and **3 custom
   shell commands** (`$HOME/bin/ccstatus docs`, `ccstatus postcompact`, `ccstatus cache`).
4. **Repeated transcript scanning:** `compaction-counter`, `cache-hit-rate`, `thinking-effort` fallback, and
   `ccstatus` read and parse `transcript_path` (multi-megabyte JSONL in active sessions).

### Benchmark results (20 sequential calls each)

Measured on `proteus` (Apple M5 Max, `aarch64-apple-darwin`, macOS) on 2026-12-16 with
`nice -n 10 /usr/bin/time -l` over 20 sequential invocations fed a saved Claude/AGY `statusLine` JSON sample
for this worktree (warm 5 s `ccstatusline` git cache, with and without a synthetic 2 MiB JSONL transcript):

| Workload (20 sequential calls) | Total wall | Wall / call | Total CPU (`user + sys`) | CPU / call | Peak RSS | Child procs / call |
|---|---:|---:|---:|---:|---:|---:|
| Current `bun run ccstatusline.js` (2 MiB transcript, warm git cache) | 5.62 s | **281.0 ms** | 4.19 + 1.83 = **6.02 s** | **301.0 ms** | **109.5 MB** | 6–14 (`sh`, `ps`, `stty`, `awk`, 3× `ccstatus`, 0–8× `git`) |
| Current `bun run ccstatusline.js` (no transcript, warm git cache) | 5.36 s | **268.0 ms** | 3.95 + 1.77 = **5.72 s** | **286.0 ms** | **96.9 MB** | 6–14 |
| Bare `bun -e ""` runtime floor | 0.17 s | **8.5 ms** | 0.07 + 0.07 = **0.14 s** | **7.0 ms** | 3.6 MB | 0 |
| `git rev-parse --abbrev-ref HEAD` + `git status --porcelain` alone | 0.81 s | **40.5 ms** | 0.24 + 0.50 = **0.74 s** | **37.0 ms** | 13.3 MB | 2 |
| Installed `vega --version` binary floor | 0.13 s | **6.5 ms** | 0.03 + 0.07 = **0.10 s** | **5.0 ms** | 2.7 MB | 0 |
| `vega api call inventory.get` (`vegad` Unix socket, 243 KiB reply) | 0.22 s | **11.0 ms** | 0.09 + 0.07 = **0.16 s** | **8.0 ms** | 5.8 MB | 0 |
| `vega api call health` (`vegad` Unix socket, small reply) | 0.09 s | **4.5 ms** | 0.03 + 0.04 = **0.07 s** | **3.5 ms** | 2.9 MB | 0 |
| Native Rust prototype + 243 KiB `mux/inventory.json` + `.git/HEAD` | 0.09 s | **4.5 ms** | 0.03 + 0.04 = **0.07 s** | **3.5 ms** | **2.8 MB** | **0** |
| **Native Rust prototype + 350 B compact `vegad` cache + `.git/HEAD`** | **0.08 s** | **4.0 ms** | 0.02 + 0.04 = **0.06 s** | **3.0 ms** | **2.8 MB** | **0** |
| **Shipped `vega statusline` (`vega-m7q6m`) + 31-pane `statusline.json` + `theme.toml` + worktree `.git/HEAD`** | **0.06 s** | **3.0 ms** | 0.01 + 0.02 = **0.03 s** | **1.5 ms** | **3.0 MB** | **0** |

Why ~22 Claude sessions pegged ~99% CPU on `proteus`: at **301 ms CPU per call**, just ~3.3 refreshes/s across
22 sessions (~1 refresh every 6.6 s per session) burns **1.0 full CPU core continuously**, and concurrent tool/turn
bursts at Claude's 300 ms debounce burn multiple cores. Native Rust with direct `.git/HEAD` + cached `vegad`
state reduces CPU per call by **~60×–100×** (`301 ms → 3–5 ms`), peak RSS by **~39×** (`109.5 MB → 2.8 MB`),
and child processes to **zero**.

## Per-harness mechanisms

### 1. Claude Code (`2.1.347`)

- **Configuration** (`~/.claude/settings.json`, [Claude Code statusline docs](https://code.claude.com/docs/en/statusline)):
  ```json
  {
    "statusLine": {
      "type": "command",
      "command": "'<home>/.local/bin/vega' statusline",
      "padding": 0
    }
  }
  ```
- **Execution & cadence:** Runs `command` via shell with session JSON on `stdin` after each assistant message,
  permission mode change, or vim mode toggle, **debounced at 300 ms**. Superseding updates cancel an in-flight
  process. Optional `refreshInterval` (seconds, minimum 1) adds periodic timer polling and **must be omitted**
  so idle panes consume 0 CPU. Non-zero exits and `stderr` are ignored; `stdout` supports ANSI SGR (including
  24-bit truecolor) and OSC 8 links.
- **`stdin` JSON fields:** `session_id`, `transcript_path`, `cwd`, `version`,
  `model.{id, display_name}`, `effort.{level}` (verified in `ccstatusline` `resolveThinkingEffortFromStatusJson`,
  `dist/ccstatusline.js:69485`), `workspace.{current_dir, project_dir}`,
  `context_window.{context_window_size, used_percentage, remaining_percentage, total_input_tokens, total_output_tokens, current_usage}`,
  `cost.{total_cost_usd, total_lines_added, total_lines_removed}`, `rate_limits.{five_hour, seven_day}`,
  `output_style.{name}`, `vim.{mode}`.

### 2. Antigravity CLI (`agy 1.5.32`)

- **Configuration** (`~/.gemini/antigravity-cli/settings.json`, `https://antigravity.google/docs/cli/reference.md`,
  and Go struct tags verified in `~/.local/bin/agy`):
  ```json
  {
    "statusLine": {
      "type": "command",
      "command": "'<home>/.local/bin/vega' statusline",
      "enabled": true,
      "padding": 0,
      "stack_with_default": false
    }
  }
  ```
  Interactive toggle/override: `/statusline <command>`, `/statusline on|off`, `/statusline delete`. Unknown keys
  in `settings.json` are preserved across CLI writes (`agy 1.0.7+`).
- **`stdin` JSON contract:** Shares the **same schema** as Claude Code for all core fields: `session_id`,
  `conversation_id` (present in `agy`, absent in Claude — clean discriminator), `transcript_path`,
  `permission_mode`, `model.{id, display_name, effort}` (where `display_name` is e.g.
  `"Gemini 4 Carbon (Medium)"` and `effort` is `"low"`..`"max"`), `workspace.{current_dir, project_dir}`, and
  `context_window.{context_window_size, used_percentage, remaining_percentage, total_input_tokens, total_output_tokens, current_usage}`.
  Since `agy 1.5.30`, `context_window.used_percentage` reflects progress toward the active auto-compaction
  ceiling while `context_window_size` retains the model's raw capacity.
- **Built-in alternative:** `usageIndicators: ["context", "quota", "reset"]` renders `ctx NN%` on the prompt
  divider (`"context"` stays visible even with a custom `statusLine`) and quota/reset on the default status bar
  (hidden when `stack_with_default` is `false`).
- **Result:** The **exact same `vega statusline` command** serves both Claude Code and `agy`.

### 3. Pi (`@earendil-works/pi-coding-agent@1.9.0`)

- **Configuration & built-in footer:** Verified in installed `dist/modes/interactive/components/footer.js`,
  `dist/core/footer-data-provider.d.ts`, and `dist/core/extensions/types.d.ts`. Pi has no shell-command
  statusline setting in `~/.pi/agent/settings.json`; its built-in `FooterComponent` renders two dim lines
  in-process (`~/cwd (branch) • sessionName` on line 1; token totals, cache hit rate, `$cost`, `ctx%/window`,
  and `(provider) model • thinking` on line 2), watching `.git/HEAD` (and reftables) asynchronously via
  `fs.watch` in `FooterDataProvider`.
- **Extension UI API (`ExtensionUIContext`, `types.d.ts:101–130`):**
  - `ctx.ui.setStatus(key, text | undefined)`: appends one sorted status row below the built-in 2-line footer.
  - `ctx.ui.setFooter((tui, theme, footerData) => Component | undefined)`: **replaces the built-in footer
    in-process**. Its `render(width: number): string[]` receives the exact terminal column width directly from
    Pi's TUI, while `ctx.model`, `ctx.thinkingLevel`, `ctx.getContextUsage()` (`{ tokens, contextWindow, percent }`),
    and `footerData.getGitBranch()` / `footerData.onBranchChange(...)` supply all harness facts in memory with
    **zero child processes**.

### 4. Codex (`codex-cli 0.177.4`)

Verified in `~/.codex/config.toml` (line 187) and embedded Rust/TypeScript schemas in `/opt/homebrew/bin/codex`:

1. **Built-in `[tui].status_line` (stable, zero-process):**
   - Ordered array of 33 fixed `StatuslineItemId` enum values:
     `model`, `model-with-reasoning`, `reasoning`, `current-dir`, `project-name`, `hostname`, `git-branch`,
     `pull-request-number`, `branch-changes`, `run-state`, `permissions`, `approval-mode`, `context-remaining`,
     `context-used`, `five-hour-limit`, `weekly-limit`, `codex-version`, `context-window-size`, `used-tokens`,
     `total-input-tokens`, `total-output-tokens`, `thread-credits`, `estimated-thread-cost`, `thread-id`,
     `fast-mode`, `daybreak`, `raw-output`, `thread-name`, `thread-title`, `workspace-headline`,
     `task-progress`, `profile`, `provider`.
   - **Cannot** execute a command, read an arbitrary file, or interpolate environment variables; unknown strings
     are dropped with a warning. Overhead: **0 ms, 0 processes**.
2. **Experimental MCP `tui.status_line_provider` (`0.171.0+`):**
   - Requires `[features] tui_extensions_statusline = true` and
     `[tui] status_line_provider = { server = "<mcp>", tool = "<tool>" }` (`StatusLineSelection` /
     `StatusLineProviderId`). Codex passes `StatuslineState` (`account`, `app`, `config`,
     `thread.{id, name, model, workspace, usage, ...}`) to the MCP server and renders a structured `UiTree`
     (`row`, `text`, `badge`, `icon`, `spacer`, `link`; max 64 KiB JSON, 256 nodes).
   - **Why stdio MCP is rejected for now:** `vega mux spawn` runs `codex --no-daemon` (verified in live
     `mux/inventory.json`), so a stdio MCP server in `[mcp_servers]` spawns **one persistent process per Codex
     pane**, requires an experimental feature flag, and needs `omit_tools_from` / tool hiding so the UI tool does
     not enter the model's tool schema. Revisit only when `vegad` exposes a shared loopback HTTP endpoint.

### Harness comparison

| Harness | Config file | Native custom mechanism | Runs process? | Shows model + effort + ctx + git? | Shows vega facts (`bead`, `parent`, `mail`)? | Steady-state cost |
|---|---|---|---|---|---|---|
| **Claude Code** (`2.1.347`) | `~/.claude/settings.json` | `statusLine` command (`stdin` JSON → `stdout` ANSI) | 1 short exec per debounced turn/mode event | Yes | **Yes** | **~3–5 ms CPU/call**, 0 child procs |
| **AGY** (`1.5.32`) | `~/.gemini/antigravity-cli/settings.json` | `statusLine` command (same `stdin` JSON → `stdout` ANSI) | 1 short exec per state event | Yes | **Yes** | **~3–5 ms CPU/call**, 0 child procs |
| **Pi** (`1.9.0`) | `~/.pi/agent/extensions/vega-statusline.ts` | `ctx.ui.setFooter(...)` TypeScript extension API | **No** (in-process) | Yes | **Yes** | **~0 ms** (in-process `fs.watch` + memory) |
| **Codex** (`0.177.4`) | `~/.codex/config.toml` | Built-in `[tui].status_line` enum items *(MCP provider experimental)* | **No** (in-process Rust) | Yes (`model-with-reasoning`, `context-used`, `context-window-size`, `git-branch`) | No in TUI footer *(shown in `herdr-app` tab/sidebar)* | **0 ms**, 0 procs |

## Options evaluated

| Option | Coverage | CPU / call | Pros | Cons / Why accepted or rejected |
|---|---|---:|---|---|
| **1. `ccstatusline` via Bun** (status quo) | Claude (and AGY) | ~301 ms | Rich widget catalog | **Rejected.** 3.1 MiB React/Ink/Zod bundle + 6–14 subprocesses/call + transcript scans caused ~99% CPU across ~22 sessions; no native vega awareness; does not cover Pi or Codex. |
| **2. Community Rust statusline** (`CCometixLine` / `ccline`, `claude-powerline`) | Claude (and AGY) | ~5–20 ms | Fast native binary, built-in git/themes | **Rejected.** Third-party binary to pin and distribute across hosts; spawns `git` subprocesses; knows nothing of vega (`bead`, `parent`, `mail`, `u▲c`, `theme.toml`); still leaves Pi separate. |
| **3. `vegad`-rendered line or per-refresh `vegad` socket RPC (`vega api call`)** | Partial | ~3.5–8.0 ms | Reuses `vegad` in-memory state | **Rejected as sole renderer / transport.** `vegad` lacks live per-turn `context_window.used_percentage` and mid-session `/model` switches that only the harness sends via `stdin` / `ctx`. Per-refresh socket RPC (`hello` + request) adds 2–2.5× context switches, competes for `vegad`'s **32-client socket cap** (`vegad-api.md`) across 22+ panes, and glitches across `vegad` self-exec rebinds. |
| **4. Built-in `vega statusline` (Rust) + `vegad` compact file projection + Pi `setFooter` + Codex `[tui].status_line`** | **Claude, AGY, Pi, Codex** | **~3–5 ms** (Claude/AGY), **0 ms** (Pi/Codex) | Zero runtime startup, zero child procs, zero socket contention, unified 1-line look across Claude/AGY/Pi, fleet-managed via `vega config` | **Recommended.** Works offline when `vegad` restarts or outside vega panes; reuses `vega` binary and `theme.toml`. |

## Recommendation

### 1. Packaging and AXI contract: built-in `vega statusline`

`vega statusline` ships as a **built-in command** in the `vega` umbrella executable (`docs/design/single-binary.md`
rubric rules 1 and 3: reads vega state and is pointless without vega; no extra binary to install).

- **Harness pipe mode (`!stdin.is_terminal()`):** Reads one JSON payload from `stdin`, combines it with `.git/HEAD`
  and the cached `vegad` status projection, writes one ANSI-styled line to `stdout`, and exits 0. On malformed
  JSON, empty `stdin`, or missing state files it degrades gracefully (rendering whatever segments succeeded, or an
  empty line on unreadable `stdin`) and exits 0 so a statusline glitch never breaks a harness turn.
- **Interactive / agent CLI mode (`stdin.is_terminal()` with no args, or `vega statusline status`):** Fulfils the AXI home-view contract
  ([agent-tooling-principles.md](agent-tooling-principles.md)): prints `bin:`, `description:`, the current
  terminal's resolved statusline facts (or a definitive empty state outside a vega terminal) and configured unit
  states in TOON, plus `help` hints (`vega config diff statusline`, `vega statusline --help`). The explicit
  `status` subcommand renders the same TOON view when `stdin` is redirected in an agent tool shell.
- **Standard flags:** `--help` (`plugins/statusline/help/statusline.md` via `include_str!` if over 15 lines),
  `-v`/`-V`/`--version`, and `--skill` (`plugins/statusline/SKILL.md` with `name: vega-statusline` frontmatter,
  verified by `vega_plugin::assert_guide`). Unknown flags fail with exit code 2 and a structured `error` + `help`
  on `stdout`.

### 2. Data flow: `vegad` compact statusline projection (no socket per refresh)

`vegad` already maintains every vega fact on its loop:
- `Terminal.meta` in `$XDG_STATE_HOME/vega/mux/inventory.json` (`crates/vega-herdr/src/mux/inventory.rs`, written
  at most every 2 s on material change) already carries `vega.role`, `vega.project`, `vega.bead`,
  `parent.id` / `vega.parent`, `vega.mail`, `vega.notes`, `vega.git`, and `vega.effort`.
- Project attention badges (`notes`, `decisions`, `waiting_panes`) are already computed on the `vegad` loop in
  `plugins/post/src/unix.rs:3991–4028` (`save_project_badges` / `Badges::uac_tokens`).

Today `inventory.json` is ~243 KiB on `proteus` because `argv` and `foreground.argv` carry full multi-kilobyte
prompt briefs. While Rust reads 243 KiB in ~4.5 ms (`mux/inventory.json` works immediately as a fallback),
`vegad` should project a compact sibling **`$XDG_STATE_HOME/vega/statusline.json`** (~1–2 KiB total across 30
panes, atomic temp-file + rename, written only when statusline-relevant fields change, at most every 2 s). Per
daemon resilience rules, any serialization or filesystem error in this projection logs once on state change and
continues — no `unwrap`, `expect`, `panic!`, or `process::exit` on the `vegad` path:

```json
{
  "schema": 1,
  "at": 1797433551950,
  "terminals": {
    "t2nv": {
      "role": "sentinel",
      "project": "vega",
      "bead": "vega-s40nh",
      "parent": "t6p",
      "mail": "✉ 2",
      "git": "✓",
      "effort": "medium"
    },
    "t6p": {
      "role": "uac",
      "project": "vega",
      "notes": "󰇮 1",
      "decisions": "󰗑 1",
      "waiting": " 2",
      "mail": ""
    }
  }
}
```

- **Terminal lookup key:** `$HC_TERMINAL_ID` on `hc` (`t2nv`) or normalized `$REX_BLOCK` on Rex
  (`rex:<host>/block:<uuid>` / `block:<uuid>`). Because `statusline` is a passive display reader (not an
  authority gate like `own_terminal()`), it keys directly off the inherited env var with zero `hc`/`rex` RPCs.
- **Fallback:** If `statusline.json` is absent (older `vegad`), fall back to `mux/inventory.json`; if `vegad` is
  not running or the shell is outside a vega terminal, omit the right-hand vega segments cleanly.

### 3. Zero-subprocess local probes in `vega statusline`

- **Git branch:** Walk up from `workspace.current_dir` (or `cwd`) looking for `.git`. If `.git` is a directory,
  read `.git/HEAD`; if `.git` is a worktree file (`gitdir: <path>`), resolve it and read `<gitdir>/HEAD`. Strip
  `ref: refs/heads/`, or take the 7-char SHA on detached HEAD. Total cost: 1–2 `open`+`read` syscalls, **0 `git`
  subprocesses**. Dirty/sync status (`✓`, `●`, `↓N`, `↑N`) comes from `vegad`'s existing off-loop `vega.git`
  probe (`plugins/post/src/unix.rs:4031,4063`).
- **Effort without transcript scanning:** Resolve in order:
  1. `stdin` `model.effort` (`agy`) or `effort.level` (Claude Code `2.1.x`)
  2. Trailing parenthesized effort in `model.display_name` (e.g. `"Gemini 4 Carbon (Medium)"` → `med`)
  3. `vegad` `effort` (`vega.effort` recorded by `vega mux spawn`)
  4. Omit when unknown (never scan `transcript_path`).
- **Terminal width for left/right justification:** Call `ioctl(fd, TIOCGWINSZ)` on `/dev/tty` (`$COLUMNS`
  overrides for tests), subtracting the harness TUI's horizontal chrome (`4` cols in `agy`, `6` cols in Claude
  Code — verified against `ccstatusline`'s `resolveEffectiveTerminalWidth`, `dist/ccstatusline.js:58133`). When
  `/dev/tty` is unavailable or `left + 3 + right > cols`, join left and right with ` · ` instead of padding.

### 4. Visual specification (iterated live with the Slayer in `agy`)

Single line, left/right split (Variant C), dim ` · ` separators, zero vertical bars, **8-cell half-step
horizontal hairline bar** (`16` steps using `━` `U+2501`, `╸` `U+2578`, and dim `─` `U+2500` — rendered by
Ghostty's built-in box-drawing shaders):

```text
# Sentinel (wide pane, quiet)
carbon med · ━─────── 18%/1M ·  vega-s40nh-statusline ✓            vega-s40nh · ↑t6p

# Sentinel (high context + unread mail)
opus-4.6 high · ━━━━━╸── 71%/1M ·  feat-api ●               vega-105f.1 · ↑t6p · ✉ 2

# UAC pane
opus-4.6 high · ━━╸───── 31%/1M ·  main ✓                        u▲c · 󰇮 1 · 󰗑 1 ·  2

# Standalone session outside vega (right side omitted)
sonnet-4.6 med · ━━━───── 38%/200k ·  main
```

| Side | Segment | Formatting & normalization | Color (aligns with `theme.toml` & `theme-symbols.md`) |
|---|---|---|---|
| **Left** | **Model** | Strip vendor prefix (`Claude ` / `claude-`, `Gemini 4 ` / `gemini-`), trailing `(Effort)` and `-YYYYMMDD` dates (`sonnet-4.6`, `opus-4.6`, `fable-5.2`, `carbon`, `neon`, `glm-5.3`) | Bold harness accent: Claude `#c96442`, AGY `#89b4fa`, Pi `#1f8fb0` |
| **Left** | **Effort** | Space-attached to model; normalize `medium` → `med`, `extra` → `xhigh` | `low` dim · `med` `#56b6c2` · `high` `#e0a020` · `xhigh`/`max` bold `#9d6bf0` |
| **Left** | **Context** | 8-cell half-step hairline (`━`/`╸`/`─`) + space + `<pct>%` + dim `/<size>` (`200k`, `1M`) | Fill & `<pct>%`: `<60%` `#73daca` · `60–79%` `#e0a020` · `≥80%` bold `#e5484d`; track & `/<size>`: dim |
| **Left** | **Git** | ` <branch>` (`U+E0A0`) + optional `vegad` `git` glyph (`✓`, `●`, `↓N`, `↑N`) | Branch `#bb9af7` (lavender); `✓` `#45922a` (green); dirty/diverged `#f07830` (orange) |
| **Right** | **Sentinel vega facts** | `<bead>` · `↑<parent>` · `<mail>` (each omitted when empty) | `bead` `#2ac3de` (or `[symbols.project_colors]`); `↑<parent>` dim; `✉ N` bold `#e0a020` |
| **Right** | **UAC vega facts** | `<uac_text>` · `<notes>` · `<decisions>` · `<waiting>` · `<mail>` (zero counts omitted) | Direct from `~/.config/vega/theme.toml` (`[symbols]` & `[symbols.colors]`; defaults `#e5484d`, `#e0a020`, `#9d6bf0`, `#f07830`) |

## `vega config` unit plan

Four new **personal** units (applied by `vega config apply`, `vega config apply statusline`, and
`vega deploy apply`; skipped by `scripts/install-cli.sh`'s hooks-only apply so third-party installs preserve
their own statuslines; seeded on `vega onboard apply` only when unconfigured), grouped under **`statusline`**:

| Unit | Target | Ownership | Source |
|---|---|---|---|
| `claude.statusline` | `~/.claude/settings.json` | JSON key-merge on `statusLine` | code (`plugins/config`) |
| `agy.statusline` | `~/.gemini/antigravity-cli/settings.json` | JSON key-merge on `statusLine` | code (`plugins/config`) |
| `pi.statusline` | `~/.pi/agent/extensions/vega-statusline.ts` | whole file | `config/pi/extensions/vega-statusline.ts` |
| `codex.statusline` | `~/.codex/config.toml` | TOML key-merge on `[tui].status_line` and `[tui].status_line_use_colors` | `config/codex/statusline.toml` (or code default) |

Group: `statusline` = `claude.statusline agy.statusline pi.statusline codex.statusline`.

### Per-unit rules, skip behavior and evidence

1. **`claude.statusline` (`~/.claude/settings.json`)**
   - Skips when `~/.claude` does not exist. Refuses when chezmoi manages `~/.claude/settings.json`.
   - Sets `"statusLine"` to:
     ```json
     {
       "type": "command",
       "command": "'<home>/.local/bin/vega' statusline",
       "padding": 0
     }
     ```
     using `Ctx`'s resolved installed `vega` path (`~/.local/bin/vega` expanded to the target user's home),
     single-quoted like `claude.hooks`.
     Leaves every other key (`permissions`, `hooks`, `enabledPlugins`, `outputStyle`, `theme`) untouched.
   - Records redacted `/statusLine` write evidence in `$XDG_STATE_HOME/vega/config-evidence.json` and refreshes
     `~/.claude/settings.json.vega-bak` on change.
   - Restart existing sessions to pick up the new command. Older Claude Code
     sessions can undo external `settings.json` edits on a later `/config` save
     (vega-lhc.241). Upgrade to [2.1.323 or newer](theme.md#risks) and reapply
     if an older session removed the setting.

2. **`agy.statusline` (`~/.gemini/antigravity-cli/settings.json`)**
   - Skips when `~/.gemini/antigravity-cli` does not exist. Refuses when chezmoi manages the target.
   - Key-merges `"statusLine"`:
     ```json
     {
       "type": "command",
       "command": "'<home>/.local/bin/vega' statusline",
       "enabled": true,
       "padding": 0,
       "stack_with_default": false
     }
     ```
     preserving `colorScheme`, `model`, `orchestrator`, `trustedWorkspaces`, `usageIndicators`, and all other
     keys. Records `/statusLine` in `config-evidence.json` and refreshes `settings.json.vega-bak`.

3. **`pi.statusline` (`~/.pi/agent/extensions/vega-statusline.ts`)**
   - Skips when `~/.pi/agent` does not exist. Whole-file unit alongside `pi.hooks` (`vega.ts`) and `pi.dcg`
     (`dcg-guard.ts`), backed by `config/pi/extensions/vega-statusline.ts` (supports local override under
     `~/.config/vega/config/pi/extensions/vega-statusline.ts`).
   - Implementation contract: on `session_start`, guards `if (!ctx.hasUI) return;` (no-op in `-p` / JSON modes),
     watches `$XDG_STATE_HOME/vega/statusline.json` (falling back to `mux/inventory.json`) with `fs.watch` +
     debounced async `fs.promises.readFile` (never blocking render), subscribes to
     `footerData.onBranchChange(() => tui.requestRender())`, and registers `ctx.ui.setFooter(...)` rendering the
     exact same 1-line Variant C layout (`model + thinkingLevel`, 8-cell hairline + `percent%/window`,
     ` branch + vega.git`, right-aligned `bead · ↑parent · ✉ mail` or `u▲c` badges using `render(width)`).
     Cleans up file watchers in `dispose()` and `session_shutdown`. Spawns **zero** child processes.

4. **`codex.statusline` (`~/.codex/config.toml`)**
   - Skips when `~/.codex/config.toml` does not exist (never creates a skeleton `config.toml`, matching
     `vega-theme-sync`'s `codex` adapter so folder trust and auth state remain Codex-owned).
   - Parses with `toml_edit::DocumentMut` (`crates/vega-theme-sync/src/adapters.rs:263`) so all `[projects.*]`,
     `[hooks.state.*]`, comments, and key ordering survive byte-for-byte outside `[tui]`, then sets:
     ```toml
     [tui]
     status_line = ["model-with-reasoning", "context-used", "context-window-size", "git-branch", "run-state"]
     status_line_use_colors = true
     ```
     (overrideable via `~/.config/vega/config/codex/statusline.toml`). Writes atomically with
     `config.toml.vega-bak` and records write evidence.

### Rollout and rollback

1. Land `vegad` `statusline.json` projection + built-in `vega statusline` + the four `vega config` units + a new
   top-of-file `CHANGELOG.md` `unit` block + README/inventory updates (one implementation bead, with unit tests
   for JSON/TOML key-merges, `.git/HEAD` worktree resolution, width fallback, `assert_guide`, and Pi extension
   rendering).
2. Preview with `vega config diff statusline` on `proteus`, then `vega config apply statusline`.
3. Verify one session each of `claude`, `agy`, `pi`, and `codex`, plus `top` / CPU under 20+ open panes.
4. Roll out across fleet hosts via `vega deploy apply`.
5. **Way back:** restore `<target>.vega-bak` (or in `agy` run `/statusline delete`; in Pi remove
   `~/.pi/agent/extensions/vega-statusline.ts`).
