# Beads TUI clients to fork for vega

## TLDR

**Fork [btui](https://github.com/AndreasDellrud/beads-tui), then merge its browser components into
`plugins/tui` as a Work mode. Keep vega's socket networking and terminal attachment.** Btui is a
small, recently released Rust/Ratatui client with mouse interaction and an explicit replaceable
read interface. Its build and all 152 tests passed here. It needs project aggregation and vega's
Work model; it does not already solve those requirements.

**Fallback: [beady-eye](https://github.com/CodeForBreakfast/beady-eye)** if existing simultaneous
multi-project trees matter more than keeping the fork small. It has mouse input, standard
Apache-2.0 licensing and current bd access, but roughly 19 times the measured source volume,
additional watcher/gate/write subsystems, and a failing no-Git PTY fixture in this environment.
Neither candidate implements vega's journalled Go/Hold/Clear protocol today.

Research date: **2026-12-21 UTC**. [Task](vega-bead:vega-kpk7f.9). This is a fork recommendation,
not approval to change steering rules, enable live mode or replace herdr-app immediately.

## What was checked

The survey follows the upstream [community list](https://github.com/gastownhall/beads/blob/main/docs/community-tools.md),
including its historical section, [UI discussion 276](https://github.com/gastownhall/beads/discussions/276),
GitHub repository searches for [beads tui](https://github.com/search?q=beads+tui&type=repositories)
and [beads tui language:Rust](https://github.com/search?q=beads+tui+language%3ARust&type=repositories),
and Gas Town/Gas City.
Twenty-one client repositories were cloned outside the vega checkout and inspected. No upstream
code, bundled dependencies or generated artifacts are included in this change.

[Codeberg](https://codeberg.org/explore/repos?q=beads) was searched too, but the web search tool reports its domain blocked by robots.txt;
no independently verified Codeberg candidate was established. That coverage is **unknown**,
not evidence that no such client exists. Backend rewrites such as
[`br`](https://github.com/Dicklesworthstone/beads_rust) and
[`beads-rs`](https://github.com/fwindolf/beads-rs) are not UI fork targets: vega needs to keep
its installed bd client and both current storage modes.

Dates below are default-branch commit dates and GitHub release publication dates, normalized
to UTC. `—` means `/releases/latest` returned 404; it does not mean there are no tags or other
package releases. Commit links pin the inspected code. Activity is the number of commits seen
since 2026-11-21 in a shallow history; `≥` marks a lower bound, not a complete activity count.
Recent work is an activity signal, not proof of maintenance quality or compatibility.

## Repositories, licenses and activity

Standard MIT and Apache-2.0 license texts permit modified forks under their notice/redistribution
terms; retain those files and attribution. A public repository, an SPDX-looking badge or a
manifest field alone is weaker evidence than an accompanying grant. Entries with missing grants
or restrictive riders are screened out of the recommended fork targets.

| Client / language | License evidence | Last inspected commit (UTC) | Latest GitHub release (UTC) | Recent commits seen |
| --- | --- | --- | --- | --- |
| [btui](https://github.com/AndreasDellrud/beads-tui) / Rust | [MIT](https://github.com/AndreasDellrud/beads-tui/blob/28e03140d32deb9363da05ef4bd11640fd15ea99/LICENSE) | [28e03140](https://github.com/AndreasDellrud/beads-tui/commit/28e03140d32deb9363da05ef4bd11640fd15ea99) · 2026-12-14 | [v0.5.0](https://github.com/AndreasDellrud/beads-tui/releases/tag/v0.5.0) · 2026-12-14 | 2 |
| [beady-eye](https://github.com/CodeForBreakfast/beady-eye) / Rust | [Apache-2.0](https://github.com/CodeForBreakfast/beady-eye/blob/c5612cbcf3d64e1bfedc5f3e1428e0cb9b231d3d/LICENSE) | [c5612cbc](https://github.com/CodeForBreakfast/beady-eye/commit/c5612cbcf3d64e1bfedc5f3e1428e0cb9b231d3d) · 2026-12-21 | [v0.54.0](https://github.com/CodeForBreakfast/beady-eye/releases/tag/v0.54.0) · 2026-12-18 | ≥50 |
| [bsv](https://github.com/bglenden/bsv) / Rust | [MIT](https://github.com/bglenden/bsv/blob/50fdfc303282ccecdb6fe58898a168b784981d26/LICENSE) | [50fdfc30](https://github.com/bglenden/bsv/commit/50fdfc303282ccecdb6fe58898a168b784981d26) · 2026-01-21 | — | 0 |
| [beads-tui (davidcforbes)](https://github.com/davidcforbes/beads-tui) / Rust | [MIT file; manifest also offers Apache-2.0](https://github.com/davidcforbes/beads-tui/blob/da725b970e5a02faeea21d0d3dade829e36f8967/LICENSE) | [da725b97](https://github.com/davidcforbes/beads-tui/commit/da725b970e5a02faeea21d0d3dade829e36f8967) · 2026-01-18 | — | 0 |
| [perles](https://github.com/zjrosen/perles) / Go | [MIT](https://github.com/zjrosen/perles/blob/33c9fab685fa4190fcd6e8d42530ab36620fe062/LICENSE) | [33c9fab6](https://github.com/zjrosen/perles/commit/33c9fab685fa4190fcd6e8d42530ab36620fe062) · 2026-12-19 | [v0.9.2](https://github.com/zjrosen/perles/releases/tag/v0.9.2) · 2026-12-20 | ≥12 |
| [b9s](https://github.com/vanderheijden86/b9s) / Go | [MIT](https://github.com/vanderheijden86/b9s/blob/de18400ee03e7081ce58c4867c94764bd7e2c7ac/LICENSE) | [de18400e](https://github.com/vanderheijden86/b9s/commit/de18400ee03e7081ce58c4867c94764bd7e2c7ac) · 2026-12-19 | [v1.4.0](https://github.com/vanderheijden86/b9s/releases/tag/v1.4.0) · 2026-12-10 | ≥13 |
| [Mardi Gras / mg](https://github.com/quietpublish/mardi-gras) / Go | [MIT](https://github.com/quietpublish/mardi-gras/blob/63e5521df43b3d2ed1a5688b2cbfe5d5cc186b70/LICENSE) | [63e5521d](https://github.com/quietpublish/mardi-gras/commit/63e5521df43b3d2ed1a5688b2cbfe5d5cc186b70) · 2026-12-13 | [v0.36.0](https://github.com/quietpublish/mardi-gras/releases/tag/v0.36.0) · 2026-10-10 | ≥1 |
| [LazyBeads / lb](https://github.com/lesliesrussell/lazybeads) / Go | [MIT](https://github.com/lesliesrussell/lazybeads/blob/831bdca88cb5d537297adc6aa393f69cc0db189b/LICENSE) | [831bdca8](https://github.com/lesliesrussell/lazybeads/commit/831bdca88cb5d537297adc6aa393f69cc0db189b) · 2026-09-28 | [v0.2.0](https://github.com/lesliesrussell/lazybeads/releases/tag/v0.2.0) · 2026-09-28 | 0 |
| [loom](https://github.com/grantlucas/loom) / Go | [MIT](https://github.com/grantlucas/loom/blob/4e5a44ea6b17dda2002a1ea058da429a3d8e6103/LICENSE) | [4e5a44ea](https://github.com/grantlucas/loom/commit/4e5a44ea6b17dda2002a1ea058da429a3d8e6103) · 2026-12-11 | [v1.1.3](https://github.com/grantlucas/loom/releases/tag/v1.1.3) · 2026-12-11 | ≥7 |
| [abacus](https://github.com/ChrisEdwards/abacus) / Go | [MIT](https://github.com/ChrisEdwards/abacus/blob/96eadcc6ee9a5454471047c3632377f0361e1453/LICENSE) | [96eadcc6](https://github.com/ChrisEdwards/abacus/commit/96eadcc6ee9a5454471047c3632377f0361e1453) · 2026-10-29 | [v0.12.0](https://github.com/ChrisEdwards/abacus/releases/tag/v0.12.0) · 2026-06-15 | 0 |
| [Beads TUI (gm2211)](https://github.com/gm2211/beads-tui) / Python | [MIT](https://github.com/gm2211/beads-tui/blob/0f3c6345043a6047cd3d813ba41b2f87c6831226/LICENSE) | [0f3c6345](https://github.com/gm2211/beads-tui/commit/0f3c6345043a6047cd3d813ba41b2f87c6831226) · 2026-03-31 | — | 0 |
| [bvr (rbb)](https://github.com/rbb/beads_viewer_rust) / Rust | [No license grant found](https://github.com/rbb/beads_viewer_rust/blob/99a96712df0bb2f824241eb9c161bc6054a4c707/Cargo.toml) | [99a96712](https://github.com/rbb/beads_viewer_rust/commit/99a96712df0bb2f824241eb9c161bc6054a4c707) · 2026-05-19 | — | 0 |
| [beads-tui (bobisme)](https://github.com/bobisme/beads-tui) / Rust | [MIT declared; no license file](https://github.com/bobisme/beads-tui/blob/cac95c3c59ef265acf79541b0b5822e92923e757/Cargo.toml) | [cac95c3c](https://github.com/bobisme/beads-tui/commit/cac95c3c59ef265acf79541b0b5822e92923e757) · 2026-02-28 | — | 0 |
| [taskr](https://github.com/yoophi/taskr) / Rust | [MIT claimed in README; no license file/manifest grant](https://github.com/yoophi/taskr/blob/72c9838433151a33e247e3a605059905498bb8b0/README.md) | [72c98384](https://github.com/yoophi/taskr/commit/72c9838433151a33e247e3a605059905498bb8b0) · 2026-05-31 | — | 0 |
| [bvr (Dicklesworthstone)](https://github.com/Dicklesworthstone/beads_viewer_rust) / Rust | [MIT plus restrictive rider](https://github.com/Dicklesworthstone/beads_viewer_rust/blob/b42301094c862ff29340ea8130cb72445fb6af79/LICENSE) | [b4230109](https://github.com/Dicklesworthstone/beads_viewer_rust/commit/b42301094c862ff29340ea8130cb72445fb6af79) · 2026-12-17 | [v0.5.0](https://github.com/Dicklesworthstone/beads_viewer_rust/releases/tag/v0.5.0) · 2026-11-22 | ≥13 |
| [beadstui / bt](https://github.com/seanmartinsmith/beadstui) / Go | [MIT plus restrictive rider](https://github.com/seanmartinsmith/beadstui/blob/46e8a5b3c0fb56d570565c700be8dac562802174/LICENSE) | [46e8a5b3](https://github.com/seanmartinsmith/beadstui/commit/46e8a5b3c0fb56d570565c700be8dac562802174) · 2026-12-03 | [v0.1.2](https://github.com/seanmartinsmith/beadstui/releases/tag/v0.1.2) · 2026-05-26 | ≥2 |
| [beads_viewer / bv](https://github.com/Dicklesworthstone/beads_viewer) / Go | [MIT plus restrictive rider](https://github.com/Dicklesworthstone/beads_viewer/blob/841b7ca43f3d0642ebb242e26d4e57308e9b6ebf/LICENSE) | [841b7ca4](https://github.com/Dicklesworthstone/beads_viewer/commit/841b7ca43f3d0642ebb242e26d4e57308e9b6ebf) · 2026-12-16 | [v0.30.0](https://github.com/Dicklesworthstone/beads_viewer/releases/tag/v0.30.0) · 2026-12-14 | ≥64 |
| [bdui](https://github.com/assimelha/bdui) / TypeScript | [No license grant found](https://github.com/assimelha/bdui/blob/d8f991d528d1a904ae17271ec2d9b2ab0f8b25f7/package.json) | [d8f991d5](https://github.com/assimelha/bdui/commit/d8f991d528d1a904ae17271ec2d9b2ab0f8b25f7) · 2025-11-26 | [v0.2.0](https://github.com/assimelha/bdui/releases/tag/v0.2.0) · 2025-11-26 | 0 |
| [bdtui](https://github.com/jsiovn/bdtui) / JavaScript | [MIT declared in package.json; no license file](https://github.com/jsiovn/bdtui/blob/2de37f53c347dfb2004da1271394da67db651b43/package.json) | [2de37f53](https://github.com/jsiovn/bdtui/commit/2de37f53c347dfb2004da1271394da67db651b43) · 2026-12-11 | [v1.0.0](https://github.com/jsiovn/bdtui/releases/tag/v1.0.0) · 2026-12-11 | 6 |
| [lazybeads (codegangsta)](https://github.com/codegangsta/lazybeads) / Go | [No license grant found](https://github.com/codegangsta/lazybeads/blob/c8d1bfe8e800082c257274f40f0f799835e155e1/README.md) | [c8d1bfe8](https://github.com/codegangsta/lazybeads/commit/c8d1bfe8e800082c257274f40f0f799835e155e1) · 2026-01-08 | — | 0 |
| [beads-tui (andynu)](https://github.com/andynu/beads-tui) / Go | [No license grant found](https://github.com/andynu/beads-tui/blob/f5411704b8521d6c97a685058c7075ac0454bd63/README.md) | [f5411704](https://github.com/andynu/beads-tui/commit/f5411704b8521d6c97a685058c7075ac0454bd63) · 2026-02-26 | [v0.3.0](https://github.com/andynu/beads-tui/releases/tag/v0.3.0) · 2026-02-10 | 0 |

The two `bvr` projects are unrelated: **rbb/beads_viewer_rust** is a small bd/Dolt CLI client;
**Dicklesworthstone/beads_viewer_rust** is the much larger FrankenTUI/triage port. The latter,
its Go predecessor `beads_viewer`, and `beadstui` carry an OpenAI/Anthropic restriction in the
actual license text, not unmodified MIT. They are unsuitable for an unrestricted open-source
fork recommendation. `beadstui` also says on its inspected default branch that active development
has ended. Missing-license candidates would need an explicit usable grant before adoption.

## Data access, simultaneous projects and interaction

“Single” below means one active issue source in the inspected app, not an inability to launch
separate processes. Remembering UI state for several DB paths, switching a worktree or supporting
several backend types does **not** by itself display several databases at once. Mouse support is
reported at the level actually found; terminal mouse-wheel support is not full click navigation.
Claims marked documented/advertised were not established by a running app.

| Client | Reads / refresh | Multiple projects at once | Mouse | Views / labels | Writes and other side effects |
| --- | --- | --- | --- | --- | --- |
| [btui][btui-repo] | CLI JSON, `--readonly`; optional events with polling fallback | One project per process | Click/double-click, wheel, footer controls | List/detail, dependency tree, ready, history; labels shown | No bead writes; starts agents/worktrees |
| [beady-eye][eye-repo] | CLI JSON per configured tracker; event/fingerprint refresh | Several trackers together; cross-project trees | Click and wheel | Tree/detail, ready, filters, agent panes; labels shown | Comment, close/reopen, respond, defer, priority; separate gate writer |
| [bsv][bsv-repo] | CLI JSON; watches `.beads/` for refresh | One per process; expansion state keyed by DB is not aggregation | Click, wheel, drag selection | Tree/detail; ready colouring, labels shown | Title/description editing through bd |
| [beads-tui (davidcforbes)][dcf-repo] | CLI JSON through async client | One configured CLI/workspace; aggregation not found | Click, wheel and drag handlers | List/detail, dependencies, labels, kanban/Gantt/PERT; separate ready view unverified | CRUD, status, labels, dependencies; legacy DB operations also exposed |
| [perles][perles-repo] | Dolt SQL in server mode; bd export for embedded; br optional; CLI mutations | One configured workspace; simultaneous DB aggregation not found | Mouse handlers in list/detail panels | BQL search, dependency graph, kanban, ready queries, labels | CRUD/labels and orchestration/workflow features |
| [b9s][b9s-repo] | Server MySQL; embedded via bd export; legacy SQLite/JSONL too; CLI writes | Project selector plus read-only all-project view over accessible server DBs | Wheel navigation; click in memory graph; general issue-row clicking unverified | Tree/detail, changes, epic kanban, ready/filtering, labels | CRUD, labels, dependencies; all-project aggregate is read-only |
| [Mardi Gras / mg][mg-repo] | CLI JSON/events or bd serve; explicit JSONL path also supported | One issue source; supervisor sees multiple rigs, a different scope | No mouse navigation found; debug handles mouse events only | Status/ready lanes, epic/dependency drill-down, labels | CRUD/labels, claim-and-next, agent/supervisor actions |
| [LazyBeads / lb][lb-repo] | CLI or loopback bd serve; event-fed local mirror | One workspace; no simultaneous DB aggregation found | Mouse config field exists; capture/handling not found | List/detail, ranked ready, why/blocked/graph; labels via CLI | Confirmed claim/close/link and other CLI mutations |
| [loom][loom-repo] | CLI JSON; optional timed refresh | One --beads-dir per process | No mouse handling found | Dashboard/ready/blocked, list, dependency tree/detail; labels editing absent | Read-only |
| [abacus][abacus-repo] | SQLite/JSONL readers; bd/br CLI mutations; bd support frozen at 0.38 | Different backend per repo; one active DB, not aggregate | Mouse handler implemented | Tree/detail, ready, search, labels | CRUD, status, labels, dependencies |
| [Beads TUI (gm2211)][python-repo] | Async CLI JSON; file-change refresh | One --db-path; worktree picker is not multi-DB aggregation | Textual mouse widgets/click handlers | List/detail, dependent-task focus, filters; labels in forms; ready queue unverified | CRUD, status, labels, comments |
| [bvr (rbb)][rbb-repo] | CLI JSON with configured --db | One db_path per workspace | No mouse handling found | List/detail, ready, kanban, tree; labels in model | CLI edits/status changes; not built |
| [beads-tui (bobisme)][bob-repo] | Direct SQLite reads; br mutations | One SQLite path | Click, wheel, divider drag | List/tree/detail, labels; separate ready view unverified | CRUD, labels, dependencies, comments via br |
| [taskr][taskr-repo] | CLI JSON adapter; backlog.md and memory adapters too | One backend/config, not simultaneous DBs | No mouse handling found | List/detail/kanban, parent and label fields; ready/dependency views unverified | CRUD/status/labels via adapter |
| [bvr (Dicklesworthstone)][bvr-repo] | JSONL/workspace model advertised; no Dolt validation in this survey | Workspace multi-repo advertised | Unknown; not pursued after license screen | Graph/board/triage/history advertised | Unknown; no build/test run |
| [beadstui / bt][bt-repo] | Dolt SQL/server and bd export/embedded documented | Shared-server beads_global aggregate documented | Unknown; not pursued after license screen | Board/detail/graph/BQL documented | Writes documented; no build/test run |
| [beads_viewer / bv][bv-repo] | Official community list flags Dolt incompatibility; current access not revalidated | Workspace aggregation advertised | Unknown; not pursued after license screen | Graph/board/triage/tree documented | Unknown; no build/test run |
| [bdui][bdui-repo] | Bun SQLite reader plus old CLI commands | One local workspace | Unknown | Tree/dependency viewer documented; other views unverified | CLI commands present; full write coverage unverified |
| [bdtui][bdtui-repo] | CLI JSON and event tail | One cwd/workspace | blessed click/wheel/dialog controls | List/detail with epic tree, ready/status tabs, filters; labels editing unverified | Status/priority and CLI updates |
| [lazybeads (codegangsta)][lazyold-repo] | Legacy local backend; current Dolt compatibility unknown | One workspace | Unknown | List/tree/detail documented; ready/labels unverified | Issue management documented; not validated |
| [beads-tui (andynu)][andy-repo] | Direct SQLite reads; CLI mutations | One SQLite DB | Mouse toggle/interaction documented | List/tree, ready/blocked/in-progress, labels | CRUD, labels, dependencies, comments |

In particular, the community description of beady-eye as read-only is stale relative to the
inspected code: its current README and writer layer expose human writes, and its gate subsystem
can settle beads. Its multi-project support is real, but importing the whole executable would
also import behaviour vega already owns.

Useful code anchors: btui's [IssueSource and CLI implementation][btui-source],
[background loader and generation checks][btui-loader] and [mouse dispatch][btui-mouse];
beady-eye's [Tracker boundary][eye-source], [multi-project configuration][eye-config],
[mouse decoder][eye-mouse] and [write worker][eye-writes]; bsv's
[bd access][bsv-source] and [tree construction][bsv-tree]; davidcforbes' [CLI client][dcf-source].
These are more useful fork seams than screenshots or feature badges.

## Code size, tests and quality

Numbers are **physical source lines**, including comments, blank lines and inline tests, rounded
to thousands. Count tracked `.rs`, `.go`, `.py`, `.ts`, `.tsx`, `.js` files, excluding hidden
paths, vendor, node_modules, third_party, legacy_beads_viewer_code, dist, build, docs, assets,
testdata and fixtures. They are not production SLOC, binary sizes or complexity scores. This
also avoids counting a checked-in Python environment as application code.

“Test declarations” is a source inventory (`#[test]`/`#[tokio::test]` or `func Test...`), not
executed coverage. Statement/branch coverage percentages are **unknown** throughout this survey.
Only the two shortlisted Rust projects were built/tested; no green claim is made for the others.

| Client | Source k lines | Test evidence | Assessment for a vega fork |
| --- | ---: | --- | --- |
| [btui][btui-repo] | 10.8 | 152 tests passed | Small read interface, background loading and stale-response generations; remove agent launcher. Multi-project is new work. |
| [beady-eye][eye-repo] | 202.7 | 4,074 declarations across inspected own code; execution details below | Strong collector/model/view boundaries and extensive fixtures; broad watcher, web, GitHub and writer surface increases scope. |
| [bsv][bsv-repo] | 4.4 | 63 Rust declarations; not run | Small, understandable; tree mixes dotted-ID hierarchy and blocking dependencies. Rework semantics and old CLI assumptions. |
| [beads-tui (davidcforbes)][dcf-repo] | 83.1 | 2,849 Rust declarations; not run | Large UI/form/undo surface for a quiet project. Broad CRUD and DB-operation surface needs removal or auditing. |
| [perles][perles-repo] | 342.8 | 8,493 Go test declarations; not run | Rich BQL/board infrastructure, but large non-Rust scope and direct SQL backend. |
| [b9s][b9s-repo] | 140.5 | 2,468 Go test declarations; not run | Strong multi-project comparator; backend and web/orchestration breadth exceed the intended fork. |
| [Mardi Gras / mg][mg-repo] | 64.9 | 1,352 Go test declarations; not run | Current bd/event integration; supervisor and agent dispatch conflict with keeping orchestration in vega. |
| [LazyBeads / lb][lb-repo] | 23.1 | 261 Go test declarations; not run | Useful confirmation/dry-run/operator patterns; starts a server and mirrors state, both unnecessary for a socket frontend. |
| [loom][loom-repo] | 10.1 | 476 Go test declarations; not run | Compact read-only comparator; lacks the required mouse and simultaneous-project UI. |
| [abacus][abacus-repo] | 52.3 | 751 Go test declarations; not run | Good tree/labels UX reference; explicitly frozen bd support and SQLite coupling rule out using its backend. |
| [Beads TUI (gm2211)][python-repo] | 4.7 | No test files found in the counted app sources; not run | Small Textual alternative; Python 3.11+ runtime and single-project design lose to the Rust shortlist. |
| [bvr (rbb)][rbb-repo] | 8.8 | 166 Rust declarations; not run | Small and relevant CLI backend, but no mouse implementation or usable license grant found. |
| [beads-tui (bobisme)][bob-repo] | 4.8 | 18 Rust declarations; not run | Small mouse-enabled UI; SQLite reads, br writes and missing license file require more replacement/clarification. |
| [taskr][taskr-repo] | 2.4 | 22 Rust declarations; not run | Clean domain/adapter separation, but no mouse and no accompanying license file; less Beads-specific context. |
| [bvr (Dicklesworthstone)][bvr-repo] | 136.7 | 2,254 Rust declarations; not run | License screen fails; not a current-Dolt compatibility baseline. |
| [beadstui / bt][bt-repo] | 276.0 | 4,212 Go test declarations; not run | License screen and announced end of active development both count against it. |
| [beads_viewer / bv][bv-repo] | 461.3 | 5,047 Go test declarations; not run | Large triage/export product, custom rider and historical compatibility warnings. |
| [bdui][bdui-repo] | 5.6 | Notification test script only; not run | Small historical Ink/Bun UI, with direct SQLite and old CLI assumptions; no license file. |
| [bdtui][bdtui-repo] | 2.0 | No automated test suite found in package scripts/files; not run | Very small current CLI client with useful mouse UX; MIT declared but no license file, and not Rust. |
| [lazybeads (codegangsta)][lazyold-repo] | 3.9 | 13 Go test declarations; not run | Historical client, unclear license and unverified current storage compatibility. Distinct from lesliesrussell/lazybeads. |
| [beads-tui (andynu)][andy-repo] | 9.7 | 86 Go test declarations; not run | Compact older mouse/CRUD UI; SQLite reader and missing license grant disqualify it here. |

### Local build observations

Linux x86_64 on rhea, Rust/Cargo **1.94.1**, debug builds, all commands at `nice -n 10`,
locked upstream dependencies, inspected commits above. This establishes buildability here;
it is not a release benchmark or a test against live vega databases. No upstream source was changed.

| Project | Command | Result |
| --- | --- | --- |
| btui | `cargo build --locked --bin btui` | exit 0 |
| btui | `cargo test --locked` | exit 0: 150 library + 2 binary tests passed |
| beady-eye | `cargo build --locked --bin bdi` | exit 0 |
| beady-eye | `cargo test --locked`, normal agent PATH | exit 101: library test invoking installed bd classified vega's `group_database_missing` response as unavailable; 3,672 passed, one failed, one ignored |
| beady-eye | Same test command with vega's agent shim directories removed from PATH | exit 101 overall: library 3,673 passed, one ignored; several integration binaries passed, then `a_machine_with_no_git` failed before the expected first-frame `BDI_PROJECT` notice |

The first failure is explained by the local shim: the test deliberately passes an unknown flag
and expects bd's own argument-parser error, while vega routes the unregistered upstream clone.
Removing the shim resolves that library test. The separate PTY failure says the temporary cwd
is not inside a Beads project. Its root cause is **unknown**; do not present the entire fallback
suite as green or assume it proves a production defect. The inspected fixture is
[tests/a_machine_with_no_git.rs][eye-failing-test]. Resolve that before adopting the fallback.

## The in-house baseline: plugins/tui

[Vega's TUI](../../plugins/tui/README.md) already provides the parts a fork must not casually
replace. It is an Apache-2.0 Unix-only Rust plugin, about **1.65k physical Rust lines** across
source/tests, plus its private Python PTY fixture. Its direct dependencies include `vega-api`,
Ratatui **0.29**, Crossterm **0.28**, serde_json and libc; it does not need an async runtime.
The dashboard consumes local inventory/attention/notes/machine/health API watches, registers
itself, handles reconnect/backoff and draw-confirmed toast receipts, and requests focus.
It has **keyboard and resize input, no dashboard mouse capture/dispatch**.

Its separate `--attach` path preserves terminal bytes, forwards input/resize only in interactive
mode, supports observation, detaches with Ctrl+] and restores terminal state. Dashboard
`--host` changes a registry label; it does **not** select another host's API endpoint.
Private socket, model/render and PTY tests cover these contracts. It has no bead board, card,
Go/Hold/Clear controls or multi-database Work model today.

**Merge the fork's browser components into this plugin; do not replace the networking/attach
implementation with upstream bd, Herdr or agent-launch code.** In an isolated fork first, adapt
btui's UI and tests to vega DTOs, then bring the accepted components into a Work module/mode
with upstream history/commit and license attribution retained. Maintain one vega entry point
rather than shipping two competing terminal dashboards. The separate fork is the source of the
browser adaptation, not a second scheduler or database owner.

This needs an explicit dependency step: btui uses Ratatui **0.30.2** and its Crossterm re-export,
including an unstable rendered-line-info feature. Align the plugin's renderer/input versions in
one change and rerun its PTY/restoration tests; do not pass 0.29/0.30 widget or Crossterm event
types across the same UI boundary. Add mouse capture only for dashboard/Work handling and
restore it on exit; preserve the byte-oriented attach/observe path.

## Why the storage distinction matters

Vega's [replicated mode](../design/beads-sync.md) has owner-local registered bd/Dolt state and
sync-health checks. Its [central SQL design](../design/beads-central.md) routes through the
approved installed client, assigned per-project databases and credential handling; cutover is
separately controlled. Direct SQL browser discovery, automatically starting a server, reading
an old SQLite file or exporting a JSONL copy does not reproduce those contracts.

A client can say it supports “multiple databases” while only enumerating one shared server's
`beads_global` catalog or whatever databases the SQL user sees. Vega instead needs explicit
**project ID + owner** routing, with bead keys scoped by project. The upstream data backend
must be replaced even when it happens to support Dolt. In particular b9s' documented server
credential handling limits password delivery to loopback; that is not vega's central tailnet
client design. Do not copy backend fallback or credential logic into the UI.

Use [steering.get](../../vega/help/api.md) / [the owner implementation](../../plugins/post/src/steering.rs)
as the read boundary. `BoardV1`/`TicketV1` already contain the normalized card, effective intent,
qualification, reasons and dispatcher evidence. A plain `bd ready` result or a local graph score
cannot authorize Go or substitute for this journalled model.

## Short fork plan

1. **Pin and trim.** Start from btui commit `28e03140d32deb9363da05ef4bd11640fd15ea99`
   (v0.5.0). Keep list/detail rendering, scrolling, hit testing, search/filter UI, relationship
   navigation, background loading and response-generation tests. Remove `work.rs` agent/Herdr
   launch actions and the updater. Keep upstream MIT notice and record adapted files. Do not
   carry generic DB maintenance or a new watcher/dispatcher into vega.
2. **Replace the backend.** Add a Work-specific source around `vega-api::Client`, negotiated
   through `hello.methods`, returning typed BoardV1/TicketV1 data. Extend the existing network
   worker without blocking the render/input loop. Do not flatten unknown intent or missing
   evidence into “ready”; preserve server reasons and error state. Calls never run UAC status,
   advance its cursor, acknowledge mail or start a model.
3. **Add simultaneous projects deliberately.** Use explicit `(ProjectId, owner)` entries and
   `(ProjectId, BeadId)` selection/cache keys, even when two databases use the same bead ID.
   Provide project tabs and an aggregate summary with bounded background reads and independent
   per-project freshness/error state. First support several projects on the **connected owner**;
   one local vegad socket can serve several project IDs. The current TUI is local-only and
   current steering calls validate the owner, so cross-owner aggregation is a remaining
   transport design step, not an existing `--host` capability. Reuse an approved owner route
   from vega rather than embedding SSH, Dolt credentials or arbitrary shell commands in widgets.
4. **Render Work, not upstream statuses.** Pin the server card; show card edit age separately
   from last good read. Add Decisions/Ready/Active/Held and per-ticket intent/source/reasons,
   blockers, owner, branch, tested SHA and gate/dispatch facts. Keep unknown fields explicit.
   Refresh visible projects on open/actions and on the existing Work cadence; mark stale and
   disable writes after read failure or 30 seconds without a good read. Stale display is
   historical evidence, never authority or an offline write queue.
5. **Human steering only.** A Go/Hold/Clear click calls `steering.preview`, shows its diff,
   affected children/exclusions/blockers/workers, and requires a distinct confirmation for
   `steering.apply`. Changed revisions or child sets return to preview; uncertain receipts
   recheck the same ID. Generic label editors must exclude `steer:*`; agents keep the existing
   prohibition. Show decisions and their context first; do not invent a decision-answer API or
   turn a client-side label edit into approval. Keep the existing current-head landing guards.
6. **Accept before moving the UI.** Test colliding IDs across projects, one owner/project down,
   stale and late replies after project switching, malformed/unknown DTO facts, mouse/keyboard
   parity, second confirmation, Hold precedence, changed children, repeated/uncertain action
   receipts, terminal restoration and unchanged status cursor. Use fake owner peers before a
   read-only pilot against approved replicated/central projects. Exercise mouse in real target
   terminals as a separate acceptance check; this survey verified code/tests, not physical
   interaction. Retire the herdr-app Work surface only after the new path reaches parity.

## Gas Town, Gas City and adjacent tooling

At inspected commits [Gas Town c781c120](https://github.com/gastownhall/gastown/commit/c781c1204077a55db0f0a5413293d518ca69ee43)
and [Gas City 7d8f3981](https://github.com/gastownhall/gascity/commit/7d8f39810b575b316f67bd7b10701f5f049f1c00),
both are Go/MIT orchestration systems, not small standalone Rust Beads clients. Latest GitHub
releases observed: Gas Town **v1.2.1, 2026-06-06**; Gas City **v1.5.3, 2026-12-16**. Their default
branch dates were **2026-12-18** and **2026-12-21**, respectively (see commit links for exact times).

Gas Town's [gt feed](https://github.com/gastownhall/gastown/tree/c781c1204077a55db0f0a5413293d518ca69ee43/internal/tui/feed)
is a multi-rig agent/convoy/event dashboard with intervention actions, rather than a general
Work/card/steering editor. Gas City's [dashboard command](https://github.com/gastownhall/gascity/blob/7d8f39810b575b316f67bd7b10701f5f049f1c00/cmd/gc/cmd_dashboard.go)
opens/serves its web dashboard; it is not the requested Rust/mouse TUI fork. Neither was built
here. Mardi Gras supplies an actual terminal supervisor frontend for both, which is why it is
in the client comparison. [Ralph TUI](https://github.com/subsy/ralph-tui) is an agent-loop
orchestrator with [tracker plugins](https://ralph-tui.com/docs/plugins/trackers/beads-rust), not a
replacement for vega's human-only steering frontend; retain orchestration in vega.

## Evidence and repeatability

Every source above was accessed on 2026-12-21. Freshness/license observations came from each
repository's default checkout, actual license/manifest text and GitHub repository/latest-release
API responses; do not substitute a search snippet's crawl date for a commit date. Feature
inspection used README plus reader, model and event-handler code. Only btui and beady-eye have
local build/test results. Other compatibility and numerical coverage claims remain unknown.

To reproduce without installing anything, clone each pinned commit into a temporary directory
outside vega, retain its lockfile, then run `nice -n 10 cargo build --locked --bin btui` and
`nice -n 10 cargo test --locked` there (use `--bin bdi` for beady-eye's build). The normal vega
agent PATH changes the external bd-classifier fixture as described above; record which PATH
was tested. Keep test/build output outside the checkout. This report and its index link are
the entire proposed repository change; no fork, runtime dependency or UI behaviour ships yet.

[btui-repo]: https://github.com/AndreasDellrud/beads-tui/tree/28e03140d32deb9363da05ef4bd11640fd15ea99
[eye-repo]: https://github.com/CodeForBreakfast/beady-eye/tree/c5612cbcf3d64e1bfedc5f3e1428e0cb9b231d3d
[bsv-repo]: https://github.com/bglenden/bsv/tree/50fdfc303282ccecdb6fe58898a168b784981d26
[dcf-repo]: https://github.com/davidcforbes/beads-tui/tree/da725b970e5a02faeea21d0d3dade829e36f8967
[perles-repo]: https://github.com/zjrosen/perles/tree/33c9fab685fa4190fcd6e8d42530ab36620fe062
[b9s-repo]: https://github.com/vanderheijden86/b9s/tree/de18400ee03e7081ce58c4867c94764bd7e2c7ac
[mg-repo]: https://github.com/quietpublish/mardi-gras/tree/63e5521df43b3d2ed1a5688b2cbfe5d5cc186b70
[lb-repo]: https://github.com/lesliesrussell/lazybeads/tree/831bdca88cb5d537297adc6aa393f69cc0db189b
[loom-repo]: https://github.com/grantlucas/loom/tree/4e5a44ea6b17dda2002a1ea058da429a3d8e6103
[abacus-repo]: https://github.com/ChrisEdwards/abacus/tree/96eadcc6ee9a5454471047c3632377f0361e1453
[python-repo]: https://github.com/gm2211/beads-tui/tree/0f3c6345043a6047cd3d813ba41b2f87c6831226
[rbb-repo]: https://github.com/rbb/beads_viewer_rust/tree/99a96712df0bb2f824241eb9c161bc6054a4c707
[bob-repo]: https://github.com/bobisme/beads-tui/tree/cac95c3c59ef265acf79541b0b5822e92923e757
[taskr-repo]: https://github.com/yoophi/taskr/tree/72c9838433151a33e247e3a605059905498bb8b0
[bvr-repo]: https://github.com/Dicklesworthstone/beads_viewer_rust/tree/b42301094c862ff29340ea8130cb72445fb6af79
[bt-repo]: https://github.com/seanmartinsmith/beadstui/tree/46e8a5b3c0fb56d570565c700be8dac562802174
[bv-repo]: https://github.com/Dicklesworthstone/beads_viewer/tree/841b7ca43f3d0642ebb242e26d4e57308e9b6ebf
[bdui-repo]: https://github.com/assimelha/bdui/tree/d8f991d528d1a904ae17271ec2d9b2ab0f8b25f7
[bdtui-repo]: https://github.com/jsiovn/bdtui/tree/2de37f53c347dfb2004da1271394da67db651b43
[lazyold-repo]: https://github.com/codegangsta/lazybeads/tree/c8d1bfe8e800082c257274f40f0f799835e155e1
[andy-repo]: https://github.com/andynu/beads-tui/tree/f5411704b8521d6c97a685058c7075ac0454bd63
[btui-source]: https://github.com/AndreasDellrud/beads-tui/blob/28e03140d32deb9363da05ef4bd11640fd15ea99/src/bd.rs
[btui-loader]: https://github.com/AndreasDellrud/beads-tui/blob/28e03140d32deb9363da05ef4bd11640fd15ea99/src/app.rs
[btui-mouse]: https://github.com/AndreasDellrud/beads-tui/blob/28e03140d32deb9363da05ef4bd11640fd15ea99/src/main.rs
[eye-source]: https://github.com/CodeForBreakfast/beady-eye/blob/c5612cbcf3d64e1bfedc5f3e1428e0cb9b231d3d/src/collect/tracker.rs
[eye-config]: https://github.com/CodeForBreakfast/beady-eye/blob/c5612cbcf3d64e1bfedc5f3e1428e0cb9b231d3d/src/config.rs
[eye-mouse]: https://github.com/CodeForBreakfast/beady-eye/blob/c5612cbcf3d64e1bfedc5f3e1428e0cb9b231d3d/src/tui/wire.rs
[eye-writes]: https://github.com/CodeForBreakfast/beady-eye/blob/c5612cbcf3d64e1bfedc5f3e1428e0cb9b231d3d/src/collect/writes.rs
[eye-failing-test]: https://github.com/CodeForBreakfast/beady-eye/blob/c5612cbcf3d64e1bfedc5f3e1428e0cb9b231d3d/tests/a_machine_with_no_git.rs
[bsv-source]: https://github.com/bglenden/bsv/blob/50fdfc303282ccecdb6fe58898a168b784981d26/src/bd.rs
[bsv-tree]: https://github.com/bglenden/bsv/blob/50fdfc303282ccecdb6fe58898a168b784981d26/src/tree.rs
[dcf-source]: https://github.com/davidcforbes/beads-tui/blob/da725b970e5a02faeea21d0d3dade829e36f8967/src/beads/client.rs
