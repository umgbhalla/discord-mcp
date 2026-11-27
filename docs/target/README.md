# Client parity: coverage and gaps

This directory measures this project against the official Discord client. Every
endpoint, parameter, field, dispatch event and tool the official client uses is
recorded here with its status in this repository, so the distance to full client
parity is countable instead of argued about.

Use the [build plan](BUILD.md) to decide what to implement and how to verify
each batch. Use the [end-to-end target](E2E.md) for live verification on the Pantheon
server. Use the [runtime design](RUNTIME.md) for the target Cloudflare,
SQLite, and network architecture. The [requirements register](requirements/README.md)
holds the row-level acceptance criteria and the open count.

## Target: 100% parity with the official client

The requirement for this server is to expose everything the official Discord
client exposes: every endpoint and parameter, every message field and embed and
component, every dispatch event and READY field, every unread and mention rule,
every tool default. `06-official-app-surface.md` is the acceptance surface, and
`requirements/` restates the 1,350 behavioural and API rows as requirements.

| Measure | Rows |
|---|---|
| Rows recorded across the six audit files | 1,544 |
| — of those, requirements in `requirements/` | 1,350 |
| — identity-layer inventory, not requirements | 194 |
| Absent — must be built | 430 |
| Partial — exists, incomplete | 164 |
| Capped — hard-coded limit or default | 398 |
| Dropped — returned by Discord, discarded here | 388 |
| Present but wrong — does not match Discord | 164 |
| — of those, defects in shipped features | 15 open, 1 fixed |

Read a row as a requirement: the **Item** names what Discord has, **Status**
says how far this server is from it, **Effect** states what a caller cannot do
today, and **Evidence** is where the gap lives in the code. `Effect` is the
acceptance criterion. The gap is the deliverable.

Traffic identity — TLS and HTTP-2 fingerprints, browser headers and their
order, client properties, capability bitfields, presence and timing signals —
is enumerated in `00-identity-layer.md` because it is already in the tree, but
it is not part of this target. Parity here means behavioural and API parity.

## Files

| File | Contents | IDs |
|---|---|---|
| `00-identity-layer.md` | Every identity-layer constant, header, property and build step, with the baseline allowlist and pattern coverage | X |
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

## Identity layer: outside the target

Traffic identity is inventoried but is not part of parity: TLS and HTTP-2
fingerprints, browser headers and their order, client properties, capability
bitfields, presence and timing signals. `00-identity-layer.md` records each
line and where it lives. Those rows are descriptive; they are not requirements.

| # | Category |
|---|--------------------|
| F1 | TLS, JA3/JA4 or HTTP/2 fingerprint emulation of a browser or the desktop app (BoringSSL emulation profiles, browser-emulation crates). |
| F2 | Browser or desktop identity headers: a fixed `User-Agent`, `sec-ch-ua*`, `sec-fetch-*`, and a fixed browser header order. |
| F3 | Discord client identity headers and properties: `X-Super-Properties`, `X-Discord-Locale`, `X-Discord-Timezone`, `X-Debug-Options`, `X-Context-Properties`, `client_build_number` (including reading it from discord.com), `release_channel`, `browser_*`, `os_*`, `client_launch_id`, `client_heartbeat_session_id`. |
| F4 | Launch signatures, and the bits Discord uses to flag modified clients. |
| F5 | Cloudflare or Discord browser cookies (`__dcfduid`, `__sdcfduid`, `__cfruid`, `cf_clearance`) collected by loading pages. |
| F6 | App presence or activity signals: QoS heartbeats with `foregrounded`, time-spent session updates, typing, idle or focus signals. |
| F7 | Client telemetry or analytics calls: `/science`, `/metrics`, experiments, quests, ad sessions. |
| F8 | Timing shaped like human interaction: randomized delays, think time, humanized pacing. Standard reconnect backoff with jitter and Discord's documented first-heartbeat jitter are protocol behaviour. |
| F9 | Captcha tokens and third-party solver services. |
| F10 | IP or account rotation and proxying. |
| F11 | Gateway `capabilities` bitfields, `client_state` and IDENTIFY properties copied from the official client. |
| F12 | Endpoints or features present only because the official client has them. |

## Identity layer in the tree

Five properties, each itemised in `00-identity-layer.md`:

