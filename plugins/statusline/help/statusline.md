Low-overhead agent statusline built into `vega`.

Usage:
  vega statusline           TTY: live TOON status; pipe: render 1-line ANSI statusline
  vega statusline status    Print live TOON status (also when stdin is not a TTY)
  vega statusline --help    Show this help
  vega statusline --version Show the build version
  vega statusline --skill   Print the agent guide

Pipe mode (`!stdin.is_terminal()`, no arguments):
  Reads one JSON object from stdin (Claude Code or Antigravity CLI `statusLine`
  schema: `model.{id,display_name,effort}`, `effort.level`, `conversation_id`,
  `workspace.current_dir`, `cwd`, `context_window.{used_percentage,context_window_size}`),
  resolves `.git/HEAD` directly (worktrees included) with zero subprocesses, reads
  `$XDG_STATE_HOME/vega/statusline.json` (fallback: `mux/inventory.json`) using
  `$HC_TERMINAL_ID` or `$REX_BLOCK`, reads `~/.config/vega/theme.toml` colors, and
  writes one ANSI SGR line to stdout. Exits 0 on missing or malformed input.

Environment:
  HC_TERMINAL_ID / REX_BLOCK  Passive terminal lookup key in vegad projections
  COLUMNS                     Override `/dev/tty` TIOCGWINSZ width (before TUI chrome)
  NO_COLOR                    Non-empty disables ANSI SGR escapes

Examples:
  vega statusline status
  vega config diff statusline
  printf '{"model":{"id":"claude-opus-4-6"},"effort":{"level":"high"}}' | vega statusline
