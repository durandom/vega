---
name: vega-window
description: Opens, raises or toggles independent herdr-app profile windows and starts missing terminals. Use when asked to open the status window or another applied profile.
---

# vega window

`vega window` lists profiles and whether they are applied.
`vega config apply herdr-app.profiles` writes profile homes without opening windows.
`vega window status` starts missing terminals and opens/raises its window.
Profiles: `config/herdr-app/profiles/<name>.toml`; local overrides:
`~/.config/vega/config/herdr-app/profiles/`. Homes: `$XDG_CONFIG_HOME/herdr-app-<name>`
(default `~/.config/herdr-app-<name>`). HERDR_APP_HOME is ignored.
Live terminals reuse window/slot labels. Closing leaves programs running;
changing argv/machine does not replace live slots. Partial launches are retryable.
Grouped profiles use [[tab]], one/two [[tab.terminals]] (horizontal split),
vega-window-tabs in mods, and profile:tabs in the layout. Flat [[terminals]] works too.

Profile tabs: + adds, double-click renames, drag reorders, × hides.
Config shows repo → effective diff and promote/reset.
Edits persist in `$XDG_CONFIG_HOME/vega/windows/<name>.toml`.
`vega window show <name>` prints config, overlay and diff JSON.
`vega window promote <name> --repo <checkout>` writes an uncommitted profile;
review/commit, rebuild/install, apply, then reset local edits.
`vega window toggle <name>` minimizes when active/visible, otherwise opens/raises.
Requires vega-window-tabs; success acknowledges a queued request. See `vega window --help`.

Cmd-K toggles a top-centered console over the current layout. Apply herdr-app.vega,
herdr-app.vega-window-tabs, herdr-app.keys and profiles.
Requires Python 3 and hc on proteus/ganymede/puck/rhea; io awaits #437.
On open, host inventories discover labelled console shells from any Mac, ordered by
machine then slot number. Unavailable hosts are reported; reopen to retry.
An empty inventory starts one shell. + offers machines; each choice adds an independent
hc keep shell, including several per machine. Host locking serializes allocation.
Labels: vega.window=console, vega.window.slot=<machine>-shell (first),
<machine>-shell-<n> (later). Tab × ends that shell immediately; the last tab is protected.
Cmd-Alt-1…9 selects tab N; Cmd-] / Cmd-[ cycles tabs while open.
Closed, numbered keys do nothing and brackets run agent.next / agent.prev.
New shells start in HOME. Keep survives client loss, not shell exit/reboot.

Shrink/grow buttons step through Compact, Normal (80% width / half height), Large,
and Near full; tooltips show the next size, ends are disabled, size persists locally.
Cmd-K, header × or clicking beside closes the popup without ending shells; Esc goes
to the terminal. Popup replacements retain keyboard focus. The popup cannot drag;
CONSOLE_KIND = "window" retains draggable placement; click to type until #781.
Theme colors; terminal opacity inherits the window. Customize Cmd-K in keys.json.
Close old console profile windows and manually disable old Karabiner rules.
