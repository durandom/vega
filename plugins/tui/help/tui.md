Terminal dashboard and attachment through the local vegad API. Unix only.

Usage: vega tui [--host <label>]
       vega tui --attach <terminal> [--observe]
  --attach <terminal>  View a local terminal through vegad. Ctrl+] detaches.
  --observe      Read only. No input or resize reaches the terminal.
  --host <label>  UI registry label (default: hello.host, else local); local endpoint
  -h, --help     Show this help
  -v, -V, --version  Show the build version
  --skill        Print the agent guide

Dashboard keys:
  Tab, 1–4       Terminals / attention / notes / machines
  Up/down, j/k   Move selection
  /              Edit filter; Enter finishes, Esc clears
  f, Enter       Request API focus on the selected terminal
  q, Ctrl-C      Quit, including while vegad is unavailable

Attach uses the displayed terminal ID and requires api.ui on its local hc host.
Interactive attachment sends input and resize directly to the live terminal.
It exits on disconnect. Use Ctrl+] to leave the program running.

The dashboard registers for toast, reports its own key input as human input,
and retries lost connections with 100 ms to 5 s backoff. Focus needs another
capable UI. Notes stay unread. Neither mode starts vegad.
XDG_RUNTIME_DIR, XDG_STATE_HOME and HOME resolve the socket via vega-api.

Examples:
  vega tui
  vega tui --host workstation
  vega tui --attach t7 --observe
