---
name: vega-ci
description: Watches CI for PRs and branches on GitHub or Forgejo/Gitea, and GitHub Actions runs triggered by an issue or dispatch. Vegad shares one poller per host and delivers verdicts by mail. Use when waiting for CI, PR checks or issue-triggered workflows instead of polling gh or tea.
---

# vega ci: wait for CI without polling

Vegad shares one poller per host. Never poll gh or tea in a loop.

```
vega ci watch                # the current branch of this checkout
vega ci watch 42             # PR or GitHub issue #42 of this checkout's repo
vega ci watch o/r#42         # any repo; also a PR or issue URL
vega ci watch --issue 42 -R o/r   # select a GitHub issue directly
```

Vegad mails each new head verdict and PR merge or close. Read it with `vega post inbox`.
For a GitHub issue, vegad mails each completed workflow triggered after registration, with its jobs,
URL and any Fullsend terminal outcome. Runs that did not route an agent are grouped in the next
verdict mail or sent after 10 min. The issue watch ends at close.
Queued or approval-waiting GitHub workflows block green. Vegad also mails when a PR needs a rebase
or a run is stuck with all jobs done. For a dispatched workflow, watch the run directly.

```
vega ci watch --run 38721967731                # the id ends the run URL gh workflow run prints
vega ci watch --workflow deploy.yml --ref main # the newest dispatched run, from 10 min before
```

An idle sentinel awaiting a verdict shows as `waiting`. After the mail, act and report with
`vega post done`.

- `vega ci`: cached watches, verdict and bucket counts; GitHub rate limit. No API call.
- `vega ci show <target>`: the checks of the current head, failed first.
- `vega ci unwatch [<target>]`: stop early. A watch also ends when your pane closes.
- After a red mail: one `gh run view <id> --log-failed` for the failed job (GitHub), or the failed
  check's link in the PR (Forgejo), not a loop.
- After a red verdict, fix and push at once. If the repository refuses that push while the red run
  still continues, cancel it (`gh run cancel <id>`), then push; do not wait for it to finish. Wait
  only behind a `vega ci watch`, never with a polling loop.
- A Forgejo check that says `Pending approval` waits for a maintainer's `/ok-to-test` comment.
