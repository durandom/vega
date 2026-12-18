Git calls get/store/erase with credential protocol on stdin. Stdout is a
private credential pipe, never agent output. Errors use stderr and exit 1.
store/erase discard input; no token cache or plaintext files are created.

get connects to ganymede, then proteus on SSH exit 255 (connection/auth failure).
serve --caller HOST is an admin-host authorized_keys forced command; the
caller comes from that trusted command, never the request. Admin policy is
sentinel-git-credentials.json in the Vega config directory.

Examples (UAC wiring; never invoke get/serve with real secrets in agent tools):
  git -c credential.helper= -c 'credential.helper=!vega secrets git-credential' -c credential.useHttpPath=true push
  vega secrets git-credential serve --caller triton

See plugins/secrets/README.md (Operator wiring) for authorized_keys, App policy
and noninteractive HTTPS configuration. Never use a terminal/mail transport.
