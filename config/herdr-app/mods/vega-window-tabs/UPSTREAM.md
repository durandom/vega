# Upstream snapshots

Forked from the installed herdr-app 0.1.15 on 2026-11-13 (read-only sources):

- `mods/tabs/main.js`: SHA256 `d1368ee4c1dd588adca3c20e015f8bf41c7e99e4b9591c910cc4aba14c90fe26`
- `mods/changes/main.js`: SHA256 `887b1ac632eef05b593da30dc7d1db92950b10174b2d7f9797de13dc5a894b21`
- Four `tabs/win-*.svg` icons and `changes/changes.svg` copied unchanged.

`tabs.js` keeps stock pill styling, scrolling, press/release gestures and window
controls. Its adapter uses profile layout groups, direct slot terminals and
`vega window` mutations instead of machine-space tabs. The passive title and
pill-level double-click rename avoid a competing label click target during drag.
Stable IDs retain the drag source across renders; full profile positions include
optional groups absent from the layout. The Config button replaces the stock
Files/Changes toggles; panel persistence is not needed for this dialog. `main.js`
owns input, machine choice and persistence. Space menus and native tab status
dots are omitted because composition groups have neither native tabs nor panes.

`diff.js` extracts changes' line numbering, tab expansion, row rendering and
virtualized, horizontally scrollable viewport. It has no git commit controls.
`window show` supplies a unified diff of the canonical applied repo profile and
its effective local overlay; this is the same base that Promote validates.

To rebase, compare the snapshots by hash, port stock render/gesture changes to
`tabs.js` and `diff.js`, then run fake mod tests and `scripts/check-mods.sh`.

Console keyboard/frame research (2026-12-07, installed `herdr.d.ts` and read-only
herdr-app `src/keys.rs`, `src/mods.rs`, `src/window.rs`): keys.json accepts only
`global`, `terminal`, `layout:<name>` and `mod:<name>` sections. Layout overlays
with terminals do not have an Overlay key context; `mod:<name>` covers the header,
not the focused shell. Cmd-Alt-1…4 remains dedicated to console selection. Cmd-[ / Cmd-] dispatch
console-prev/next through the opener, which checks focused(): only pane:null and
the exact displayed console terminal cycles machines; otherwise run(agent.prev/next).
`nextCommand()` receives commands broadcast to shown copies of the named mod;
only the opener listens, and session ownership prevents other copies acting.
Header clicks use their overlay ID because each copy has a separate JS runtime.
Omitting `frame: "none"` enables Herdr's theme popover background, border, rounded
corners, shadow and occlusion around the whole layout overlay.

Console window research (2026-12-07): `window/movable.rs::render_window` uses
the saved keyed place or centers; it does not read the popup `top` anchor.
Use kind: "window", key: "vega-console" without `at`, keeping the 80% / half size.
`run("pane.focus", {terminal})` after opening gives its terminal the keyboard.
Header controls stop left mouse-down propagation; empty header space can drag.
