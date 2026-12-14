vega install: recover an interrupted publication or select a previous build.

Usage:
  vega install rollback <name>   Restore one plugin, e.g. mux or vega-mux.
  vega install rollback --all    Restore all names with a previous build.
  vega install recover           Finish a journaled publication under the lock.
  vega install --help            Show this operator reference.

Public paths stay in ~/.local/bin and ~/.local/share/vega/shims/bin.
ls -l shows symlinks for those names, except vega-post: it remains a regular
executable (a hard link into its generation, or a verified copy across filesystems).
Old daemons watch that actual path; a symlink would strand them after rollback.
Publication switches current, then atomically replaces vega-post. The journal
recovers a crash between those writes; an existing vega-post is never removed first.
Artifacts and selection receipts live in $XDG_DATA_HOME/vega/install
(default ~/.local/share/vega/install). The current symlink selects a manifest.
Rollback --all includes the core and shims. Use vega for the core, shims/git
for a shim, and mux or vega-mux for a plugin.
Exact managed executable names also work, including vega_uber_capture.
Artifacts are retained for seven days, with at least the last three generations.
Selected and previous targets and recorded worker images stay longer as needed.
Uncertain worker evidence defers collection. Collection runs after publication.

An interrupted install is finished by the next install, one-name rollback or recover.
rollback --all instead aborts that publication and restores the complete old install,
even if a pending artifact is missing. This recovery also uses the journal and lock.
A missing or changed artifact fails before switching; restore that file from the
saved build, then recover. Never delete current, journal.json or a worker image.
A changed/unowned public path is preserved; resolve its ownership before retrying.
Ownership requires a matching receipt, identical new artifact bytes, or a regular
public executable whose bounded --version probe identifies this exact vega name.
Cargo package metadata alone proves nothing about the present file. Human symlinks
without matching receipts are preserved. Unproven retired paths stay, with a reason.
A collision at a required name stops publication before changing public paths.

A running vegad hands off at a quiet point. Busy activation stays pending;
installation does not force a restart. Stopped hosts stay stopped. Existing
login service paths keep working. No service-unit reinstall is required.
The existing health check may return nonzero until handoff completes.
Rollback does not reverse config, state-schema or workstation extension changes.
Examples:
  vega install rollback mux
  vega install rollback --all
  vega install recover
  vega install rollback shims/git

If rollback restores a vega older than the install command, use a saved newer core:
  $XDG_DATA_HOME/vega/install/generations/<newer-id>/vega install rollback --all
  $XDG_DATA_HOME/vega/install/generations/<newer-id>/vega install recover
With default XDG paths, start with ~/.local/share/vega/install/generations instead.
Choose rollback --all to abort a pending publication, recover to finish it.

Manual rescue needs no vega binary. Read selections/<id>/receipt.json and choose
an intact previous selection: entries maps each public name to its artifact path.
Keep receipts and journal.json for later review. With store set to the absolute
install directory (default $HOME/.local/share/vega/install):
  ln -sfn "$store/selections/<previous-selection-id>" "$store/current"
  ln -sfn "$store/current/vega" "$HOME/.local/bin/vega"
For every other receipt entry except vega-post, restore the same link: names go
under ~/.local/bin, shims/<name> under ~/.local/share/vega/shims/bin; both point
to "$store/current/<entry-key>". Selection links already point to generation files.
For vega-post, use its chosen receipt artifact as a regular file, never a symlink:
  ln "<absolute-artifact-path>" "$HOME/.local/bin/.vega-post-rescue"
  mv -f "$HOME/.local/bin/.vega-post-rescue" "$HOME/.local/bin/vega-post"
If the hard link crosses filesystems, copy that artifact to .vega-post-rescue and
chmod 755 it before the rename. Verify the chosen artifacts against receipt hashes.
Manual rescue does not reconcile install.json or a pending journal. Use a newer
saved core for normal journaled recovery when possible; keep manual edits and the
journal for operator review if recovery reports a pointer mismatch.
