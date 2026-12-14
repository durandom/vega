Installs vegad's login starter: launchd on macOS, a systemd user unit on Linux.
Runs `relay start` once; no supervisor, restart policy or hc-core changes.
Installation takes effect at the next login. It never starts, stops, restarts or
signals vegad. Linux reads the unit on the next user-manager start; an existing
session or lingering can keep that manager alive across logins.

Pins HOME, PATH, XDG config/data/state/cache and runtime directories, and registry
host identity. PATH uses this fixed order (duplicates removed): vegad's directory,
vega's directory, ~/.local/bin, ~/.local/share/mise/shims if present, existing
Homebrew bin/sbin directories (/opt/homebrew, /home/linuxbrew/.linuxbrew,
/usr/local), then /usr/bin, /bin, /usr/sbin, /sbin. No shell PATH snapshot,
version-pinned mise tool directories or agent-only shims. `relay start` uses the
same list. Keep daemon tools in these locations; mise shims follow tool upgrades.
Reinstall replaces an old snapshot PATH for the next login. `relay status` warns
about missing pinned PATH directories; JSON exposes login_service.warnings.
Warnings are advisory and do not change the status exit code. A clean service environment
clears terminal selectors, including HC_*, REX_* and HERDR_*.
Broker and Dolt settings stay in ~/.local/state/vega/vegad.env.
Always pins the resolved VEGA_POST_HOST, preserving an existing vegad.env host unless
explicitly overridden. When a broker is configured, warns if the registry cannot verify
that host (first install and unavailable registry included; an inbox-only host skips the check by design). Check this warning before
continuing to use the relay. If the hostname differs from the registry host (for example
io-wsl versus io), install with VEGA_POST_HOST=io; hc machine names must equal that host.
An old supervising vega.post-relay unit is left unchanged and install fails with a hint.

macOS automatic startup requires GUI login; SSH-only hosts can use `relay start`.
Linux boot before login needs separately configured `loginctl enable-linger <user>`;
installation does not enable lingering. Provision the mux server separately.

Examples:
  vega post relay install
  VEGA_POST_HOST=io vega post relay install
  vega post relay status --json
  vega config infra

Way back: `vega post relay uninstall` removes future login startup, leaving vegad
and its pinned env unchanged. A loaded one-shot starter expires at logout.
Use `relay start` for an explicit start now. The app mod remains a fallback.
