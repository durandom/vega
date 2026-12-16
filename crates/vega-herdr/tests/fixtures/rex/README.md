# Rex fake

`schemas.json` contains structural input/output schemas captured on 2026-12-14
from the macOS Rex server (build 2275), using read-only `rex api describe`.
The design survey identifies API revision 31. Descriptions and examples were
removed; constraints, required fields and enum values remain. The tests validate
both requests and responses with these schemas. Terminal methods take their
input under `args`, beside `session_id` and `block_id`.

`rex.py` accepts only the adapter's API calls, event subscription and generated
Lua mutation scripts. It rejects all other commands and inherited Rex selectors.
The Lua interpreter is simulated only for the adapter's incarnation assertion and
literal create/close/input calls. Event envelopes and shell flavor options are modeled from the design;
they still need a real-server smoke test in vega-105f.19.4. The fake never starts
or contacts any server.

`rex.sh` serves prepared pure reads with shell builtins. On the first read of a
fixture state, Python validates the request and prepares schema-validated replies
for the known read requests. The table matches the exact control file and JSON
request (including parameter order variants). A changed control file invalidates
it. Unknown requests, failures, moving blocks, deliberate delays, Lua mutations
and event streams still use Python. Preparation does not log synthetic requests
or change fixture state. There is no production hook or deadline change.

This avoids starting Python for every field in a scan. The adapter still starts
`6 + 2S + 6N` CLI processes for `S` sessions and `N` terminals: 22 for these
two-session, two-terminal fixtures. `rex_contract`'s `prepared-reads` case adds
300 ms to every Python startup, verifies a complete scan within the unchanged
five-second adapter budget, and checks that 22 CLI requests need one interpreter.
It also checks reuse, invalidation, shell quoting and strict request rejection.

## Budget audit (vega-105f.53)

Workspace searches for `rex.py`, `FAKE_REX_ROOT`, `rex_test`, `rex_contract` and
`fixtures/rex` found these users. The original UAC and janitor failures exhausted
the adapter's five-second whole-scan deadline, not a test-side wait. All callers
below use the same prepared fake; no waits or production deadlines were widened.

| File / test | Budgets exercised |
| --- | --- |
| `tests/mux/rex_contract.rs`: `rex_terminal_contract` | Ordinary adapter operations share the production five-second deadline across all CLI calls, including spawn, lookup, cleanup and metadata lock acquisition. The shared `assert_lookup` also gives `get_within` two seconds. Status/retained/unknown-exit waits give three seconds. Event reconciliations use the existing test-only 30 seconds; disconnect detection uses two seconds. |
| Same contract, deliberate deadline cases | `get_within`: 220 ms for cumulative 55 ms delays; `next`: 200 ms for a slow first scan call. Upper assertions allow one second. Status mismatch waits 650 ms with a two-second upper assertion. Local exec checks a 100 ms timeout against a two-second sleep; its successful Python exec has two seconds. These remain deliberate timeouts. Event subscription setup happens before enabling the slow scan. |
| `src/mux/rex/transport.rs`: `rex_calls_enforce_their_deadlines` | Each deliberately slow method has a 150 ms deadline and a one-second upper assertion. These checks moved from the contract's `get_within` loop to direct transport calls, so preceding identity/resolve calls cannot consume the deadline before the intended method. |
| `plugins/uac/src/land/rex_test.rs`: `rex_land_receipts_and_prune_keep_unknown_or_occupied_checkouts` | Five-second production cleanup scans, including successful scans of unknown locations and finished/nonterminal fixtures. Child test has no separate wait budget. |
| `plugins/janitor/src/rex_test.rs`: `rex_janitor_retains_incomplete_and_unknown_locations` | Five-second production cleanup scans. Child test has no separate wait budget. |
| `plugins/mux/tests/rex.rs`: `rex_cli_lifecycle_has_qualified_inventory_and_preserves_pending_brief` | Five-second adapter operation/scan deadlines across spawn, inventory, resolve, input, screen and close. No test-side wait. |
| Same file: `failed_brief_storage_does_not_claim_retention` | Five-second adapter spawn/resolve deadlines. No test-side wait. |
| Same file: `cleanup_retains_unknown_paths_and_refuses_incomplete_or_remote_scans` | Five-second cleanup scan deadlines; unsupported/remote requests fail before I/O. No test-side wait. |
| `plugins/post/tests/rex.rs`: `headless_rex_vegad_publishes_inventory_and_keeps_even_urgent_mail_for_inbox` | Test readiness waits 35 seconds; broker startup waits ten seconds. Inventory worker subscriptions and fallback lists use the production five seconds; `next` reconciliations use at most two seconds (initially zero, then a fallback list). Relay health has five-second per-probe budgets and a six-second report budget, including a complete mux scan. Other mail/broker deadlines are independent of fake CLI fan-out. |
| `plugins/post/src/rex_policy_test.rs`: `no_guarded_idle_send_means_no_automatic_pointer_in_any_status` | Policy refusals run before I/O; the final real resolve/record reads share five-second adapter operation deadlines. No test-side wait. |
| Same file: `snapshots_only_decide_about_the_selected_backend_and_local_owner` | No fake CLI calls; asserts an empty request log. |
| `plugins/gate/src/terminal.rs`: `rex_gate_refuses_before_launch_or_automatic_input` | No fake CLI calls; capability refusal precedes reads. |

`tests/mux.rs` also contains hc contract tests and its own hc fake. Those do not
use the Rex CLI (the restricted-context hc test only selects the Rex backend).
No other workspace tests use this fake. Production batching is tracked separately
in vega-105f.51.
