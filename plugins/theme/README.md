# vega theme

One dark or light mode for every terminal tool (Claude Code, codex, pi, delta, gh-dash and more), following
the OS appearance. vegad watches the appearance and applies each change; headless hosts follow the control host.

Commands: `vega theme`, `vega theme dark|light|auto`, `vega theme apply`.

Use Claude Code 2.1.323 or later for live theme changes. With older sessions,
set `live_claude = false` in `theme.toml` to limit changes to the theme key in
the settings file. Other tools keep their usual behavior.

Design: [theme.md](../../docs/design/theme.md), [theme-symbols.md](../../docs/design/theme-symbols.md).

Agent guide: `vega skills theme`
