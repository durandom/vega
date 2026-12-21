# Build sentinels on triton

Status: proposed, 2026-12-21. [Task](vega-bead:vega-w60ws.4.4.12) ·
[Slayer decision](vega-bead:vega-w60ws.4.4.11). Central Dolt activation waits
until **zero sentinels run as mhild**. Orrery owns the host and retains
`mhild` for administration. The Vega UAC reports that Orrery created `builder`
(UID/GID 1001, `/home/builder` mode 0700, locked password, no sudo or SSH keys).

## One core and relay, owned by builder

Keep `vega mux spawn --machine triton`. On ganymede replace the saved hc machine
with `hc machine add --name triton triton-builder`. The SSH alias logs in as
`builder`. Keep the admin alias out of hc. Use the builder login's default hc
session, matching Vega binaries and one builder vegad with `VEGA_POST_HOST=triton`.
The [machine label must match Post](hc-migration.md#machine-names-are-registry-hosts-slayer-2026-11-07-vega-0h4c19).
This targets today's hc route. Revisit [Rex onboarding](vega-bead:vega-105f.19.4)
before changing the mux on this host.

[Remote spawn](../../plugins/mux/src/hc_spawn.rs) runs `vega-mux prepare` through
machine exec, then `terminal.run`, then [records lineage](../../plugins/mux/src/remote_spawn.rs)
on that same machine through the [hc adapter](../../crates/vega-herdr/src/mux/hc.rs). Wrapping only Codex would leave worktree hooks, terminal
control and parent records under the sudo account. SSH starts the builder core.
Use the [user relay starter](../../plugins/post/README.md) and check the running
daemon separately. Keep HOME, XDG state, sockets and PATH private to builder.

After approval, guard spawn and recovery **before preparation**. Require the
approved SSH target and an effective UID 1001 check over the same core. Reject
stale aliases, via transports, failed probes, non-builder paths and overrides
of identity, agent sockets or home. Validate the resolved checkout and worktree
on the target. Cover local and resumed launches too. These checks detect mistakes.
Orrery must remove all sentinel access to the admin account, including via
forwarded agents, privileged groups and shared writable startup files.

## Grants for the first lane

| Grant | Owner and scope |
| --- | --- |
| SSH | Ganymede UAC only → `builder@triton` over the tailnet. Use a dedicated login key whose private half stays on ganymede. Orrery controls authorized keys outside builder's writable home. Allow only this key from ganymede's tailnet address, with [forwarding and PTY disabled](https://man.openbsd.org/sshd.8#AUTHORIZED_KEYS_FILE_FORMAT). Pin the host key and identity, disable agent forwarding and shared SSH control sockets. No reverse SSH grant. |
| Post | Builder uses `vega post keygen` for a fresh **host** nkey in its own config, mode 0600. The broker operator binds only its public identity to `triton` after retiring the old binding. Pin the broker URL for the CLI and relay. Allow the scoped permissions below. |
| Codex | The Slayer authorizes a separate build-only Codex login as builder via `codex login --device-auth` in a private operator session. Check `codex login status` and a test turn. No copied login, API key, account-wide integrations or codes in mail. |

For Post, retain the [host role's](../../plugins/post/src/auth.rs) own
`VEGA_INBOX_triton` consumer, acknowledgement and subscription rights,
`_INBOX_triton.>` replies, own history publication, catalog and registry reads
and `$KV.VEGA_REGISTRY.triton.>` writes. Limit mail publication to
`vega.inbox.ganymede.*.triton` and `vega.inbox.triton.*.triton`. No
command or quarantine grants, admin, viewer or backup roles. This narrower broker policy
needs explicit operator wiring and a denial test. The current standard host
renderer grants wider mail and command rights. [Inbox-only quarantine](vegad.md#quarantine-inbox-only-replies)
strips typed completion. All lanes sharing builder can exercise its grants.
Keep estate credentials, privileged groups, admin sockets, service volumes,
Beads credentials and remote machine profiles out of this account.

## Provision and prove

1. Seed a builder-owned clone under `/home/builder/src` from a reviewed Git
   bundle supplied by ganymede. Keep the canonical credential-free origin.
   Ganymede fetches finished branches over the same inbound SSH connection.
   No GitHub key or push grant. Use builder-owned Worktrunk worktrees, approved
   hooks and mise trust. Provide Git identity, hc, Vega, Codex, `wt`, mise,
   [pinned Rust](../../rust-toolchain.toml), [nextest and nats-server](../../mise.toml),
   native build tools, Python 3.9+ and Node. Give builder its own rustup,
   Cargo registry, Git and compiler caches, per-worktree targets and temporary
   space. Prewarm dependencies from approved sources. The UAC supplies bead
   text and records progress.
2. Pause launches on every controller. Drain old terminals and workers,
   including detached sessions. Removing an hc machine leaves terminals
   running. Retire old saved routes, automatic relay starts and the old
   relay. Reconcile pending mail and isolate old inbox history, registry
   records and pane IDs before reuse. Only then enable the builder route.
3. Prove a fresh spawn, reconnect and recovery from ganymede. Check the
   core, vegad, harness and tool UIDs with `ps`. Have Orrery audit sudo
   policy and groups and confirm no mhild sentinels remain. Require denied
   sudo, a clean `nice mise run check` exit 0 in the new worktree, parent
   mail delivered through `vega post inbox` and a typed `done` received back.
   On failure pause triton, revoke the new grants and route work to rhea.
   Never fall back to mhild.

Checked on rhea against hc 0.1.23 machine add/rm and exec help, Codex login
help and the linked source. Triton access, SSH restrictions, broker ACLs,
authentication and the end-to-end checks remain unverified.
