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

Cmd-K toggles a console popup over the current layout. Apply herdr-app.vega,
herdr-app.vega-window-tabs, herdr-app.keys and herdr-app.profiles after upgrading.
On open it discovers labelled console shells on proteus/ganymede/puck/rhea, ordered
by machine then slot number, from any Mac. io awaits herdr-core #437. Python 3 and hc
are required. Unavailable hosts are reported; reopen to retry discovery.
+ opens a machine dropdown; choosing adds a new independent hc keep shell, including
multiple shells per host. The first uses vega.window.slot=<machine>-shell; later ones
use <machine>-shell-<n>, all with vega.window=console. Host locking serializes allocation.
An empty inventory starts one default shell. Tab × immediately ends that shell; at least
one tab stays. Cmd-Alt-1…9 selects tab N, Cmd-] / Cmd-[ cycles tabs while open, regardless
of focus. Closed, numbered keys do nothing and brackets run agent.next / agent.prev.
New shells start in HOME; existing shells keep their directory. Keep survives client
loss, not shell exit/reboot. Ordinary Cmd-1…9 and space keys stay unchanged.
Shrink/grow buttons step through Compact, Normal (80% width / half height), Large and
Near full. Tooltips show the next size, ends are disabled, and size persists locally.
Cmd-K, header × or clicking beside closes the popup without ending shells. Esc stays
with the terminal. Switching, adding, ending and resizing retain popup terminal focus.
The popup cannot drag; CONSOLE_KIND = "window" in console.js keeps draggable keyed
placement but needs a click to type until herdr-app #781. No slide animation.
The header uses theme colors; terminal opacity inherits the current window settings.
The separate console profile/Karabiner rule are removed. Close old console windows
and manually disable old Karabiner rules; existing homes/local overrides are retained.
Customize Cmd-K in herdr-app/keys.json.
