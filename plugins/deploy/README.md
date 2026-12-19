# vega deploy

Rolls vega out to saved SSH machines. It shows which commit and vegad each machine runs, and builds and
installs a pushed branch (`main` by default) on a target over SSH, then applies the vega config there.

Fleet discovery uses `hc machine ls`. hc's boolean `via` field marks command transports:
status shows those rows as unsupported without probing them; apply skips selected
via machines with a warning and continues with SSH targets. If all selected targets
use via, apply reports zero deployments. Corporate/inbox-only hosts cannot deploy to
private hosts. This plugin never adds machines or changes their transport profiles.

Before changing a target, deploy runs a read-only provisioning probe. `apply --all`
reports machines without vega as `not provisioned` and skips them. An explicit
Unix target can still bootstrap a fresh install. Native Windows without the Unix
runtime is also `not provisioned` until a native deploy lane is available; a failed
Unix probe is classified this way only after confirming `cmd.exe` with a reserved
exit-code probe. Connection, probe and installation failures remain failures.

Commands: `vega deploy`, `vega deploy apply <machine>|--all [--from-branch <branch>]`.

`apply` fetches and fast-forwards the selected pushed branch, defaulting to `main`. It checks out an
existing local branch or creates one from the fetched commit; a fresh host clones that branch. A
divergent branch fails before installation. For example:

```sh
vega deploy apply ganymede --from-branch my-fix
vega deploy apply ganymede # return its checkout to main
```

The checkout stays on the selected branch. If no checkout has `main` checked out, vegad gitsync skips
main's fast-forward ([git-sync.md](../../docs/design/git-sync.md)). `vega deploy` status always compares
against pushed `main`, including after a feature branch deploy. Config overrides and `vega config apply`
still run after installation; install-cli's restart fallback and deploy's stopped-vegad start still apply.

If this host has a `[symbols]` section in `theme.toml`, apply replaces just
that section on the target. The target keeps its other settings. Missing
source symbols leave the target alone. An invalid source stops deployment
before installation. A target merge error fails deployment after config apply
and the relay check. See [theme symbols](../../docs/design/theme-symbols.md).

Design: [upgrade.md](../../docs/design/upgrade.md) (deploy targets), [vegad.md](../../docs/design/vegad.md).

Agent guide: `vega skills deploy`
