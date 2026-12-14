Small terminal dashboard using only the local vegad API. Unix only.

Usage: vega tui [--host <label>]
  --host <label>  UI registry label (default: hello.host, else local); local endpoint
  -h, --help     Show this help
  -v, -V, --version  Show the build version
  --skill        Print the agent guide

Keys:
  Tab, 1–4       Terminals / attention / notes / machines
  Up/down, j/k   Move selection
  /              Edit filter; Enter finishes, Esc clears
  f, Enter       Request API focus on the selected terminal
  q, Ctrl-C      Quit, including while vegad is unavailable

The selected terminal ID is shown; attachment is not available in the API.
Only toast is advertised. Focus requires another capable registered UI.
No notes are marked read or cleared. Own key input is reported as human input.
No daemon is started. Lost connections retry with 100 ms to 5 s backoff.
XDG_RUNTIME_DIR, XDG_STATE_HOME and HOME resolve the socket via vega-api.

Examples:
  vega tui
  vega tui --host workstation