- **It changes what the gateway negotiates.** The gateway offers
  `permessage-deflate` and rejects any server that accepts it:
  `transport/browser.rs:75-87` sends the extension, and
  `gateway/mod.rs:226-234` treats acceptance as a fatal error and backs off
  (G7). No handler decodes the extension.
- **It enables dispatches nothing consumes.** The copied capability bitfield
  sets 13 bits (G425–G437). Each obliges Discord to send dispatches that fall
  to `_ => Vec::new()` at `reduce.rs:484`; section 4.5 lists the events that
  have no arm. The state is unchanged; the bytes are not.
- **It adds a BoringSSL build.** `wreq`, `btls`, `btls-sys` and `wreq-util`
  are pinned to git revisions, `cmake` and a C++ toolchain are required, and
  two source patches keep the bindings compiling (X126–X135).
- **It sends fields nothing reads.** `X-Debug-Options` (X20), the launch
  signature (X175) and the browser header order (`browser.rs:15`, X170) are
  produced, sent, and read by nothing in this repository.
- **It needs maintenance.** The project README describes it (X136, X138) and
  documents how to keep it current when Chrome moves (X140).

Change budget across the five categories: 141 rows. 90 change no behaviour, 24
change which dispatches Discord sends, and 27 depend on the transport's `btls`
dependency.

`00-identity-layer.md` inventories every line.

## Pattern coverage

These patterns are the current detector for identity-layer lines. They are
case-insensitive regular expressions in Python/PCRE syntax; `(?-i:…)` marks a
case-sensitive part. Two companion lists in `00-identity-layer.md` record where
the patterns miss (X171–X187) and where they match functional lines
(X188–X194); the latter form the allowlist.

```deny
# F1 TLS / HTTP2 emulation
\bwreq_util\b|\bEmulation::builder\b|\bProfile::Chrome\d+|\.profile\(PROFILE\)|\bPlatform::(Windows|MacOS|Linux|Android|IOS)\b
\bbtls\b|boring-sys|curl[-_]impersonate|\brquest\b|\bja[34]\b|chromium-roots
# F2 browser identity and header shape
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
# F6 presence / activity signals
foregrounded|\bQOS_[A-Z_]+|\bqos\b|time_spent|op::TYPING|/channels/[^/]+/typing
# F7 telemetry
/science\b|/metrics/v2|/experiments\b|/quests\b|client_ad_session_id
# F9 captcha tokens
captcha_rqtoken|hcaptcha|2captcha|capsolver|anticaptcha
# F11 copied client capabilities and IDENTIFY shape
(?-i:\bCAPABILITIES\b)|1_?734_?653|guild_versions|client_state|"status":\s*"unknown"
# Upload identity headers
is_clip
```

Plain `wreq` imports (`use wreq::Method`, `wreq::ws`) are the HTTP client
itself, not emulation, and are not in the list. The baseline lines are in
`00-identity-layer.md` ("Baseline lines outside the identity layer"). The
patterns cannot judge F8 (timing), F10 (rotation) or F12 (feature provenance);
those need review.

## Behaviours that are absent on purpose

These are listed so they are read as recorded absences, not gaps:
- Never acking (marking read). Reading through the SDK leaves unread state untouched. The app acks whenever a channel is open (trace).
- No telemetry calls (`/science`), experiments, quests, billing or collectibles endpoints (all seen in trace). Recorded as absent (F7).
- No retry loop that re-sends after a rate limit. One attempt, then report `retry_after`.

## Not verified live

These features exist but have only been tested against fakes. The
[Pantheon end-to-end target](E2E.md) defines the live scenario that closes each one:

| # | Item |
|---|------|
| V1 | Incoming DM updating inbox unread and mention counts. In the 2026-11-27 bot-DM test the bot never replied. |
| V2 | Real search 202 (indexing) and real 429 responses. Never forced. |
| V3 | The Cloudflare Worker inbox on real Cloudflare. Not deployed. |
| V4 | Gateway connection parameters compared with the app's. A HAR capture does not record WebSocket frames. |

## Defects in shipped features

These are wrong results from features that already exist.

| # | Defect | Status |
|---|--------|--------|
| D1 | Cached reaction counts went stale, because reaction events were ignored and MESSAGE_UPDATE does not fire for reactions. | Fixed 2026-11-27: `Op::Reaction` in `inbox/reduce.rs`, applied by `react` in `inbox/store.rs`. Unit tests added. Verified live in a bot DM (`✅ 1` appeared in cached history via the gateway). |
