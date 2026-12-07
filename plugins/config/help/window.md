Examples:
  vega window
  vega config apply herdr-app.profiles
  vega window status

Profiles must be applied first. Opens $XDG_CONFIG_HOME/herdr-app-<name> (default
~/.config/herdr-app-<name>); reuses live labelled terminals and starts missing ones.
No arguments lists profiles. --skill prints the guide; -v/-V/--version prints version.

Manage tabs: add <name> --machine <machine|local>; rename <name> <id> <title>;
move <name> <id> <1-based-index>; close <name> <id>; reset <name>.
show <name> prints effective config, overlay and applied repo → effective diff JSON.
promote <name> [--repo <checkout>] writes a working-tree edit (default: current directory).
Example: vega window promote status --repo ~/src/vega

`vega window toggle <name>` minimizes the profile when its window is visible and active;
otherwise it raises it. A closed profile opens with its labelled terminals reused.
Requires vega-window-tabs; reapply profiles after upgrading its mod. Toggle is queued
in the app, so CLI success means the request was accepted, not an observed focus change.

Cmd-K toggles an in-window console overlay (not a profile). Apply herdr-app.vega,
herdr-app.vega-window-tabs, herdr-app.keys and herdr-app.profiles after upgrading.
Small tabs select proteus/ganymede/puck/rhea; io is excluded until herdr-core #437.
It reuses the same labelled hc keep shell on each machine, including old profile shells,
from any Mac. Python 3 and hc are required on the selected machine.
Cmd-Alt-1…4 selects proteus/ganymede/puck/rhea while the console is open; these keys
do nothing when closed. Cmd-] / Cmd-[ cycles machines while the console is open,
regardless of focus; closed, it runs agent.next / agent.prev. Normal Cmd-1…9 and space keys stay unchanged.
New shells start in the selected machine's HOME; existing live shells keep their directory.
Cmd-K or × closes it; clicking beside it leaves it open. Esc stays with the terminal.
The draggable window overlay is 80% width / half height. First open is centered;
it reopens where dropped, including when switching machines.
Click the console to type (herdr-app #781). Drag the empty header area; tab and close controls do not drag.
Herdr's window kind does not support the popup top anchor. No slide animation.
The padded header uses opaque theme colors, active pills and shortcut hints; the overlay
has a themed border, rounded corners and shadow. Terminal opacity inherits the window's
settings and cannot be set independently by an overlay. Keep survives client loss, not shell exit/reboot.
The separate console profile and optional global Karabiner rule are no longer shipped.
Close a previously applied console window and manually disable its Karabiner rule.
Existing homes and local overrides are retained. Customize Cmd-K in herdr-app/keys.json.
