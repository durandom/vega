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
