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

Top bar: + adds a machine shell, double-click renames, drag reorders, × hides.
Usual tab keys work. Config shows applied repo → effective diff and promote/reset.
Edits persist in `$XDG_CONFIG_HOME/vega/windows/<name>.toml`.
`vega window show <name>` prints config, overlay and diff JSON.
`vega window promote <name> --repo <checkout>` writes an uncommitted profile;
review/commit, rebuild/install, apply, then reset local edits.
`vega window toggle <name>` minimizes when active/visible, otherwise opens/raises.
Requires vega-window-tabs; success acknowledges a queued request. Focus sampling
may briefly use the previous state. See `vega window --help` for management commands.

Cmd-K toggles a console over the current layout.
Apply herdr-app.vega, herdr-app.vega-window-tabs, herdr-app.keys and herdr-app.profiles.
Tabs: proteus/ganymede/puck/rhea; io awaits herdr-core #437. Requires Python 3 and hc.
Host-side locking reuses one labelled hc keep shell across Macs, including old profile shells.
Labels: vega.window=console and
vega.window.slot=<machine>-shell. Only the selected machine is contacted.
Cmd-Alt-1…4 selects machines while open; closed, it does nothing.
Cmd-] / Cmd-[ cycles machines while the console is open; closed, it runs
agent.next / agent.prev. Cmd-1…9 and space keys stay unchanged.
New shells start in the selected machine's HOME; existing live shells keep their directory.
Cmd-K or × closes it; clicking beside it leaves it open. Esc goes to the terminal. Keep survives
client loss, not shell exit/reboot. Failed connects are retryable.

The draggable window is 80% width / half height. First open centers; later opens and
machine switches retain dropped placement. Click the console to type (herdr-app #781). Drag the empty
header; controls do not drag. Window kind ignores the popup top anchor. No slide animation.
The padded header uses opaque theme colors, active pills and shortcut hints; the overlay
has a themed border, rounded corners and shadow. Terminal opacity inherits the CURRENT WINDOW settings.
Overlay layout terminal_opacity cannot override it. Customize Cmd-K in keys.json.
The separate console profile/Karabiner rule are removed. Close any old console window
and manually disable its Karabiner rule; existing homes/local overrides are retained.
