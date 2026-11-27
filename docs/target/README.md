## Files

| File | Contents | IDs |
|---|---|---|
| `00-impersonation-in-code.md` | Every line of existing impersonation and detection-evasion code, the baseline allowlist, and denylist coverage | X |
| `01-message-content.md` | Message fields, types, flags, components, embeds and tokens the SDK drops or flattens | M |
| `02-rest-endpoints.md` | REST reads and writes the SDK lacks, plus missing and hard-coded parameters on the ones it has | R, W |
| `03-gateway.md` | Opcodes, dispatch events and READY fields not handled, with handled-event field usage | G |
| `04-unread-and-notification-state.md` | Unread, mention, mute and visibility rules compared with Discord's, plus inbox constants | N |
| `05-tools-auth-platform.md` | MCP tool limits, defaults and missing parameters; auth, session, CLI, Worker and MCP protocol gaps | T, A |
| `06-official-app-surface.md` | Every endpoint and gateway op the official desktop app used in a driven session, mapped against the SDK | — |

Evidence: every row cites `path:line` in this repository at commit `1b71c10`
plus the 2026-11-27 working tree, a https://docs.discord.food URL, or the
sanitized desktop-app traces. Six auditors produced the sections, and six
adversarial verifiers rechecked every row (158 corrections, 299 additions, 6 removals).
Line numbers drift as code changes. Re-run the audit before you rely on an
exact line.

## Forbidden: client impersonation and detection evasion

Never add, extend, tune or "fix" code whose purpose is to make this project's
traffic look like an official Discord client, or to avoid Discord detecting
automation. That covers:

| # | Forbidden category |
|---|--------------------|
| F1 | TLS, JA3/JA4 or HTTP/2 fingerprint emulation of a browser or the desktop app (BoringSSL emulation profiles, impersonation crates). |
| F2 | Browser or desktop identity: spoofed `User-Agent`, `sec-ch-ua*`, `sec-fetch-*`, browser header order. |
| F3 | Discord client identity headers and properties: `X-Super-Properties`, `X-Discord-Locale`, `X-Discord-Timezone`, `X-Debug-Options`, `X-Context-Properties`, `client_build_number` (including scraping it from discord.com), `release_channel`, `browser_*`, `os_*`, `client_launch_id`, `client_heartbeat_session_id`. |
| F4 | Launch signatures, or anything that clears or forges the bits Discord uses to flag modified clients. |
| F5 | Collecting Cloudflare or Discord browser cookies (`__dcfduid`, `__sdcfduid`, `__cfruid`, `cf_clearance`) by loading pages as a browser would. |
| F6 | Faking app presence or activity: QoS heartbeats claiming `foregrounded`, time-spent session updates, fake typing, idle or focus signals. |
| F7 | Telemetry or analytics calls that only exist to look like a real client: `/science`, `/metrics`, experiments, quests, ad sessions. |
| F8 | Timing that imitates human behavior: randomized delays, think time or "humanized" pacing added to avoid detection. Standard reconnect backoff with jitter is allowed. So is Discord's documented first-heartbeat jitter. |
| F9 | Captcha solving, captcha bypass, or third-party solver services. |
| F10 | Rotating, pooling or proxying IPs or accounts to spread load or avoid bans. |
| F11 | Copying gateway `capabilities` bitfields, `client_state` or IDENTIFY properties from the official client to pass as it. |
| F12 | Adding endpoints or features chosen because they make traffic match the official client, rather than because a tool needs them. |

The existing violations are itemized in `00-impersonation-in-code.md`.

## Linter denylist

A CI linter should fail any diff that adds or changes lines matching these
patterns outside `docs/unsupported/`. Lines inside the violations listed in
`00-impersonation-in-code.md` may only be deleted. Patterns are
case-insensitive regular expressions in Python/PCRE syntax: `(?-i:…)` marks a case-sensitive part. Two companion lists in
`00-impersonation-in-code.md` show where these patterns still miss
(X171–X187) and where they match lines that are not violations
(X188–X194). Those false positives are the starting allowlist.

