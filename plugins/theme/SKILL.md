---
name: vega-theme
description: Shows and sets the dark or light mode of every terminal tool (Claude Code, codex, pi, delta, gh-dash, openusage) from the OS appearance; headless hosts follow the control host. Use when a TUI shows the wrong colours, to switch all tools to dark or light, or to check theme drift.
---

# vega theme: one dark/light mode for every TUI

```
vega theme              # OS mode, wanted and applied mode, per tool: value, mode, drift
vega theme dark         # fix dark (also light); writes ~/.config/vega/theme.toml, applies
vega theme auto         # follow the OS (headless hosts: the control host's mode)
vega theme apply        # apply the due mode again (idempotent)
```

- vegad watches the OS appearance and applies every change itself, and types
  `/config theme=<mode>` into idle or done Claude panes with an empty input and no dialog.
  Use Claude Code 2.1.323 or newer for live switches. For older sessions, set
  `live_claude = false` at the top level of `theme.toml` to change only the file.
  A refused send gets at most two retries. An uncertain delivery stops retries.
  Receipts survive vegad restarts. Status lists each pane's last
  successfully sent mode, wanted mode and applied/pending/failed reason (unknown before the first send).
  Receipts confirm transport delivery; Claude does not acknowledge application. There is nothing to poll.
- Adapters change only their own key and skip tools that are not set up.
  `native` means the tool follows the terminal by itself (pi with `system`, an unset theme or a `light/dark` pair).
- Per-tool names and switches live in `~/.config/vega/theme.toml`
  (`[tools.codex] light = ..., dark = ...`, `enabled = false`).
- A headless host (no readable appearance, or `headless = true`) follows the mode the
  control host (`control`, default proteus) publishes in the registry.
