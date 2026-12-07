---
name: vega-window
description: Opens, raises or toggles independent herdr-app profile windows and starts missing terminals. Use when asked to open the status window, console or another applied profile.
---

# vega window

`vega window` lists profiles and whether they are applied.
`vega config apply herdr-app.profiles` writes profile homes without opening windows.
`vega window status` starts missing status terminals and opens or raises its window.
Profiles live in `config/herdr-app/profiles/<name>.toml`; local overrides use
`~/.config/vega/config/herdr-app/profiles/`. Each home is `~/.config/herdr-app-<name>`
(or under XDG_CONFIG_HOME). HERDR_APP_HOME in the calling shell is ignored.
Live terminals are reused by window and slot labels; closing the window leaves
programs running. Changing argv/machine does not replace an already-live slot.
Profiles use [[tab]] name and one or two [[tab.terminals]] entries; two split
horizontally. Include vega-window-tabs in mods and a profile:tabs stack in the
layout. Flat [[terminals]] profiles remain supported. Tab switching keeps the
usual Ctrl-Tab, Cmd-Shift-[ / ], Cmd-1..9 and ctrl-s n/p/1..9 keys.
Partial launches are retryable; no terminal cleanup is automatic.
Manage grouped tabs in the top bar: + (or leader-c) chooses a machine for a
plain shell; double-click a tab to rename, drag to reorder, × to hide without killing.
Config shows the applied repo → effective diff and offers promote/reset. Local edits persist in
`$XDG_CONFIG_HOME/vega/windows/<name>.toml` across opens and config apply.
`vega window promote <name> --repo <vega-checkout>` writes an uncommitted repo
profile (defaults to the current checkout). Review/commit, rebuild/install, apply
the new profile, then reset local edits.
`vega window show <name>` prints effective config, overlay and unified diff as JSON.

`vega window toggle <name>` minimizes when active and visible, otherwise opens/raises.
Requires vega-window-tabs; success acknowledges a queued request. Closed windows
reuse labelled terminals. Focus transitions may briefly use the previous state.
The console has keep shells on proteus, ganymede, puck and rhea; io awaits #437.
On macOS first open seeds a top-centered frame: 80% main-display width, half height.
Later opens preserve window.json. Normal level, minimize/raise; no slide or always-on-top.
Other platforms require manually saved placement. Profile terminal_opacity defaults
to 0.9 (0..1), with a clear backdrop. Keep survives client loss, not shell exit/reboot.
The in-app Cmd-K key is configurable in keys.json. The optional global Karabiner rule
is config/karabiner/vega-console.json; install/enable manually, never auto-applied.
Global Cmd-K steals the shortcut from other apps (Slack, browsers, VS Code).
`vega window --help` explains placement limits and hotkey customization.
