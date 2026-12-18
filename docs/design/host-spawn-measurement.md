# Host process spawns: ganymede, 2026-12-18

Bead: vega-0h4c.32 (M0, host load and runaway loops).

The installed relay was sampled without root, restarts, installation or config changes.
`ps -axo pid=,ppid=,comm=` was polled with a 200 ms sleep for 120.135 s. The first snapshot
seeded the seen-PID set; subsequent new PIDs were attributed by ancestry to relay PID 5360.
The sample observed 115 new descendants, **at least 57.44/min**:

| Command | Observed in sample | Per minute |
| --- | ---: | ---: |
| git | 44 | 21.98 |
| gh | 26 | 12.99 |
| defunct, command unavailable | 18 | 8.99 |
| hc | 13 | 6.49 |
| herdr-core | 7 | 3.50 |
| bd | 4 | 2.00 |
| beads | 3 | 1.50 |

These are lower bounds: short commands and children whose parent disappears between polls
can be missed. Sampling does not identify which call site created a git process. The host
had active CI watches and coding sessions, so this is a live workload baseline, not a fully
idle host benchmark. No herdr-app process was present: an active vega mod spawn rate is
**unavailable**, not measured zero. Herdr Core terminal servers are separate from herdr-app;
their coding-agent descendants must not be attributed to UI mods.

## Changes and isolated checks

- macOS appearance reads now use CoreFoundation preferences in process, keeping the 3 s
  appearance cadence. Twenty repeated calls create zero `defaults` processes in the isolated
  regression fixture; restoring the old implementation fails the test (exit 101).
- Beads sync checks stopped state, pull deadline and local journal mtime before resolving
  repository identity. Twelve idle five-second ticks perform zero identity probes in the
  isolated fixture. A due pull, journal write or resume still validates before syncing.
  Idle/stopped projects also defer location diagnostics until work is due; read-only status still
  validates locations on demand. Restoring unconditional validation fails the test (exit 101).
- Sidebar status uses native filesystem watches of the checkout, private Git directory and
  common Git directory. The simulated warm idle minute schedules zero status commands
  (previously two per checkout). Edits coalesce behind the existing 30 s minimum gap; a
  ten-minute reconciliation repairs missed events. Watch failure retains 30 s polling.
  Restoring periodic selection fails the scheduler regression (exit 101). The cross-platform
  watcher test, run here on macOS, verifies invalidation for checkout files, the index and shared
  refs; it tests `GitWatch` directly, not the complete `git_worker` loop.

Regression failures were checked by temporarily restoring only the old `os::mode` function,
removing the new `work_due` guard from `sync::cycle`, or restoring the old `next_git` function,
respectively, while retaining the new tests. The original functions are available from the
branch's merge base with origin/main. Each targeted `cargo test` invocation exited 101;
then the fixed source was restored and the targeted tests exited 0.

The isolated results are checks of specific paths, not a measured total host after rate.
GitHub CI checks, remote sync, sidebar renewals and other live work still create processes.
The installed relay and UI were left untouched. The full idle target (a few spawns/minute)
has not been demonstrated by this sample.

## UAC measurement after installation

After the UAC installs/restarts the new version, repeat the same sample with the new relay
PID. Allow cold caches to warm. Record active CI watches, project/checkouts and whether
herdr-app is running, and compare equal workloads. Measure an idle interval separately from
active work; run for at least ten minutes to include reconciliation. For the mod measurement,
start from the actual herdr-app PID; do not select a process by searching its full command
line, which can match an agent prompt mentioning herdr-app. Keep UI startup separate from
steady state. Record whether `vega.read-model` is enabled.

A read-only sampler (replace PID arguments with the actual relay and, if running, app PIDs):

```sh
nice -n 10 python3 - 5360 <<'PY'
import collections, json, subprocess, sys, time
roots = {int(pid) for pid in sys.argv[1:]}
seen, counts = set(), collections.Counter()
start, first = time.monotonic(), True
while time.monotonic() - start < 120:
    rows = {}
    for line in subprocess.check_output(
            ['ps', '-axo', 'pid=,ppid=,comm='], text=True).splitlines():
        fields = line.strip().split(None, 2)
        if len(fields) == 3:
            pid, ppid, command = fields
            rows[int(pid)] = (int(ppid), command)
    for pid, (parent, command) in rows.items():
        if pid in seen:
            continue
        seen.add(pid)
        if first:
            continue
        visited = set()
        while parent not in roots and parent in rows and parent not in visited:
            visited.add(parent)
            parent = rows[parent][0]
        if parent in roots:
            counts[(parent, command.rsplit('/', 1)[-1])] += 1
    first = False
    time.sleep(.2)
elapsed = time.monotonic() - start
print(json.dumps({'seconds': elapsed, 'lower_bounds': [
    {'root': root, 'command': command, 'observed': n, 'per_minute': n * 60 / elapsed}
    for (root, command), n in counts.most_common()]}, indent=2))
PY
```
