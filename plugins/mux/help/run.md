Programs run in the background without an agent parent. Without --tab the UI
is left alone. --keep requests hc retention independently of UI availability.

With --tab, ask the running herdr-app on the program's host to open a tab.
This requires hc. Omit parent, role, harness, mode, window and layout labels.
The app enables retention and can create a space. If placement fails, the
program has already started. Inspect it with vega mux ls --json before retrying.
JSON describes the program at launch. Placement warnings go to stderr.

Examples:
  vega mux run --json --keep --name console --
  vega mux run --json -- sh -c 'echo ready; read line'
  vega mux run --tab --name dashboard -- top
  vega mux run --tab --name console -- powershell.exe -NoLogo

From a Unix coordinator, add --machine <host> before -- to run there.
