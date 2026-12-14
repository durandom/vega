vega notify test <ui|toast|macos|ntfy|pushover|moshi> [--help]

Send one test notification on this host, bypassing seat election and suppression.
`ui` uses vegad registered toast UIs with a 5s budget; `toast` is its alias.
No registered UI means unavailable, regardless of api.ui. `macos` uses osascript
(Linux: notify-send). A refused or unavailable channel reports channel_unavailable (exit 1).
Phone adapters land later.
The probe creates no ask or delivery receipt.

Examples:
  vega notify test macos
  vega notify test ntfy
