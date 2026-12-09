vega notify test <toast|macos|ntfy|pushover|moshi> [--help]

Send one test notification on this host, bypassing seat election and suppression.
`toast` is unavailable (hc and herdr-app offer no toast command); `macos` uses osascript
(Linux: notify-send). A refused or unavailable channel reports channel_unavailable (exit 1).
Phone adapters land later.
The probe creates no ask or delivery receipt.

Examples:
  vega notify test macos
  vega notify test ntfy
