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

The console has plain `hc run --keep` shells on proteus, ganymede, puck and rhea.
They persist across client closes and are reused from other Macs with those machines
registered. io is excluded until herdr-core #437 is fixed. Keep retains a shell after
client loss; it does not restore a shell process after reboot or after exiting it.
On macOS its first open seeds window.json at the main display's top edge, 80% width, horizontally centered,
and half height, in logical points. Existing window.json is never overwritten.
The console sets terminal_opacity = 0.9 in its profile (0..1), with a clear
background and window blur; adjust it in the local profile, reapply, then run
vega window console to regenerate the layout of an already-open window.
The OS may constrain placement around its menu bar. Subsequent opens restore the
app's saved frame; it does not follow the pointer or enforce the top frame again.
Other platforms need a manually saved window.json before opening the console.
This native fallback uses normal window level and minimize/raise: no always-on-top,
slide animation or true hide. Minimize can show the window in the Dock. An inactive
console is raised rather than minimized. Window focus is sampled by herdr-app; an
immediate toggle during a focus transition can use its previous focus state.

The in-app key is `cmd-k` in herdr-app/keys.json (`vega.console`, remapped for profiles).
Change that key in the local config source and apply herdr-app.keys and herdr-app.profiles.
For a global hotkey, the repo ships config/karabiner/vega-console.json. Copy it to
~/.config/karabiner/assets/complex_modifications/ and enable its rule in Karabiner
manually. Nothing applies it automatically. Its default is Cmd-K (`key_code: k`,
mandatory `command` modifier); change `from.key_code` and modifiers to customize.
A global Cmd-K steals Cmd-K from other apps, including Slack, browsers and VS Code.
Leave the Karabiner rule disabled to keep the shortcut limited to herdr-app.
The shell command expects vega at ~/.local/bin/vega; adjust it for another install.
