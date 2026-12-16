---
name: vega-statusline
description: Renders the single-line agent statusline for Claude Code and Antigravity CLI and shows live statusline facts and unit states. Use when inspecting statusline facts or configuring agent statuslines.
---

# vega statusline

Built-in low-overhead statusline renderer and diagnostic view across Claude Code,
Antigravity CLI (`agy`), Pi, and Codex.

```
vega statusline           # TTY: live TOON status; pipe: render 1-line ANSI statusline
vega statusline status    # live TOON status even when stdin is redirected
vega statusline --help    # pipe JSON contract, environment variables and examples
```

- **Pipe mode (`!stdin.is_terminal()`, no args):** reads one Claude Code or `agy`
  `statusLine` JSON payload from `stdin`, probes `.git/HEAD` directly with zero child
  processes, reads `$XDG_STATE_HOME/vega/statusline.json` (falling back to
  `mux/inventory.json`), queries `/dev/tty` width via `TIOCGWINSZ`, writes one
  ANSI-styled Variant C line (model, effort, 8-cell half-step context hairline, git
  branch/state, and right-aligned `bead · ↑parent · ✉ mail` or UAC attention badges),
  and exits 0. Empty or malformed `stdin` degrades gracefully and exits 0.
- **Interactive / `status` mode:** prints the current terminal's resolved `vegad`
  statusline facts (keyed by `$HC_TERMINAL_ID` or `$REX_BLOCK`), git branch, and the
  four `vega config` units under group `statusline`: `claude.statusline`,
  `agy.statusline`, `pi.statusline`, and `codex.statusline`.
- **Manage across harnesses:** preview with `vega config diff statusline`, apply with
  `vega config apply statusline`. Pi uses the in-process `setFooter` extension
  (`~/.pi/agent/extensions/vega-statusline.ts`); Codex uses `[tui].status_line` in
  `~/.codex/config.toml`.