```deny
# F1 TLS / HTTP2 emulation
\bwreq_util\b|\bEmulation::builder\b|\bProfile::Chrome\d+|\.profile\(PROFILE\)|\bPlatform::(Windows|MacOS|Linux|Android|IOS)\b
\bbtls\b|boring-sys|curl[-_]impersonate|\brquest\b|\bja[34]\b|chromium-roots
# F2 browser identity and header mimicry
Mozilla/5\.0|sec-ch-ua|SEC_CH_UA|sec-fetch-(site|mode|dest)|orig_headers|header_order|HEADER_ORDER
x-fingerprint|permessage-deflate|discord\.com/login|\breferer\b|u=1, i
# F3 Discord client identity
x-super-properties|super_properties|x-discord-(locale|timezone)|x-debug-options|x-context-properties
client_build_number|\bbuild_number\b|release_channel|browser_user_agent|browser_version|\bos_version\b|system_locale
client_launch_id|heartbeat_session_id|has_client_mods|client_app_state|is_fast_connect|local_timezone|/etc/localtime
# F4 launch signature
launch.signature
# F5 browser cookies
__dcfduid|__sdcfduid|__cfruid|cf_clearance|cookie_store\(true\)|"cookies"
# F6 presence / activity faking
foregrounded|\bQOS_[A-Z_]+|\bqos\b|time_spent|op::TYPING|/channels/[^/]+/typing
# F7 telemetry
/science\b|/metrics/v2|/experiments\b|/quests\b|client_ad_session_id
# F9 captcha solving (detecting and reporting a captcha is allowed)
captcha_rqtoken|hcaptcha|2captcha|capsolver|anticaptcha
# F11 copied client capabilities and IDENTIFY shape
(?-i:\bCAPABILITIES\b)|1_?734_?653|guild_versions|client_state|"status":\s*"unknown"
# Upload mimicry
is_clip
```

Plain `wreq` imports (`use wreq::Method`, `wreq::ws`) are the HTTP client
itself, not emulation, and are not in the list. The baseline lines are in
`00-impersonation-in-code.md` ("Baseline lines a linter must allowlist").
A linter cannot judge F8 (humanized timing), F10 (rotation) or F12
(features added because the app has them). Those need review. Reject any PR
whose stated goal is to "look like the official client", "avoid detection"
or "match the app's fingerprint".

## Behaviors that are absent on purpose

These are listed so nobody mistakes them for gaps to close:
- Never acking (marking read). Reading through the SDK leaves unread state untouched. The app acks whenever a channel is open (trace).
- No telemetry calls (`/science`), experiments, quests, billing or collectibles endpoints (all seen in trace). Keep it that way (F7).
- No retry loop that provokes rate limits. One attempt, then report `retry_after`.

## Not verified live

These features exist but have only been tested against fakes:

| # | Item |
|---|------|
| V1 | Incoming DM updating inbox unread and mention counts. In the 2026-11-27 bot-DM test the bot never replied. |
| V2 | Real search 202 (indexing) and real 429 responses. Never forced. |
| V3 | The Cloudflare Worker inbox on real Cloudflare. Not deployed. |
| V4 | Gateway connection parameters compared with the app's. A HAR capture does not record WebSocket frames. |

## Defects in shipped features (allowed to fix)

These are wrong results from features that already exist. They are not
new capabilities, so the banner does not apply.

| # | Defect | Status |
|---|--------|--------|
| D1 | Cached reaction counts went stale, because reaction events were ignored and MESSAGE_UPDATE does not fire for reactions. | Fixed 2026-11-27: `Op::Reaction` in `inbox/reduce.rs`, applied by `react` in `inbox/store.rs`. Unit tests added. Verified live in a bot DM (`✅ 1` appeared in cached history via the gateway). |
