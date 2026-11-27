# Gateway surface: opcodes, close codes, dispatch events, READY fields and capability bits.

Scope: every gateway opcode, close code, dispatch event, READY field, READY_SUPPLEMENTAL field and capability bit, checked against the three gateway clients in this repository.

**Reading a row.** *Discord does* is the documented behaviour. *Today* is the
state in this repository. *What a caller loses* is the observable gap.
*Evidence* is where it lives in the code.

**Acceptance.** A row is met when its loss no longer reproduces. A family is
closed when its stated criterion holds and every row in it is met.

**Counts.** 443 requirements in 8 families; 231 open, 212 with no recorded gap.

Status values: `missing` (absent), `partial` (present, incomplete), `limit`
(present, capped or reformatted), `dropped` (returned by Discord, discarded
here), `present-mismatch` (present, does not match Discord's documented shape).

## 4.1. Connection, encoding, compression, heartbeat, resume and reconnect

**Closes when** — Connection, compression, heartbeat, resume and close handling match the documented protocol on all three clients.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| G1 | Native gateway URL `wss://gateway.discord.gg` + `/?encoding=json&v=9&compress=zlib-stream` | limit | Hard-coded host. Get Gateway (`GET /gateway`) is never called: no `/gateway` REST path exists in `crates/`, `src/` or `cloudflare/src`, so no URL is fetched or cached. API v9, JSON. | `gateway/mod.rs:32-33`, `:252`; https://docs.discord.food/gateway/using-gateway#connecting ; `app-api.json` has no `GET v9 /gateway` key | — |
| G2 | Native resume host | limit | A READY without `resume_gateway_url` still leads to an op 6 on the default host, which the docs say raises the disconnect rate (https://docs.discord.food/gateway/using-gateway#preparing-to-resume). | `gateway/mod.rs:247-250` (`resume_gateway_url` used only when `session.id` and `session.resume_url` are both set), `:291-294` (op 6 sent when `session.id` and `session.seq` are set) | — |
| G3 | Native ETF encoding | missing | JSON only. | `gateway/mod.rs:33` (`encoding=json`); https://docs.discord.food/gateway/using-gateway#using-etf-encoding | — |
| G4 | Native zlib-stream transport compression | limit | Buffers frames until the 4-byte suffix, then inflates through one context per connection, as documented. | `gateway/mod.rs:469-509` (`Inflater`; `Decompress::new(true)` at `:481`; `SYNC_FLUSH = [0, 0, 0xff, 0xff]` at `:477`; suffix check at `:488`); new `Inflater` per connection at `:253`; https://docs.discord.food/gateway/using-gateway#zlib-stream-compression | — |
| G5 | Native inflate buffers | limit | No upper bound on `pending` or on one inflated payload. | `gateway/mod.rs:487` (`pending.extend_from_slice`), `:491` (output capacity `pending.len() * 4`), `:494-496` (grows by `max(capacity, 4096)` whenever spare capacity is under 4096 bytes), `:506` (`pending.clear()`) | — |
| G6 | Native zstd-stream transport compression | missing | Not supported. | `gateway/mod.rs:33`; https://docs.discord.food/gateway/using-gateway#zstd-stream-compression | — |
| G7 | Native WebSocket `permessage-deflate` offer | present-mismatch | The extension is offered but cannot be decoded. If Discord accepts it, the connect fails with "accepted permessage-deflate, which this client can't decode" and backs off (`gateway/mod.rs:226-234`). | `transport/browser.rs:75-87` (`WEBSOCKET_HEADERS` sends `sec-websocket-extensions: permessage-deflate; client_max_window_bits`), `transport/mod.rs:155-158`; README "Identity layer" X2 | Browser handshake parity excluded by F2. Ordinary WebSocket framing/codec behavior stays in scope. |
| G8 | Legacy payload compression (`compress: true` in IDENTIFY), all three clients | missing | Always off. | `gateway/mod.rs:302`, `cloudflare/src/inbox.rs:483`, `cloudflare/src/unread.rs:60` (all `"compress": false`); https://docs.discord.food/gateway/using-gateway#payload-compression | — |
| G9 | Native uncompressed text frames | limit | Parsed as JSON alongside binary frames. | `gateway/mod.rs:444` | — |
| G10 | Native ping, pong and other non-text, non-binary, non-close frames | dropped | Ignored. | `gateway/mod.rs:448` (`Some(Ok(_)) => Ok(None)`) | — |
| G11 | Native close frame without a code, and end of stream | limit | Both fall to the default arm of `closed()`, which reconnects and keeps the session for an op 6. | `gateway/mod.rs:445-447` (missing code becomes 1005), `:450` (end of stream becomes 1006), `:465` | — |
| G12 | Native close codes 1000 and 1001 received from Discord | limit | The session is kept and an op 6 is attempted, although a 1000/1001 close ends the session. | `gateway/mod.rs:456-466` (no arm for 1000/1001; default `End::Reconnect`); https://docs.discord.food/gateway/using-gateway#initiating-a-disconnect | — |
| G13 | Native decode, inflate or read error | limit | The connection ends with a warning and backs off. `Session` is not reset, so the next connection resumes. | `gateway/mod.rs:440-441` (`?` on inflate and `serde_json::from_slice`), `:444` (`serde_json::from_str`), `:449`, `:349` (`closed()` returns `None` for a non-close error, so the error is returned), `:226-234` | — |
| G14 | Worker inbox gateway URL `wss://gateway.discord.gg/?encoding=json&v=9` | limit | No `compress` query parameter, so frames are uncompressed text. Get Gateway is never called. | `cloudflare/src/inbox.rs:41`, overridable by the `DISCORD_GATEWAY_URL` var (`inbox.rs:254`) | — |
| G15 | Worker inbox binary frames | dropped | Skipped silently. A binary frame's `s` is never seen. | `cloudflare/src/inbox.rs:466-468` (`message.text()` else `continue`) | — |
| G16 | Worker inbox invalid JSON text frame | limit | Ends the gateway task; `connected` is cleared and the tracker marks the session unhealthy. | `cloudflare/src/inbox.rs:469-470` (`"invalid gateway JSON"`), `:426-432` | — |
| G17 | Worker unread gateway URL | limit | No compression; not configurable. | `cloudflare/src/unread.rs:28-31` (hard-coded `wss://gateway.discord.gg/?encoding=json&v=9`) | — |
| G18 | Worker unread frame handling before READY | limit | Any of these fails the `discord_unread` call. The close code is not read. | `cloudflare/src/unread.rs:46-47` (any non-message event, including a close, ends with "Discord gateway closed before READY"), `:49-51` (binary frame: "unexpected binary message"), `:52-53` (invalid JSON), `:72` | — |
| G19 | HELLO `heartbeat_interval` default (native, Worker inbox) | limit | Falls back to 41.25 s. | `gateway/mod.rs:286`; `cloudflare/src/inbox.rs:442`, `:476-478` (`41_250` ms when the field is missing) | — |
| G20 | HELLO `heartbeat_interval` (Worker unread) | dropped | No heartbeat timer at all (see Worker unread heartbeats). | `cloudflare/src/unread.rs:55-61` (op 10 only triggers IDENTIFY) | — |
| G21 | HELLO `_trace` | dropped | No caller-visible loss recorded. | `gateway/mod.rs:283-287` (reads only `op` and `heartbeat_interval`); `cloudflare/src/inbox.rs:475-478`; `cloudflare/src/unread.rs:55-61`; https://docs.discord.food/gateway/gateway-events#hello-structure | — |
| G22 | Native payload before HELLO | limit | Any other first op aborts the connection with "gateway sent op N before HELLO", which then backs off (`mod.rs:226-234`). | `gateway/mod.rs:278-285` | — |
| G23 | Native order of IDENTIFY and first heartbeat | limit | IDENTIFY or RESUME goes out first; the first heartbeat follows after the documented random offset. | `gateway/mod.rs:260-262` (`hello` → `identify_or_resume` → `run`), `:314` (first heartbeat at `interval * jitter`, jitter in [0, 1) at `:512-514`); https://docs.discord.food/gateway/using-gateway#heartbeat-interval | — |
| G24 | Native heartbeat cadence | limit | Independent of incoming traffic, as documented. | `gateway/mod.rs:320-327` (fixed deadline, re-armed to `now + interval` after each send) | — |
| G25 | Native heartbeat opcode: op 40 QoS Heartbeat only | present-mismatch | Every heartbeat reports a focused window, including those answering a server op 1 (`mod.rs:378`) and those after each op 41 (`:416`). | `gateway/mod.rs:52`, `:403-409` (`{"seq", "qos": {"active": true, "ver": 31, "reasons": ["foregrounded"]}}`), `QOS_VERSION = 31` at `:39`; https://docs.discord.food/gateway/gateway-events#qos-heartbeat ; README "Identity layer" X7 | F6/F11 exclude QoS imitation. Verify functional op 1 lifecycle independently. |
| G26 | Native op 41 Update Time Spent Session ID | present-mismatch | Sent on every READY and every 30 minutes. After RESUMED it is not sent immediately; the periodic tick resumes 30 minutes after the new socket opens. Sent whether or not anything is focused. | `gateway/mod.rs:53`; `:315-316` (interval created per connection, first tick 30 min after the socket opens, `TIME_SPENT_INTERVAL` at `:40`); `:328-330` (only while `session.id` is set); `:370` (right after READY); `:413-417` (each followed by an op 40); payload `{initialization_timestamp, session_id, client_launch_id}` from `transport/browser.rs:193-198`, `:221-223`; https://docs.discord.food/gateway/gateway-events#update-time-spent-session-id ; README "Identity layer" X8 | F6/F11 time-spent telemetry excluded. |
| G27 | Native zombie connection (no ACK before the next beat) | partial | The socket is dropped instead of closed with a non-1000/1001 code. The session is kept, so the next connection resumes after backoff. | `gateway/mod.rs:321-323` (returns `End::Reconnect`, no close frame sent); https://docs.discord.food/gateway/using-gateway#heartbeat-interval | — |
| G28 | Native HEARTBEAT_ACK | partial | Sets `acked`. No round-trip latency is measured or reported. | `gateway/mod.rs:351-352` | — |
| G29 | Native op 1 heartbeat request (receive) | partial | Answered at once with an op 40. The interval deadline and the `acked` flag are not changed. | `gateway/mod.rs:378`; `:326` is only in the timer arm; https://docs.discord.food/gateway/using-gateway#heartbeat-requests | — |
| G30 | Worker inbox heartbeat timer | partial | Each received frame restarts the timer, so a heartbeat goes out only after a full `heartbeat_interval` with no incoming frame. While dispatches keep arriving, no heartbeat is sent and the zombie check never runs. | `cloudflare/src/inbox.rs:449-452` (`Delay::from(interval)` rebuilt on every loop iteration and raced against the next frame), `:453-460`; https://docs.discord.food/gateway/using-gateway#heartbeat-interval | — |
| G31 | Worker inbox timer before HELLO | limit | If no frame arrives within 41.25 s of the socket opening, an op 1 with `d: null` goes out before IDENTIFY. | `cloudflare/src/inbox.rs:442` (initial `interval = 41_250` ms), `:453-459` | — |
| G32 | Worker inbox first-heartbeat jitter | missing | The first beat waits a full interval. | `cloudflare/src/inbox.rs:450` | — |
| G33 | Worker inbox heartbeat opcode | limit | Plain op 1; no op 40, no op 41. | `cloudflare/src/inbox.rs:458` (`{"op": 1, "d": seq}`) | — |
| G34 | Worker inbox op 1 heartbeat request (receive) | limit | Answered with op 1 and the last `s`; `acked` is not changed. | `cloudflare/src/inbox.rs:487` | — |
| G35 | Worker inbox zombie handling | limit | The task then ends; reconnecting waits for the next request or alarm, and is a fresh IDENTIFY. | `cloudflare/src/inbox.rs:454-456` (closes with 4000 "heartbeat not acknowledged") | — |
| G36 | Worker unread heartbeats | limit | Heartbeats only when Discord sends op 1, and echoes that packet's `s`, which the docs give as `null` for non-dispatch ops. The whole snapshot has a 20 s timeout (`unread.rs:12`, `:14-17`). | `cloudflare/src/unread.rs:62-64`; https://docs.discord.food/gateway/gateway-events#gateway-payload-structure | — |
| G37 | Native RESUME (op 6) | limit | Resumes whenever both `session.id` and `session.seq` are set. | `gateway/mod.rs:47`, `:290-294` (`{token, session_id, seq}`); https://docs.discord.food/gateway/using-gateway#resuming | — |
| G38 | Native `seq` tracking | limit | The first heartbeat of a new session carries `seq: null`. | `gateway/mod.rs:362-364` (any payload with a numeric `s`); reset to none on a fresh IDENTIFY (`:295`) | — |
| G39 | Native RESUMED | partial | `_trace` is ignored. In-memory `State` from before the drop is kept. Healthy is restored even if a sequence gap was reported during the replay. | `gateway/mod.rs:374-376` → `inbox/hub.rs:71-73` → `tracker.rs:175-180` (marks the store session healthy when `session != 0`); https://docs.discord.food/gateway/gateway-events#resumed | — |
| G40 | Store-side sequence checks | limit | A gap stays unhealthy until the next READY or RESUMED. | `tracker.rs:127-129` (READY resets `last_seq`), `:131-132` (`seq <= last` is ignored), `:133-136` (`seq > last + 1` marks the session unhealthy and reports "gateway sequence gap"), `:139`; `tracker.rs:184-186` via `gateway/mod.rs:202` (every connection end marks the session unhealthy) | — |
| G41 | Native in-memory `State` sequence checks | missing | A repeated sequence number is ignored by the store but still applied to the in-memory `State` (for example a second `mention_count` increment). | `gateway/mod.rs:372` (`live.handle` applies the event) runs before `:373` (`inbox.dispatch`, where `Tracker` filters repeats) | — |
| G42 | Native gateway without an inbox store | limit | No store ops, sequence checks or health tracking; only the in-memory `State` is kept. | `inbox/hub.rs:51-59` (returns before `Tracker::dispatch` when no store directory is set) | — |
| G43 | Native op 7 RECONNECT | limit | No close frame is sent before the socket is dropped. The session is kept, so it resumes. | `gateway/mod.rs:48`, `:379` → `End::ReconnectNow` → `:207` (reconnects immediately, no backoff); https://docs.discord.food/gateway/gateway-events#reconnect | — |
| G44 | Native op 9 INVALID_SESSION | partial | Always opens a new socket; the docs say the existing connection can be reused. `End::ReconnectNow` skips the exponential backoff (`:207`), so repeated op 9s retry every 1–5 s. | `gateway/mod.rs:49`, `:380-386` (resets the session unless `d == true`, sleeps `1 + 4 * jitter` s, i.e. 1–5 s, then `End::ReconnectNow`); https://docs.discord.food/gateway/gateway-events#invalid-session | — |
| G45 | Worker inbox RESUME | missing | Every reconnect is a fresh IDENTIFY and a new READY baseline. Events between the drop and the new READY are lost; the new READY's state replaces them. | `cloudflare/src/inbox.rs:436-506` (no `session_id` or `resume_gateway_url` kept; op 6 never sent) | — |
| G46 | Worker inbox op 7 / op 9 | partial | No immediate reconnect. The next `fetch` (`inbox.rs:193-200`) or the alarm (`RECOVERY = 60 s`, `inbox.rs:46`, `:210-227`) starts a new IDENTIFY. `d` of op 9 is not read. | `cloudflare/src/inbox.rs:500` (both return `Err("Discord asked to reconnect")`); `run_gateway` then marks the tracker disconnected and clears `connected` (`inbox.rs:426-432`) | — |
| G47 | Worker inbox close by Discord | partial | A 4004 authentication failure is retried on every request and every 60 s alarm within the active window. | `cloudflare/src/inbox.rs:461-463` (any close or stream end is "Discord closed the gateway"; the close code is not read) | — |
| G48 | Worker inbox idle close | limit | Checked once per loop iteration, so the close waits for the next frame or timer. Code 1000 ends the session. | `cloudflare/src/inbox.rs:43` (`ACTIVE_WINDOW_MS = 10 min`), `:331-333`, `:445-448` (closes with 1000 "idle"); https://docs.discord.food/gateway/using-gateway#initiating-a-disconnect | — |
| G49 | Worker inbox READY without a usable store | limit | Any store-open failure closes the socket with the reason "account mismatch"; the error returned is the tracker's `unavailable` text. | `cloudflare/src/inbox.rs:491-498` (closes with 1000 "account mismatch" whenever the tracker has no store after READY); `:295-305` (`open` refuses an account other than `DISCORD_ACCOUNT_ID`, or fails in `Store::new`) | — |
| G50 | Worker unread connection lifetime | limit | Each `discord_unread` call is one full IDENTIFY plus READY, then a 1000 close that ends the session. | `cloudflare/src/unread.rs:35-41` (closes with 1000 "snapshot finished" on drop), `:10-17` | — |
| G51 | Native reconnect backoff | limit | No caller-visible loss recorded. | `gateway/mod.rs:177` (starts at 1 s), `:233-234` (sleeps `backoff * (0.5 + jitter)`, then doubles), `MAX_BACKOFF = 60 s` at `:37`, `:230-232` (reset to 1 s after a connection that lasted more than 60 s) | — |
| G52 | Native close on token change or going offline | limit | No caller-visible loss recorded. | `gateway/mod.rs:331-340`, `:419-428` (sends close 1000 with an empty reason, `End::Stopped`), `:214-218` (clears the session and `Live`) | — |
| G53 | Native READY wait | limit | Tools fail with "the Discord gateway didn't become ready in time; try again" after 20 s. Mention resolution proceeds unresolved after 5 s. | `gateway/mod.rs:41` (`READY_TIMEOUT = 20 s`, used by `unread` at `:140` and `find_users` at `:145`), `:162-164` (5 s for mention resolution); `gateway/live.rs:63-69` | — |
| G54 | Native `ready` flag across reconnects | limit | After an ordinary drop, a fresh IDENTIFY or an op 9, `is_ready()` stays true. Tools read the previous session's `State` until the new READY replaces it (`reduce.rs:300`). | `gateway/live.rs:53-56` (reset only by `Live::reset`), called only for `Stopped` and `AuthFailed` (`gateway/mod.rs:216`, `:222`); set at `live.rs:84-86` | — |
| G55 | Native `auth_token` refresh | limit | Stores the new token through `credentials.refresh`. | `gateway/mod.rs:396-400`; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 3, AUTH_TOKEN_REFRESH) | Use refreshed credential only if delivered and validated. No copied capability to force delivery. |
| G56 | Worker inbox `auth_token` | dropped | A refreshed token in READY is not stored; the `DISCORD_TOKEN` secret is used as-is (`inbox.rs:235-239`). | `cloudflare/src/inbox.rs:488-499` | Worker refresh remains live-required. Provisioned secret is the credential authority until fenced rotation exists. |
| G57 | Worker unread `auth_token` | dropped | Same. | `cloudflare/src/unread.rs:65-67` | Worker refresh remains live-required. Provisioned secret is the credential authority until fenced rotation exists. |
| G58 | Gateway send rate limit (120 events per 60 s per connection) | missing | No client-side count or queue limit. | `gateway/live.rs:36` (`mpsc::unbounded_channel`), `gateway/mod.rs:341-344` (each queued command sent as it arrives); https://docs.discord.food/gateway/using-gateway#rate-limiting | — |
| G59 | Native queued op 8 after its waiter timed out | limit | An op 8 that timed out can still be sent later, after the tool has returned an error. | `gateway/mod.rs:341` (commands are taken only while `live.is_ready()`); `gateway/live.rs:118-124` (the waiter is dropped after 10 s, the queued command is not) | — |
| G60 | Native queued op 8 on a new connection before its READY | limit | A member search issued during a reconnect can be sent before the new session's READY or RESUMED. | `gateway/mod.rs:341` with the stale `ready` flag (`live.rs:53-56`); `gateway/mod.rs:261-262` (the command arm runs right after IDENTIFY or RESUME is sent) | — |

## 4.2. Gateway send opcodes and IDENTIFY fields

**Closes when** — Every send opcode and IDENTIFY field the protocol defines is available with documented types and limits.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| G61 | op 1 Heartbeat, native | met | Op 40 is sent instead (4.1). | `crates/discord-client/src/gateway/mod.rs:464` sends opcode 1 with the committed sequence. | — |
| G62 | op 1 Heartbeat, Worker inbox and unread | met | See 4.1. | `cloudflare/src/inbox.rs:690` and `cloudflare/src/unread.rs:70` send opcode 1 on the negotiated interval. | — |
| G63 | op 2 Identify `token` | limit | No caller-visible loss recorded. | `gateway/mod.rs:297`; `cloudflare/src/inbox.rs:480`; `cloudflare/src/unread.rs:57` | — |
| G64 | op 2 Identify `capabilities = 1_734_653`, native | present-mismatch | Bits listed in 4.8. | `gateway/mod.rs:36`, `:298`; README "Identity layer" X6 | F11 excludes the copied numeric bitfield. Verify inbound data shape on its own. |
| G65 | op 2 Identify `capabilities = 1734653`, Worker inbox and unread | present-mismatch | Same value as native. | `cloudflare/src/inbox.rs:480`; `cloudflare/src/unread.rs:57`; README "Identity layer" X9 | F11 excludes the copied numeric bitfield. Verify inbound data shape on its own. |
| G66 | op 2 Identify `properties`, native | present-mismatch | No caller-visible loss recorded. | `gateway/mod.rs:299` → `transport/browser.rs:203-204` (the super-properties object plus `is_fast_connect: true`), `:215-217`; README "Identity layer" X3 | F3/F11 exclude copied desktop properties. Required truthful protocol fields are functional. |
| G67 | op 2 Identify `properties`, Worker | limit | No caller-visible loss recorded. | `{"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"}` at `cloudflare/src/inbox.rs:481`, `cloudflare/src/unread.rs:58` | Keep truthful host properties where required. No desktop identity parity. |
| G68 | op 2 Identify `presence` | limit | Lets Discord apply the saved status, as the docs advise. | `gateway/mod.rs:301`, `cloudflare/src/inbox.rs:482`, `cloudflare/src/unread.rs:59` (`{"status": "unknown", "since": 0, "activities": [], "afk": false}`); https://docs.discord.food/gateway/gateway-events#identify-structure (footnote 1) | F6 excludes synthesized activity, idle and focus state. Preserve user settings during reads. |
| G69 | op 2 Identify `compress` | limit | See 4.1. | `gateway/mod.rs:302`; `cloudflare/src/inbox.rs:483`; `cloudflare/src/unread.rs:60` (`false`) | — |
| G70 | op 2 Identify `client_state.guild_versions = {}`, native | present-mismatch | No cached versions, so every READY carries full guild objects. | `gateway/mod.rs:303`; https://docs.discord.food/gateway/gateway-events#client-state-structure ; README "Identity layer" X6 | Functional guild cache versions may be used with verified state. F11 excludes copied fields for client parity. |
| G71 | op 2 Identify `client_state.guild_versions = {}`, Worker | limit | Same. | `cloudflare/src/inbox.rs:483`; `cloudflare/src/unread.rs:60` | Functional guild cache versions may be used with verified state. F11 excludes copied fields for client parity. |
| G72 | op 2 `client_state.highest_last_message_id` | missing | No caller-visible loss recorded. | `gateway/mod.rs:303`, `cloudflare/src/inbox.rs:483`, `cloudflare/src/unread.rs:60`; https://docs.discord.food/gateway/gateway-events#client-state-structure | — |
| G73 | op 2 `client_state.read_state_version` | missing | Read states are always sent in full. | Same lines | — |
| G74 | op 2 `client_state.user_guild_settings_version` | missing | User guild settings are always sent in full. | Same lines | — |
| G75 | op 2 `client_state.user_settings_version` | missing | No caller-visible loss recorded. | Same lines | — |
| G76 | op 2 `client_state.private_channels_version` | missing | `lazy_private_channels` is never produced. | Same lines; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 13) | — |
| G77 | op 2 `client_state.api_code_version` | missing | No caller-visible loss recorded. | Same lines | — |
| G78 | op 2 `client_state.initial_guild_id` | missing | INITIAL_GUILD is never produced. | Same lines; https://docs.discord.food/gateway/gateway-events#initial-guild | — |
| G79 | op 2 Identify `large_threshold` | missing | The server default applies (250 for users). For users, guilds over it stop sending non-stateful events without a subscription (op 37 row). | `gateway/mod.rs:296-304`; `cloudflare/src/inbox.rs:480-483`; `cloudflare/src/unread.rs:57-60`; https://docs.discord.food/gateway/gateway-events#identify-structure | Different defaults and visibility rules apply to user and bot sessions. |
| G80 | op 2 Identify `shard` | missing | Never needed for users (https://docs.discord.food/gateway/using-gateway#sharding). | `gateway/mod.rs:296-304` | Bot shard handling only. No user session shard parity. |
| G81 | op 2 Identify `intents` | missing | Required only for bots. | `gateway/mod.rs:296-304` | Bot intents only. User capability bitfield is out of scope under F11. |
| G82 | op 3 Presence Update | missing | Presence cannot be changed. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#update-presence | Explicit action only where supported. F6 excludes synthesized presence or activity during reads. |
| G83 | op 4 Voice State Update | missing | No voice join, leave or move. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#update-voice-state | Explicit native voice action only. Reads never join, move or disconnect user voice. |
| G84 | op 5 Voice Server Ping | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#ping-voice-server | Voice protocol only, separate from the account read path. |
| G85 | op 8 Request Guild Members: sender | partial | Native only, used by `discord_find_user` with `guild_id`. The Worker has no member search. | `gateway/live.rs:24-25` (`REQUEST_GUILD_MEMBERS = 8`), `:111-121`; https://docs.discord.food/gateway/gateway-events#request-guild-members | — |
| G86 | op 8 `guild_id` | met | One guild per request. | `ids_and_presence_request_assembles_each_guild_once` exercises the multi-guild user-ID and presence fields of the native `Discord::request_guild_members` API. | — |
| G87 | op 8 `query` | met | Prefix match on username or nickname, as documented. | `crates/discord-client/src/gateway/live.rs:155` validates an empty prefix before sending and bounds the request nonce. | — |
| G88 | op 8 `limit` | met | At most 10 members per search. | `crates/discord-client/src/gateway/members.rs:35` accepts prefix limits through 100. Native `discord_find_user` passes the requested member_limit in `crates/discord-mcp-server/src/tools/read.rs:261`. | — |
| G89 | op 8 with an empty `query` | met | An empty query sends an invalid request; the tool then waits out the 10 s timeout. | `crates/discord-client/src/gateway/live.rs:155` validates an empty prefix before sending and bounds the request nonce. | — |
| G90 | op 8 `presences` | met | No presences are requested. | `ids_and_presence_request_assembles_each_guild_once` exercises the multi-guild user-ID and presence fields of the native `Discord::request_guild_members` API. | — |
| G91 | op 8 `user_ids` | met | Members cannot be looked up by ID. | `ids_and_presence_request_assembles_each_guild_once` exercises the multi-guild user-ID and presence fields of the native `Discord::request_guild_members` API. | — |
| G92 | op 8 `nonce` | met | Within the limit. | `crates/discord-client/src/gateway/live.rs:155` validates an empty prefix before sending and bounds the request nonce. | — |
| G93 | op 8 reply wait | limit | No caller-visible loss recorded. | `gateway/live.rs:122-125` (10 s, then "Discord didn't answer the member search in time") | — |
| G94 | `discord_find_user` result assembly | limit | Known users match anywhere in the name while gateway members match only by prefix. At most 25 results. | `gateway/mod.rs:144-155` (known users first, then members not already listed); `reduce.rs:551-566` (known users matched by case-insensitive substring of username or global name, `nick: None`); `crates/discord-mcp-server/src/tools.rs:393` (`truncate(25)`) | — |
| G95 | op 13 Call Connect | missing | Bit 12 AUTO_CALL_CONNECT makes it unnecessary; CALL_CREATE is still dropped (4.5). | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-call-connect | No automatic call connections on passive reads. |
| G96 | op 14 Guild Subscriptions (deprecated) | missing | No guild subscription. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/opcodes-and-close-codes#gateway-opcodes | — |
| G97 | op 17 Lobby Voice States | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#update-lobby-voice-states | Explicit native voice action only. No hosted MCP mutation. |
| G98 | op 18 Stream Create | missing | No Go Live. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#create-stream | Explicit native stream action only. No hosted MCP mutation. |
| G99 | op 19 Stream Delete | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#delete-stream | Explicit native stream action only. No hosted MCP mutation. |
| G100 | op 20 Stream Watch | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#watch-stream | Explicit native stream action only. No hosted MCP mutation. |
| G101 | op 21 Stream Ping | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#ping-stream-server | Stream lifecycle only, separate from the passive account read path. |
| G102 | op 22 Stream Set Paused | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#set-stream-paused | Explicit native stream action only. No hosted MCP mutation. |
| G103 | op 28 Request Forum Unreads | missing | Per-thread unread counts in forum and media channels are not requested. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/opcodes-and-close-codes#gateway-opcodes | — |
| G104 | op 29 Remote Command | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#remote-command-(send) | Remote device/session command needs an explicit action. Do not send while reading. |
| G105 | op 30 Request Deleted Entity IDs | missing | Not needed while `guild_versions` is empty. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#get-deleted-entity-ids-not-matching-hash | — |
| G106 | op 31 Request Soundboard Sounds | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-soundboard-sounds | — |
| G107 | op 32 Speed Test Create (deprecated) | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#create-speed-test | Deprecated RTC test. Do not create speed tests as account read plumbing. |
| G108 | op 33 Speed Test Delete (deprecated) | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#delete-speed-test | Deprecated RTC test. Do not delete speed tests as account read plumbing. |
| G109 | op 34 Request Last Messages | missing | LAST_MESSAGES is never produced. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-last-messages | — |
| G110 | op 35 Search Recent Members | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#search-recent-members | — |
| G111 | op 36 Request Channel Statuses (deprecated) | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-channel-statuses | — |
| G112 | op 37 Guild Subscriptions Bulk | missing | No guild is ever subscribed. In guilds over `large_threshold` the docs say non-stateful events stop; the reducer's comment at `reduce.rs:403-404` states that new messages then arrive only as PASSIVE_UPDATE_V2 `last_message_id`. Message bodies, edits, deletes, reactions and mention counting are then missing for those guilds until the next READY. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#identify-structure (`large_threshold`); https://docs.discord.food/gateway/gateway-events#passive-update-v2 | — |
| G113 | op 38 Guild Channels Resync | missing | CHANNEL_SYNC is never produced. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#resync-guild-channels | — |
| G114 | op 39 Request Channel Member Count | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-channel-member-count | — |
| G115 | op 42 Lobby Voice Server Ping | missing | No caller-visible loss recorded. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#ping-lobby-voice-server | Voice protocol only, separate from the passive account read path. |
| G116 | op 43 Request Channel Info | missing | Voice channel statuses and extra fields are not requested. | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-channel-info | — |

## 4.3. Gateway receive opcodes and close codes

**Closes when** — Every receive opcode and close code is handled, or ignored with the documented effect.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| G117 | op 0 Dispatch with an unknown `t` | dropped | Sequence still recorded (scope note). | `reduce.rs:484`; `gateway/live.rs:83`; `cloudflare/src/inbox.rs:337` | — |
| G118 | op 0 Dispatch without `t` | limit | Treated as an unknown event. | `gateway/mod.rs:367`; `cloudflare/src/inbox.rs:489` (`unwrap_or_default()` gives `""`) | — |
| G119 | Other receive opcodes | dropped | No caller-visible loss recorded. | `gateway/mod.rs:387` (`_ => {}`); `cloudflare/src/inbox.rs:501`; `cloudflare/src/unread.rs:69` | — |
| G120 | Close 4000 Unknown error | limit | Reconnects with backoff and resumes. | `gateway/mod.rs:465` (default arm: reconnect, keep the session) | — |
| G121 | Close 4001 Unknown opcode | partial | Treated as transient: reconnect and resume with backoff. | `gateway/mod.rs:465` | — |
| G122 | Close 4002 Decode error | partial | Same. | `gateway/mod.rs:465` | — |
| G123 | Close 4003 Not authenticated | limit | Fresh IDENTIFY after backoff. | `gateway/mod.rs:57`, `:460-463` (clears the session, reconnects) | — |
| G124 | Close 4004 Authentication failed, native | limit | Waits for a new token. | `gateway/mod.rs:58`, `:459`, `:219-225` (warns, clears the session and `Live`, rejects the token) | — |
| G125 | Close 4004 Authentication failed, Worker inbox | missing | Retried like any close (4.1). | `cloudflare/src/inbox.rs:461-463` | — |
| G126 | Close 4005 Already authenticated | partial | Reconnects and keeps the session. | `gateway/mod.rs:465` | — |
| G127 | Close 4007 Invalid `seq` | limit | Fresh IDENTIFY. | `gateway/mod.rs:59`, `:460-463` | — |
| G128 | Close 4008 Rate limited | partial | Normal backoff and resume; no separate throttle. | `gateway/mod.rs:465` | — |
| G129 | Close 4009 Session timed out | limit | Fresh IDENTIFY. | `gateway/mod.rs:60`, `:460-463` | — |
| G130 | Close 4010 Invalid shard | partial | Retried forever with backoff. | `gateway/mod.rs:465` | Bot shard validation only. |
| G131 | Close 4011 Sharding required | partial | Same. | `gateway/mod.rs:465` | Bot shard validation only. |
| G132 | Close 4012 Invalid API version | partial | Same. | `gateway/mod.rs:465` | — |
| G133 | Close 4013 Invalid intent(s) | partial | Same. | `gateway/mod.rs:465` | Bot intent validation only. |
| G134 | Close 4014 Disallowed intent(s) | partial | Same. | `gateway/mod.rs:465` | Bot intent validation only. |
| G135 | Close 4015 Too many sessions | limit | Session kept; retried with 30–90 s sleeps (`:233`). | `gateway/mod.rs:61`, `:464`, `:208-213` (warns, sets backoff to `MAX_BACKOFF` = 60 s) | User session ceiling. Bot re-identification limits are separate. |
| G136 | Close 4016 Connection request canceled | partial | Retried. | `gateway/mod.rs:465` | — |

## 4.4. Handled dispatch events: fields read and fields ignored

**Closes when** — Every field of every handled dispatch event is read, or its absence is recorded as intentional.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| G137 | READY | partial | Replaces the whole `State`, emits `Op::Baseline`, an `Op::Scope` for every channel except categories (`reduce.rs:571-573`), and an `Op::ReadState` for every type-0 read state. Field detail in 4.6. | `reduce.rs:299-312`, `:671-723`; `gateway/mod.rs:368-371`, `:392-401`; `gateway/live.rs:84-86` | — |
| G138 | MESSAGE_CREATE: read | met | No caller-visible loss recorded. | `crates/discord-client/src/inbox/reduce/message/mod.rs:65` and `crates/discord-client/src/inbox/reduce/message/changes.rs:22` apply author, DM, explicit mention and own-message rules. `follows_mutes_and_mention_rules`. | — |
| G139 | MESSAGE_CREATE: ignored | dropped | `channel_type`, `member`, `mentions[].member`, `metadata`, `moderation_metadata`, `flags` (incl. SUPPRESS_NOTIFICATIONS), `author.bot`, `webhook_id`, `thread`, `position` are not interpreted. A mention counts even when the message suppresses notifications. | `reduce.rs:870-927`; https://docs.discord.food/gateway/gateway-events#message-object-extra-fields | — |
| G140 | MESSAGE_CREATE in a DM or group DM | met | Every message from someone else counts as a mention unless the DM is muted; a direct mention counts even when muted. Only type 2 (RECIPIENT_REMOVE) is excluded. | `crates/discord-client/src/inbox/reduce/message/mod.rs:65` and `crates/discord-client/src/inbox/reduce/message/changes.rs:22` apply author, DM, explicit mention and own-message rules. `follows_mutes_and_mention_rules`. | — |
| G141 | MESSAGE_CREATE from a blocked user | met | Never counts as a mention; the message is still stored and advances `last_message_id`. | `crates/discord-client/src/inbox/reduce/message/mod.rs:65` and `crates/discord-client/src/inbox/reduce/message/changes.rs:22` apply author, DM, explicit mention and own-message rules. `follows_mutes_and_mention_rules`. | — |
| G142 | MESSAGE_CREATE without `guild_id` in a guild channel (ephemeral) | met | Takes the DM branch: it counts as a mention unless the channel is muted, and in an unknown channel it creates a DM-type entry (`:887`). | `crates/discord-client/src/inbox/reduce/message/mod.rs:70` requires a known channel. `crates/discord-client/src/inbox/reduce/message/changes.rs:23` uses that channel’s guild for mention classification. | — |
| G143 | MESSAGE_CREATE in an unknown channel | met | User accounts are synced only threads they joined, so a message in an unjoined thread becomes a type-0 "channel" with no parent. Its access uses guild base permissions without the parent's overwrites (`reduce.rs:644-655`). | `crates/discord-client/src/inbox/reduce/message/mod.rs:70` requires a known channel. `crates/discord-client/src/inbox/reduce/message/changes.rs:23` uses that channel’s guild for mention classification. | — |
| G144 | MESSAGE_CREATE own message | met | No caller-visible loss recorded. | `crates/discord-client/src/inbox/reduce/message/mod.rs:65` and `crates/discord-client/src/inbox/reduce/message/changes.rs:22` apply author, DM, explicit mention and own-message rules. `follows_mutes_and_mention_rules`. | — |
| G145 | MESSAGE_UPDATE: read | met | Top-level keys replace cached ones; a nested object such as `embeds` is replaced whole. An update for an uncached message becomes a partial row. | `message_update_repairs_a_partial_body_and_preserves_nested_identity` applies nested partial updates, explicit null and an empty array, then repairs an uncached update by ID. | — |
| G146 | MESSAGE_UPDATE: mentions | met | An edit that adds a mention does not count; one that removes it leaves the mention row and `mention_count`. | `edits_and_bulk_deletes_keep_the_badge_and_inbox_mentions_in_sync`, `edits_of_backfilled_messages_reindex_the_stored_body_without_guessing_the_count`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:188`. | — |
| G147 | MESSAGE_UPDATE `tts` | met | The merge overwrites a cached `tts: true` with `false`. | `edits_and_bulk_deletes_keep_the_badge_and_inbox_mentions_in_sync`, `edits_of_backfilled_messages_reindex_the_stored_body_without_guessing_the_count`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:188`. | — |
| G148 | MESSAGE_DELETE: read | met | `guild_id` ignored. | `edits_and_bulk_deletes_keep_the_badge_and_inbox_mentions_in_sync`, `edits_of_backfilled_messages_reindex_the_stored_body_without_guessing_the_count`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:188`. | — |
| G149 | MESSAGE_DELETE: read state | met | In-memory `read_states.mention_count` and `channels.last_message_id` are not adjusted, so a deleted unread mention still counts in native `discord_unread` (`reduce.rs:495-523`). | `edits_and_bulk_deletes_keep_the_badge_and_inbox_mentions_in_sync`, `edits_of_backfilled_messages_reindex_the_stored_body_without_guessing_the_count`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:188`. | — |
| G150 | MESSAGE_DELETE_BULK | met | `guild_id` ignored. Same read-state limit as MESSAGE_DELETE. | `edits_and_bulk_deletes_keep_the_badge_and_inbox_mentions_in_sync`, `edits_of_backfilled_messages_reindex_the_stored_body_without_guessing_the_count`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:188`. | — |
| G151 | MESSAGE_REACTION_ADD / _REMOVE: read | met | No caller-visible loss recorded. | `vote_and_debounced_reaction_dispatches_update_cached_results_once` and `reactions_update_cached_counts`. | — |
| G152 | MESSAGE_REACTION_ADD / _REMOVE `type` | met | If a payload carries only `type`, a super reaction is counted as normal: wrong `count_details`, and `me` set instead of `me_burst`. | `vote_and_debounced_reaction_dispatches_update_cached_results_once` and `reactions_update_cached_counts`. | — |
| G153 | MESSAGE_REACTION_ADD: ignored | dropped | `message_author_id`, `guild_id`, `member`, `burst_colors` are not read. | `reduce.rs:87-98`, `:125-126` (new entries get no `burst_colors`) | — |
| G154 | Reaction on an uncached or deleted message | met | Dropped; nothing is backfilled. | `uncached_reactions_repair_the_exact_message_once_and_leave_tombstones_alone` drives repair, duplicate delivery and deletion through SQLite and the history fetch fixture. | — |
| G155 | MESSAGE_REACTION_REMOVE_EMOJI / _REMOVE_ALL | met | `guild_id` ignored. | `crates/discord-client/src/inbox/reduce/reaction.rs:157` validates the supplied guild against the known channel before changing cached reactions. | — |
| G156 | MESSAGE_ACK: read | met | A missing or null `mention_count` keeps the earlier value, as documented. `last_acked_id` is overwritten, not maxed (`:473`), so an older ack moves it back. An ack for an unknown channel creates a read state (`:472`). | `received_ack_filters_mentions_and_preserves_versioned_badge_fields` dispatches MESSAGE_ACK through `reduce::read_state::State::on_ack` and queries channel and mention pages. It checks unknown channels, backward/manual/stale markers, flags, nullable counts, and last_viewed. | — |
| G157 | MESSAGE_ACK: ignored | met | `ack_type`, `manual`, `flags`, `last_viewed`, `version` are not read. An ack with a non-zero `ack_type` is applied as a channel read state. | `received_ack_filters_mentions_and_preserves_versioned_badge_fields` dispatches MESSAGE_ACK through `reduce::read_state::State::on_ack` and queries channel and mention pages. It checks unknown channels, backward/manual/stale markers, flags, nullable counts, and last_viewed. | — |
| G158 | CHANNEL_CREATE / CHANNEL_UPDATE: read | partial | Re-emits an `Op::Scope` for the channel and its direct children (`:355-357`). | `reduce.rs:352-358`, `:826-854`: `id`, `guild_id`, `name`, `last_message_id` (max with the previous value, `:837-839`), `permission_overwrites[]` `id`/`type`/`allow`/`deny` (`perms.rs:32-43`; previous ones kept when the key is absent, `:840-844`), `parent_id`, `type`, `recipient_ids[]`, `recipients[].id` (`:856-868`) | — |
| G159 | CHANNEL_CREATE for a DM or group DM | met | A DM with someone not seen before is named by raw user ID instead of `@username`. | `crates/discord-client/src/inbox/reduce/channel.rs:17` adds recipient objects before naming the DM. | — |
| G160 | CHANNEL_CREATE / CHANNEL_UPDATE: ignored | met | `origin_channel_id`, `topic`, `nsfw`, `position`, `rate_limit_per_user`, `flags`, `owner_id`, `icon`, `last_pin_timestamp`, `available_tags`, `default_*`, `bitrate`, `user_limit`, `rtc_region`, `video_quality_mode`, `status` are not read. | `crates/discord-client/src/inbox/reduce/channel.rs:292` keeps channel metadata and default fields. `crates/discord-client/src/inbox/read/inbox.rs:201` returns the metadata. | — |
| G161 | CHANNEL_DELETE / THREAD_DELETE | met | Non-thread children of a deleted category keep a `parent_id` that points at nothing. | `crates/discord-client/src/inbox/reduce/channel.rs:30` detaches surviving children and restates their threads. | — |
| G162 | THREAD_CREATE / THREAD_UPDATE | met | `newly_created`, `member` (incl. `muted`, `mute_config`), `thread_metadata` (archived, locked), `member_count`, `message_count`, `applied_tags` are not read. Archived threads stay listed. | `crates/discord-client/src/inbox/reduce/thread.rs:6` advances forum and media heads and projects self-post reads. `forum_overrides_and_partial_thread_members_update_only_supplied_fields` checks thread state. | — |
| G163 | THREAD_CREATE in a forum or media channel | met | The parent's `last_message_id`, which the docs say tracks the last thread created, is not advanced. | `crates/discord-client/src/inbox/reduce/thread.rs:6` advances forum and media heads and projects self-post reads. `forum_overrides_and_partial_thread_members_update_only_supplied_fields` checks thread state. | — |
| G164 | THREAD_LIST_SYNC | met | `channel_ids[]` is ignored, so threads absent from the sync are not removed. `members[]` is ignored. | `crates/discord-client/src/inbox/reduce/thread.rs:35` reconciles supplied parents, removes missing threads, and applies the member list. | — |
| G165 | GUILD_CREATE: read | partial | No caller-visible loss recorded. | `reduce.rs:313-316`, `:793-813`: `id`, `properties.name` or `name`, `properties.owner_id` or `owner_id`, `roles[]` `id`/`name`/`permissions`, `channels[]`, `threads[]` | — |
| G166 | GUILD_CREATE: own member | met | For a guild joined mid-session, or unavailable at READY, `my_roles` stays empty until a GUILD_MEMBER_UPDATE. Access then uses @everyone only (`reduce.rs:636`), so role-granted channels look inaccessible, and role mentions don't count (`:775-779`). | `crates/discord-client/src/inbox/reduce/guild.rs:314` consumes supplied members before computing access. | — |
| G167 | GUILD_CREATE: ignored | dropped | `joined_at`, `large`, `unavailable`, `geo_restricted`, `member_count`, `presences`, `voice_states`, `activity_instances`, `stage_instances`, `guild_scheduled_events`, `data_mode`, `partial_updates`, `channel_updates`, `unable_to_sync_deletes`, `stickers`, `emojis`, `premium_subscription_count`, and every `properties` key other than `name` and `owner_id`. (`soundboard_sounds` is omitted under bit 10.) | `reduce.rs:793-813`; https://docs.discord.food/gateway/gateway-events#gateway-guild-structure | — |
| G168 | GUILD_UPDATE | partial | Other guild fields are ignored. Roles missing from a `roles` array are not deleted (`set_roles` only inserts, `:815-824`). | `reduce.rs:317-330` (`id`, `name`, `owner_id`, `roles[]`) | — |
| G169 | GUILD_DELETE `unavailable: true` | partial | In-memory channels, roles and settings are kept. `geo_restricted` ignored. | `reduce.rs:386-390` → `Op::ScopeUncertain` → `store.rs:684-689` (session 0 for the guild's scopes) | — |
| G170 | GUILD_DELETE (left or removed) | met | `guild_names`, `settings`, `role_names` and `read_states` for the guild are kept. | `crates/discord-client/src/inbox/reduce/guild.rs:279` discards guild state. `crates/discord-client/src/inbox/store/apply.rs:115` purges guild scopes. | — |
| G171 | GUILD_ROLE_CREATE / _UPDATE | partial | `color`, `position`, `hoist`, `mentionable`, `flags`, `tags` ignored. | `reduce.rs:331-341` (`guild_id`, `role.id`, `role.name`, `role.permissions`) | — |
| G172 | GUILD_ROLE_DELETE | met | `role_names` keeps the deleted role, so `<@&id>` still resolves to the old name (`reduce.rs:940-941`). | `crates/discord-client/src/inbox/reduce/guild.rs:246` removes role names, permissions and membership. `role_inventory_revokes_overwrites_and_mention_roles` covers inventory replacement. | — |
| G173 | GUILD_MEMBER_UPDATE | partial | `communication_disabled_until` (timeout), `pending`, `flags`, `nick` and the rest are ignored; a timed-out account still reports `send = true`. Other members' updates are dropped (`:427-429`). | `reduce.rs:426-434` (`user.id` must be own; `guild_id`, `roles[]`); https://docs.discord.food/gateway/gateway-events#guild-member-update-structure | User delivery is limited to subscribed members and responses to the account’s actions. Bot delivery uses the documented member-intent rules. |
| G174 | GUILD_MEMBERS_CHUNK | partial | `chunk_index`/`chunk_count` are ignored, so the first chunk resolves the request. `guild_id`, `not_found`, `presences` are ignored. A chunk with no matching waiter is dropped. Found members are not added to `State.users`. The Worker has no handler (falls to `reduce.rs:484`). | `gateway/live.rs:74-82` (routed by `nonce` to a waiter, never applied to `State`), `:126-134` (`members[].user.id`, `.username`, `.global_name`, `members[].nick`); https://docs.discord.food/gateway/gateway-events#guild-members-chunk-structure | — |
| G175 | PASSIVE_UPDATE_V2 | partial | `guild_id`, `updated_channels[].last_pin_timestamp`, `updated_voice_states`, `removed_voice_states`, `updated_members` ignored. Mentions in passive guilds are not counted. | `reduce.rs:405-419` (`updated_channels[].id`, `.last_message_id`; known channels only, `:409`) → `Op::Activity` → `store.rs:704-713`; https://docs.discord.food/gateway/gateway-events#passive-update-v2-structure | — |
| G176 | USER_GUILD_SETTINGS_UPDATE | met | `message_notifications`, `channel_overrides[].message_notifications`, `mobile_push`, `hide_muted_channels`, `mute_scheduled_events`, `notify_highlights`, `flags`, `channel_overrides[].collapsed`, `version` ignored. "Only @mentions" and "Nothing" levels do not hide channels from unread. | `notification_overrides_and_low_importance_mentions`, `forum_overrides_and_partial_thread_members_update_only_supplied_fields`, `crates/discord-client/src/inbox/reduce/settings.rs:147`, and `crates/discord-client/src/inbox/reduce/features.rs:115`. | — |
| G177 | Thread mutes | met | A muted thread is still reported unread and still counts as unmuted in scopes. | `forum_overrides_and_partial_thread_members_update_only_supplied_fields` and `crates/discord-client/src/inbox/reduce/channel.rs:155` cover thread mute, notification flags and archived visibility. | — |
| G178 | RELATIONSHIP_ADD | met | `user` is not passed to `add_user`, so new friends are not found by `discord_find_user` until the next READY. A type change arrives as RELATIONSHIP_ADD, and a change from blocked to another type does not unblock. `nickname`, `since`, `should_notify`, `user_ignored` ignored. | `relationship_and_keyed_settings_updates_preserve_unmentioned_data`, `crates/discord-client/src/inbox/reduce/relationship.rs:6`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:60`. | — |
| G179 | RELATIONSHIP_REMOVE | met | `type` ignored; any removal clears a block. | `relationship_and_keyed_settings_updates_preserve_unmentioned_data`, `crates/discord-client/src/inbox/reduce/relationship.rs:6`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:60`. | — |

## 4.5. Dispatch events not handled

**Closes when** — Every dispatch event is handled or recorded as deliberately unhandled, and no event opens a sequence gap.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| G180 | INITIAL_GUILD | missing | Never produced, because `initial_guild_id` is not sent (4.2). | `reduce.rs:484`; #initial-guild | — |
| G181 | READY_SUPPLEMENTAL | met | Arrives because bit 5 is set; fields in 4.7. | `crates/discord-client/src/inbox/reduce/ready.rs:88` applies supplemental DMs and members by guild. `cloudflare/src/unread.rs:128` also applies supplemental dispatches. | If delivered, apply Supplemental. No copied Identify capabilities to induce it. |
| G182 | RATE_LIMITED | met | A rate-limited op 8 (1 per guild per session per 30 s, https://docs.discord.food/gateway/using-gateway#sub-rate-limits) is reported as "didn't answer the member search in time" after 10 s (`gateway/live.rs:122-125`). | `rate_limited_member_request_returns_the_delay_without_resending` asserts the retry delay and absence of a second Gateway send. | — |
| G183 | REMOTE_COMMAND | missing | No caller-visible loss recorded. | `reduce.rs:484`; #remote-command-(receive) | — |
| G184 | ACTIVITY_INVITE_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #activity-invite-create | Scoped OAuth2 Gateway only. Neither ordinary user token host nor bot token qualifies. |
| G185 | AUTH_SESSION_CHANGE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #auth-session-change | — |
| G186 | AUTHENTICATOR_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #authenticator-create | — |
| G187 | AUTHENTICATOR_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #authenticator-update | — |
| G188 | AUTHENTICATOR_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #authenticator-delete | — |
| G189 | APPLICATION_COMMAND_PERMISSIONS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #application-command-permissions-update | — |
| G190 | AUTO_MODERATION_RULE_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #auto-moderation-rule-create | — |
| G191 | AUTO_MODERATION_RULE_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #auto-moderation-rule-update | — |
| G192 | AUTO_MODERATION_RULE_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #auto-moderation-rule-delete | — |
| G193 | AUTO_MODERATION_ACTION_EXECUTION | missing | No caller-visible loss recorded. | `reduce.rs:484`; #auto-moderation-action-execution | — |
| G194 | AUTO_MODERATION_MENTION_RAID_DETECTION | missing | No caller-visible loss recorded. | `reduce.rs:484`; #auto-moderation-mention-raid-detection | — |
| G195 | BILLING_POPUP_BRIDGE_CALLBACK | missing | No caller-visible loss recorded. | `reduce.rs:484`; #billing-popup-bridge-callback | — |
| G196 | CALL_CREATE | met | Bit 12 AUTO_CALL_CONNECT delivers it for existing calls; ringing DM calls are not visible. | `incoming_call_updates_the_dm_without_opening_voice` checks the ringing list and its removal on the inbox page after CALL_CREATE, CALL_UPDATE and CALL_DELETE. | — |
| G197 | CALL_UPDATE | met | No caller-visible loss recorded. | `incoming_call_updates_the_dm_without_opening_voice` checks the ringing list and its removal on the inbox page after CALL_CREATE, CALL_UPDATE and CALL_DELETE. | — |
| G198 | CALL_DELETE | met | No caller-visible loss recorded. | `incoming_call_updates_the_dm_without_opening_voice` checks the ringing list and its removal on the inbox page after CALL_CREATE, CALL_UPDATE and CALL_DELETE. | — |
| G199 | CHANNEL_SYNC | missing | Never requested (op 38). | `reduce.rs:484`; #channel-sync | — |
| G200 | CHANNEL_UPDATE_PARTIAL | met | OAuth2 contexts only. | `crates/discord-client/src/inbox/reduce/guild.rs:8` routes scoped passive heads, pins and member changes. `passive_heads_wait_for_verified_channel_details`. | Scoped OAuth2 Gateway only. Regular account uses other unread events. |
| G201 | CHANNEL_INFO | met | No caller-visible loss recorded. | `channel_info_and_voice_session_updates_replace_and_clear_supplied_fields` exercises CHANNEL_INFO, VOICE_CHANNEL_START_TIME_UPDATE and VOICE_CHANNEL_STATUS_UPDATE. | — |
| G202 | CHANNEL_STATUSES | met | No caller-visible loss recorded. | `channel_metadata_deltas_stay_in_the_announced_guild` verifies status removal and channel presence counts after the respective inbound dispatches. | — |
| G203 | CHANNEL_MEMBER_COUNT_UPDATE | met | No caller-visible loss recorded. | `channel_metadata_deltas_stay_in_the_announced_guild` verifies status removal and channel presence counts after the respective inbound dispatches. | — |
| G204 | CHANNEL_UNREAD_UPDATE | met | Replaced by PASSIVE_UPDATE_V2 under bit 14, except for directory channels, which still send it and are dropped. | `crates/discord-client/src/inbox/reduce/guild.rs:8` routes scoped passive heads, pins and member changes. `passive_heads_wait_for_verified_channel_details`. | — |
| G205 | CHANNEL_PINS_UPDATE | met | `last_pin_timestamp` is not tracked. A MESSAGE_UPDATE `pinned` change is merged into a cached body (`store.rs:907-909`). | `pin_only_unread_clears_after_versioned_pin_ack`. | — |
| G206 | CHANNEL_PINS_ACK | met | No caller-visible loss recorded. | `pin_only_unread_clears_after_versioned_pin_ack`. | Observe inbound only. No outgoing pin ACK. |
| G207 | CHANNEL_RECIPIENT_ADD | met | The name of an unnamed group DM (`dm_name`, `reduce.rs:856-868`) goes stale. | `crates/discord-client/src/inbox/reduce/channel.rs:400` updates group membership and resolves names from the user inventory. `crates/discord-client/src/inbox/reduce/ready.rs:150` loads deduplicated users and own members. | — |
| G208 | CHANNEL_RECIPIENT_REMOVE | met | Same. Leaving a group DM yourself also arrives as CHANNEL_DELETE (handled). | `crates/discord-client/src/inbox/reduce/channel.rs:400` updates group membership and resolves names from the user inventory. `crates/discord-client/src/inbox/reduce/ready.rs:150` loads deduplicated users and own members. | — |
| G209 | CONSOLE_COMMAND_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #console-command-update | — |
| G210 | CONVERSATION_SUMMARY_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #conversation-summary-update | — |
| G211 | CREATOR_MONETIZATION_RESTRICTIONS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #creator-monetization-restrictions-update | — |
| G212 | DELETED_ENTITY_IDS | met | No caller-visible loss recorded. | `missing_deletes_fence_guild_until_reconciled_and_recheck_surviving_roles`. | — |
| G213 | DM_SETTINGS_UPSELL_SHOW | missing | No caller-visible loss recorded. | `reduce.rs:484`; #dm-settings-upsell-show | — |
| G214 | THREAD_MEMBER_UPDATE | met | Own joined-thread state and per-thread mute (`flags`, `muted`, `mute_config`) are not tracked. | `private_thread_removal_and_guild_outage_withhold_unread` and `forum_overrides_and_partial_thread_members_update_only_supplied_fields`. | — |
| G215 | THREAD_MEMBERS_UPDATE | met | Being removed from a private thread (`removed_member_ids`) does not remove its scope. | `private_thread_removal_and_guild_outage_withhold_unread` and `forum_overrides_and_partial_thread_members_update_only_supplied_fields`. | — |
| G216 | EMBEDDED_ACTIVITY_UPDATE_V2 | missing | No caller-visible loss recorded. | `reduce.rs:484`; #embedded-activity-update-v2 | — |
| G217 | ENTITLEMENT_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #entitlement-create | — |
| G218 | ENTITLEMENT_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #entitlement-update | — |
| G219 | ENTITLEMENT_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #entitlement-delete | — |
| G220 | EXPERIMENT_SESSION_OVERRIDE_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #experiment-session-override-create | F7 experiment handling excluded from client parity. |
| G221 | EXPERIMENT_SESSION_OVERRIDE_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #experiment-session-override-delete | F7 experiment handling excluded from client parity. |
| G222 | FRIEND_SUGGESTION_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #friend-suggestion-create | — |
| G223 | FRIEND_SUGGESTION_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #friend-suggestion-delete | — |
| G224 | GAME_SERVER_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #game-server-create | — |
| G225 | GAME_SERVER_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #game-server-update | — |
| G226 | GAME_SERVER_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #game-server-delete | — |
| G227 | GIFT_CODE_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #gift-code-create | — |
| G228 | GIFT_CODE_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #gift-code-update | — |
| G229 | GUILD_APPLICATION_COMMAND_INDEX_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-application-command-index-update | — |
| G230 | GUILD_APPLIED_BOOSTS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-applied-boosts-update | — |
| G231 | GUILD_AUDIT_LOG_ENTRY_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-audit-log-entry-create | — |
| G232 | GUILD_BAN_ADD | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-ban-add | — |
| G233 | GUILD_BAN_REMOVE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-ban-remove | — |
| G234 | GUILD_BULK_BAN_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-bulk-ban-update | — |
| G235 | GUILD_DIRECTORY_ENTRY_CREATE | missing | Directory channels' `last_message_id` advances only through this event (#channel-update), so their unread state goes stale. | `reduce.rs:484`; #guild-directory-entry-create | — |
| G236 | GUILD_DIRECTORY_ENTRY_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-directory-entry-update | — |
| G237 | GUILD_DIRECTORY_ENTRY_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-directory-entry-delete | — |
| G238 | GUILD_EMOJIS_UPDATE | missing | Custom emoji names are not tracked. | `reduce.rs:484`; #guild-emojis-update | — |
| G239 | GUILD_STICKERS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-stickers-update | — |
| G240 | GUILD_FEATURE_ACK | met | Non-channel read states are not tracked (also filtered at READY, `reduce.rs:709`). | `pages_non_channel_badges_and_applies_feature_ack` and `crates/discord-client/src/inbox/reduce/features.rs:84` cover typed feature heads and badges. `crates/discord-client/src/inbox/store/read_state.rs:253` computes feature unread state. | Observe inbound only. No outgoing feature ACK. |
| G241 | GUILD_JOIN_REQUEST_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-join-request-create | — |
| G242 | GUILD_JOIN_REQUEST_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-join-request-update | — |
| G243 | GUILD_JOIN_REQUEST_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-join-request-delete | — |
| G244 | GUILD_MEMBER_ADD | met | No caller-visible loss recorded. | `crates/discord-client/src/inbox/reduce/mod.rs:308` and `crates/discord-client/src/inbox/reduce/mod.rs:321` apply own membership changes. `private_thread_removal_and_guild_outage_withhold_unread` covers removal. | A regular user receives only its own member-add event. Use a bot with GUILD_MEMBERS intent for another member’s join. |
| G245 | GUILD_MEMBER_REMOVE | met | Removal of the account itself arrives as GUILD_DELETE (handled). | `crates/discord-client/src/inbox/reduce/mod.rs:308` and `crates/discord-client/src/inbox/reduce/mod.rs:321` apply own membership changes. `private_thread_removal_and_guild_outage_withhold_unread` covers removal. | User delivery is limited to self, subscribed members, and responses to the account’s actions. Bot delivery requires the GUILD_MEMBERS intent. |
| G246 | GUILD_OFFICIAL_GAME_APPLICATIONS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-official-game-applications-update | — |
| G247 | GUILD_POWERUP_ENTITLEMENTS_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-powerup-entitlements-create | — |
| G248 | GUILD_POWERUP_ENTITLEMENTS_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-powerup-entitlements-delete | — |
| G249 | GUILD_SCHEDULED_EVENT_CREATE | met | No caller-visible loss recorded. | `crates/discord-client/src/inbox/reduce/features.rs:103` updates the newest scheduled event on creation or deletion. | — |
| G250 | GUILD_SCHEDULED_EVENT_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-scheduled-event-update | — |
| G251 | GUILD_SCHEDULED_EVENT_DELETE | met | No caller-visible loss recorded. | `crates/discord-client/src/inbox/reduce/features.rs:103` updates the newest scheduled event on creation or deletion. | — |
| G252 | GUILD_SCHEDULED_EVENT_EXCEPTION_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-scheduled-event-exception-create | — |
| G253 | GUILD_SCHEDULED_EVENT_EXCEPTION_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-scheduled-event-exception-update | — |
| G254 | GUILD_SCHEDULED_EVENT_EXCEPTION_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-scheduled-event-exception-delete | — |
| G255 | GUILD_SCHEDULED_EVENT_EXCEPTIONS_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-scheduled-event-exceptions-delete | — |
| G256 | GUILD_SCHEDULED_EVENT_USER_ADD | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-scheduled-event-user-add | — |
| G257 | GUILD_SCHEDULED_EVENT_USER_REMOVE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-scheduled-event-user-remove | — |
| G258 | GUILD_SOUNDBOARD_SOUND_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-soundboard-sound-create | — |
| G259 | GUILD_SOUNDBOARD_SOUND_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-soundboard-sound-update | — |
| G260 | GUILD_SOUNDBOARD_SOUND_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-soundboard-sound-delete | — |
| G261 | GUILD_SOUNDBOARD_SOUNDS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-soundboard-sounds-update | — |
| G262 | SOUNDBOARD_SOUNDS | missing | No caller-visible loss recorded. | `reduce.rs:484`; #soundboard-sounds | — |
| G263 | GUILD_INTEGRATIONS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #guild-integrations-update | — |
| G264 | INTEGRATION_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #integration-create | — |
| G265 | INTEGRATION_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #integration-update | — |
| G266 | INTEGRATION_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #integration-delete | — |
| G267 | INTERACTION_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #interaction-create | Application callback, distinct from user-initiated REST interactions. |
| G268 | INTERACTION_FAILURE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #interaction-failure | — |
| G269 | INTERACTION_SUCCESS | missing | No caller-visible loss recorded. | `reduce.rs:484`; #interaction-success | — |
| G270 | APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #application-command-autocomplete-response | — |
| G271 | INTERACTION_MODAL_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #interaction-modal-create | — |
| G272 | INTERACTION_IFRAME_MODAL_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #interaction-iframe-modal-create | — |
| G273 | SOCIAL_LAYER_SKU_PURCHASE_ELIGIBILITY_RESPONSE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #social-layer-sku-purchase-eligibility-response | — |
| G274 | INVITE_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #invite-create | — |
| G275 | INVITE_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #invite-delete | — |
| G276 | MESSAGE_POLL_VOTE_ADD | met | Cached `poll.results` is not updated. | `vote_and_debounced_reaction_dispatches_update_cached_results_once` and `reactions_update_cached_counts`. | — |
| G277 | MESSAGE_POLL_VOTE_REMOVE | met | Same. | `vote_and_debounced_reaction_dispatches_update_cached_results_once` and `reactions_update_cached_counts`. | — |
| G278 | MESSAGE_REACTION_ADD_MANY | met | Bit 13 makes Discord debounce reactions into this event (`reactions[].users[]`, `reactions[].emoji`); they are dropped and cached `reactions` counts fall behind (`reduce.rs:91-97` has no arm for it). | `vote_and_debounced_reaction_dispatches_update_cached_results_once` and `reactions_update_cached_counts`. | Decode inbound batches where delivered. No new copied Identify capability. |
| G279 | REACTION_NOTIFICATION_SENT | missing | Reactions to the account's own messages are not surfaced. | `reduce.rs:484`; #reaction-notification-sent | — |
| G280 | RECENT_MENTION_DELETE | met | The store's `mention` row is kept after Discord drops the recent mention. | `recent_mentions_respect_read_marker_suppression_and_dismissal`. | Observe inbound only. No outgoing mention ACK or deletion. |
| G281 | LAST_MESSAGES | missing | Never requested (op 34). | `reduce.rs:484`; #last-messages | — |
| G282 | NOTIFICATION_CENTER_ITEM_CREATE | met | No caller-visible loss recorded. | `crates/discord-client/src/inbox/reduce/features.rs:130` increments the notification-center badge. `crates/discord-client/src/inbox/reduce/relationship.rs:49` adjusts it on request transitions. | — |
| G283 | NOTIFICATION_CENTER_ITEM_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #notification-center-item-delete | — |
| G284 | NOTIFICATION_CENTER_ITEMS_ACK | missing | No caller-visible loss recorded. | `reduce.rs:484`; #notification-center-items-ack | Observe inbound only. No outgoing notification ACK. |
| G285 | NOTIFICATION_CENTER_ITEM_COMPLETED | missing | No caller-visible loss recorded. | `reduce.rs:484`; #notification-center-item-completed | — |
| G286 | NOTIFICATION_SETTINGS_UPDATE | met | No caller-visible loss recorded. | `notification_overrides_and_low_importance_mentions`, `forum_overrides_and_partial_thread_members_update_only_supplied_fields`, `crates/discord-client/src/inbox/reduce/settings.rs:147`, and `crates/discord-client/src/inbox/reduce/features.rs:115`. | — |
| G287 | OAUTH2_TOKEN_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #oauth2-token-create | — |
| G288 | OAUTH2_TOKEN_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #oauth2-token-delete | — |
| G289 | OAUTH2_TOKEN_REVOKE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #oauth2-token-revoke | — |
| G290 | PAYMENT_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #payment-update | — |
| G291 | PRESENCE_UPDATE | missing | Status, activities and profile changes of others are not tracked. | `reduce.rs:484`; #presence-update | — |
| G292 | QUESTS_USER_STATUS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #quests-user-status-update | — |
| G293 | QUESTS_USER_COMPLETION_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #quests-user-completion-update | — |
| G294 | RELATIONSHIP_UPDATE | met | Friend nickname changes are ignored. | `relationship_and_keyed_settings_updates_preserve_unmentioned_data`, `crates/discord-client/src/inbox/reduce/relationship.rs:6`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:60`. | — |
| G295 | GAME_RELATIONSHIP_ADD | missing | No caller-visible loss recorded. | `reduce.rs:484`; #game-relationship-add | — |
| G296 | GAME_RELATIONSHIP_REMOVE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #game-relationship-remove | — |
| G297 | GAME_INVITE_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #game-invite-create | — |
| G298 | GAME_INVITE_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #game-invite-delete | — |
| G299 | GAME_INVITE_DELETE_MANY | missing | No caller-visible loss recorded. | `reduce.rs:484`; #game-invite-delete-many | — |
| G300 | LOBBY_CREATE | missing | Bit 16 is not set, so LOBBY_CREATE streams on connect if lobbies exist. | `reduce.rs:484`; #lobby-create | — |
| G301 | LOBBY_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-update | — |
| G302 | LOBBY_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-delete | — |
| G303 | LOBBY_MEMBER_ADD | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-member-add | — |
| G304 | LOBBY_MEMBER_CONNECT | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-member-connect | — |
| G305 | LOBBY_MEMBER_DISCONNECT | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-member-disconnect | — |
| G306 | LOBBY_MEMBER_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-member-update | — |
| G307 | LOBBY_MEMBER_REMOVE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-member-remove | — |
| G308 | LOBBY_MESSAGE_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-message-create | — |
| G309 | LOBBY_MESSAGE_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-message-update | — |
| G310 | LOBBY_MESSAGE_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-message-delete | — |
| G311 | LOBBY_VOICE_STATE_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-voice-state-update | — |
| G312 | LOBBY_VOICE_SERVER_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #lobby-voice-server-update | — |
| G313 | PASSIVE_UPDATE_V1 | missing | Bit 11 is not set and bit 14 supersedes it. | `reduce.rs:484`; #passive-update-v1 | — |
| G314 | SAVED_MESSAGE_CREATE | missing | Bookmarks are not tracked. | `reduce.rs:484`; #saved-message-create | — |
| G315 | SAVED_MESSAGE_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #saved-message-delete | — |
| G316 | SESSIONS_REPLACE | missing | Other sessions' status is not tracked. | `reduce.rs:484`; #sessions-replace | — |
| G317 | STAGE_INSTANCE_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #stage-instance-create | — |
| G318 | STAGE_INSTANCE_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #stage-instance-update | — |
| G319 | STAGE_INSTANCE_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #stage-instance-delete | — |
| G320 | STREAM_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #stream-create | — |
| G321 | STREAM_SERVER_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #stream-server-update | — |
| G322 | STREAM_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #stream-update | — |
| G323 | STREAM_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #stream-delete | — |
| G324 | SPEED_TEST_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #speed-test-create | — |
| G325 | SPEED_TEST_SERVER_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #speed-test-server-update | — |
| G326 | SPEED_TEST_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #speed-test-update | — |
| G327 | SPEED_TEST_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #speed-test-delete | — |
| G328 | TYPING_START | missing | No caller-visible loss recorded. | `reduce.rs:484`; #typing-start | — |
| G329 | USER_UPDATE | missing | Own profile changes are ignored; the account's own name is not kept anyway (4.6). | `reduce.rs:484`; #user-update | — |
| G330 | USER_APPLICATION_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-application-update | — |
| G331 | USER_APPLICATION_REMOVE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-application-remove | — |
| G332 | USER_APPLICATION_IDENTITY_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-application-identity-update | — |
| G333 | USER_APPLICATION_IDENTITY_REMOVE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-application-identity-remove | — |
| G334 | USER_CONNECTIONS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-connections-update | — |
| G335 | USER_MERGE_OPERATION_COMPLETED | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-merge-operation-completed | — |
| G336 | USER_NON_CHANNEL_ACK | met | Bit 7 is set; non-channel read states are not tracked. | `pages_non_channel_badges_and_applies_feature_ack` and `crates/discord-client/src/inbox/reduce/features.rs:84` cover typed feature heads and badges. `crates/discord-client/src/inbox/store/read_state.rs:253` computes feature unread state. | Observe inbound only. No outgoing feature ACK. |
| G337 | USER_NOTE_UPDATE | missing | Bit 0 is set; notes are not tracked. | `reduce.rs:484`; #user-note-update | — |
| G338 | USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_CREATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-premium-guild-subscription-slot-create | — |
| G339 | USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-premium-guild-subscription-slot-update | — |
| G340 | USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_DELETE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-premium-guild-subscription-slot-delete | — |
| G341 | USER_SETTINGS_PROTO_UPDATE | missing | Bit 9 is set; protobuf settings changes are ignored. | `reduce.rs:484`; #user-settings-proto-update | Observe inbound only for reads. No automatic settings rewrite. |
| G342 | USER_SETTINGS_UPDATE | missing | Not expected: bit 9 suppresses it. | `reduce.rs:484`; #user-settings-update | Observe inbound only for reads. No automatic settings rewrite. |
| G343 | AUDIO_SETTINGS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #audio-settings-update | — |
| G344 | USER_PAYMENT_BROWSER_CHECKOUT_DONE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-payment-browser-checkout-done | — |
| G345 | USER_PAYMENT_CLIENT_ADD | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-payment-client-add | — |
| G346 | USER_PAYMENT_SOURCES_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-payment-sources-update | — |
| G347 | USER_SUBSCRIPTIONS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #user-subscriptions-update | — |
| G348 | USER_REQUIRED_ACTION_UPDATE | met | A required action is not surfaced. | `required_action_is_visible_on_an_empty_inbox_and_clears` checks READY and update notices on the public inbox page. | — |
| G349 | VOICE_STATE_UPDATE | met | No caller-visible loss recorded. | `voice_rosters_reconcile_supplemental_passive_and_individual_updates` checks supplemental rosters, individual movement and passive removal. | — |
| G350 | VOICE_SERVER_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #voice-server-update | — |
| G351 | VOICE_CHANNEL_EFFECT_SEND | missing | No caller-visible loss recorded. | `reduce.rs:484`; #voice-channel-effect-send | — |
| G352 | VOICE_CHANNEL_START_TIME_UPDATE | met | No caller-visible loss recorded. | `channel_info_and_voice_session_updates_replace_and_clear_supplied_fields` exercises CHANNEL_INFO, VOICE_CHANNEL_START_TIME_UPDATE and VOICE_CHANNEL_STATUS_UPDATE. | — |
| G353 | VOICE_CHANNEL_STATUS_UPDATE | met | No caller-visible loss recorded. | `channel_info_and_voice_session_updates_replace_and_clear_supplied_fields` exercises CHANNEL_INFO, VOICE_CHANNEL_START_TIME_UPDATE and VOICE_CHANNEL_STATUS_UPDATE. | — |
| G354 | VIRTUAL_CURRENCY_BALANCE_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #virtual-currency-balance-update | — |
| G355 | WEBHOOKS_UPDATE | missing | No caller-visible loss recorded. | `reduce.rs:484`; #webhooks-update | — |

## 4.6. READY fields

**Closes when** — Every READY field is consumed or explicitly dropped.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| G356 | `user` | partial | `username`, `global_name`, flags and the rest are ignored; the account's own name is not in `State.users`. | `reduce.rs:673` (`user.id` only) | — |
| G357 | `users[]` | partial | `discriminator`, `avatar`, `bot`, `public_flags` and the rest are ignored. | `reduce.rs:676-678`, `:783-791` (`id`, `username`, `global_name`); `cloudflare/src/unread.rs:105-110` (`id`, `username`) | — |
| G358 | `relationships[]` | met | `nickname`, `since`, `user_ignored`, `stranger_request` and non-block types are ignored. Under DEDUPE_USER_OBJECTS (bit 4) user objects move to `users`, so names come from there. Worker unread ignores blocks. | `relationship_and_keyed_settings_updates_preserve_unmentioned_data`, `crates/discord-client/src/inbox/reduce/relationship.rs:6`, and `crates/discord-client/src/inbox/reduce/message/changes.rs:60`. | — |
| G359 | `guilds[]` read keys | met | Worker unread ignores roles and overwrites, so it can list channels the account cannot view. | `crates/discord-client/src/inbox/reduce/channel.rs:192` computes effective access. `crates/discord-client/src/inbox/reduce/read_state.rs:120` and `crates/discord-client/src/inbox/store/read_state.rs:63` gate both lists. `guild_without_roles_is_unknown_not_denied`. | — |
| G360 | `guilds[]` other keys | dropped | Same list as GUILD_CREATE: ignored (4.4). | `reduce.rs:793-813`; https://docs.discord.food/gateway/gateway-events#gateway-guild-structure | — |
| G361 | `guilds[]` with `unavailable: true` | partial | Stored scopes of that guild keep an older session number, so `View::verified` (`tracker.rs:42-44`) fails them until GUILD_CREATE arrives. In-memory unread omits the guild. | `first_inbox_page_reports_only_current_outage_metadata_even_without_rows` and `private_thread_removal_and_guild_outage_withhold_unread`. | Refuted on verification: channel.rs:212-213 returns no access for an unavailable guild, so State::unread (read_state.rs:128) silently drops its channels, and cloudflare/src/unread.rs:31-35 renders only {unread} with no outage signal. Only discord_inbox reports outages. |
| G362 | `guilds[].channels[]`, `guilds[].threads[]`, `private_channels[]`: channel keys | met | Other channel keys as in CHANNEL_CREATE: ignored (4.4). | `crates/discord-client/src/inbox/reduce/channel.rs:292` keeps channel metadata and default fields. `crates/discord-client/src/inbox/read/inbox.rs:201` returns the metadata. | — |
| G363 | `guilds[].threads[].member` | met | Thread join and mute state from READY is ignored. | `forum_overrides_and_partial_thread_members_update_only_supplied_fields` and `crates/discord-client/src/inbox/reduce/channel.rs:155` cover thread mute, notification flags and archived visibility. | — |
| G364 | `private_channels[].recipients[]` | met | Used only when present; under bit 4 they are `recipient_ids`, resolved through `users[]` (`reduce.rs:856-868`). | `crates/discord-client/src/inbox/reduce/channel.rs:400` updates group membership and resolves names from the user inventory. `crates/discord-client/src/inbox/reduce/ready.rs:150` loads deduplicated users and own members. | — |
| G365 | `merged_members[][]` | met | `nick`, `communication_disabled_until`, `pending`, `flags`, `joined_at` are ignored. Worker unread ignores `merged_members`. | `a_partial_own_member_timeout_preserves_roles_and_expires` and `crates/discord-client/src/inbox/reduce/guild.rs:68` retain own-member fields from the shared READY projection. | — |
| G366 | `read_state` (versioned `entries` or a plain array) | met | `partial` and `version` ignored. Entry keys `last_acked_id` (non-channel types only), `badge_count`, `last_pin_timestamp`, `flags`, `last_viewed` ignored. | `advertise_only_versions_with_a_complete_base_and_merge_partial_feature_markers`, `pin_only_unread_clears_after_versioned_pin_ack`, and `received_ack_filters_mentions_and_preserves_versioned_badge_fields` exercise partial versions, non-channel thresholds, pins, flags and last_viewed. `State::from_ready` accepts plain and versioned arrays. | — |
| G367 | `read_state` missing (Worker unread) | met | The call fails with "Discord READY did not include account read states". | `unread_coverage_distinguishes_absence_partial_and_empty_baselines_and_guild_outages`; both hosted unread paths pass `State::unread_coverage` to `cloudflare/src/unread.rs` render. | — |
| G368 | Channels with no read-state entry | limit | Never reported unread at READY time, even when they have messages; native gains an entry on the next MESSAGE_CREATE (`reduce.rs:895`). | `reduce.rs:500` (`self.read_states.get(id)?`); `cloudflare/src/unread.rs:134-136` | — |
| G369 | `read_state` types 1–5 | met | GUILD_EVENT, NOTIFICATION_CENTER, GUILD_HOME, GUILD_ONBOARDING_QUESTION and MESSAGE_REQUESTS read states, delivered because bit 7 is set, are discarded. | `pages_non_channel_badges_and_applies_feature_ack` and `crates/discord-client/src/inbox/reduce/features.rs:84` cover typed feature heads and badges. `crates/discord-client/src/inbox/store/read_state.rs:253` computes feature unread state. | — |
| G370 | `user_guild_settings` (versioned or plain) | met | Same keys read and ignored as USER_GUILD_SETTINGS_UPDATE (4.4). Worker unread reads only `muted` and `mute_config.end_time` (guild and overrides) and skips `suppress_*`; its parent walk stops after 32 levels (`unread.rs:152`). | `notification_overrides_and_low_importance_mentions`, `forum_overrides_and_partial_thread_members_update_only_supplied_fields`, `crates/discord-client/src/inbox/reduce/settings.rs:147`, and `crates/discord-client/src/inbox/reduce/features.rs:115`. | — |
| G371 | `session_id`, native | met | Kept for op 6. | `socket_resumes_replays_and_detects_a_missing_ack` captures native op 6. `replay_after_restart_checks_owner_and_sequence` validates the restored resume origin. | — |
| G372 | `session_id`, Worker | met | No resume (4.1). | `cloudflare/src/inbox.rs:309` restores the committed GatewaySession. The Worker connects to resume_origin and sends resume_payload in `gateway`. `checkpoint_commits_even_empty_dispatches_and_rolls_back_on_failure` covers the shared session store. | — |
| G373 | `resume_gateway_url`, native | met | No caller-visible loss recorded. | `socket_resumes_replays_and_detects_a_missing_ack` captures native op 6. `replay_after_restart_checks_owner_and_sequence` validates the restored resume origin. | — |
| G374 | `resume_gateway_url`, Worker | met | No caller-visible loss recorded. | `cloudflare/src/inbox.rs:309` restores the committed GatewaySession. The Worker connects to resume_origin and sends resume_payload in `gateway`. `checkpoint_commits_even_empty_dispatches_and_rolls_back_on_failure` covers the shared session store. | — |
| G375 | `auth_token` | limit | See 4.1. | `gateway/mod.rs:396-400` (native stores it); `cloudflare/src/inbox.rs:488-499`, `cloudflare/src/unread.rs:65-67` (Worker drops it) | Credential refresh is functional only when delivered. Keep token out of projections. No F11 copying. |
| G376 | `_trace` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G377 | `v` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G378 | `user_settings` (deprecated) | dropped | No caller-visible loss recorded. | https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 4: omitted under bit 9) | — |
| G379 | `user_settings_proto` | dropped | The base64 protobuf is not decoded. | `reduce.rs:671-723` (not read) | — |
| G380 | `notification_settings` | met | No caller-visible loss recorded. | `notification_overrides_and_low_importance_mentions`, `forum_overrides_and_partial_thread_members_update_only_supplied_fields`, `crates/discord-client/src/inbox/reduce/settings.rs:147`, and `crates/discord-client/src/inbox/reduce/features.rs:115`. | — |
| G381 | `guild_join_requests` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G382 | `game_relationships` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G383 | `friend_suggestion_count` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G384 | `connected_accounts` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G385 | `notes` | dropped | No caller-visible loss recorded. | https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 5: omitted under bit 0) | — |
| G386 | `presences` | dropped | No caller-visible loss recorded. | https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 6: replaced by `merged_presences` under bit 4) | — |
| G387 | `merged_presences` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G388 | `linked_users` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G389 | `application` | dropped | OAuth2 or bot only. | `reduce.rs:671-723` (not read) | — |
| G390 | `scopes` | dropped | OAuth2 only. | `reduce.rs:671-723` (not read) | Scoped OAuth2 Gateway field for documented context. Do not require it with an ordinary account or bot token. |
| G391 | `session_type` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G392 | `sessions` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G393 | `static_client_session_id` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | F4/F6/F11 exclude reuse as copied client identity or activity. No account state projection required. |
| G394 | `auth_session_id_hash` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | Authentication session metadata only. Keep out of telemetry and general projections. |
| G395 | `analytics_token` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | F7 telemetry excluded. Keep token out of logs and projections. |
| G396 | `auth` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G397 | `required_action` | met | Not surfaced. | `required_action_is_visible_on_an_empty_inbox_and_clears` checks READY and update notices on the public inbox page. | — |
| G398 | `country_code` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G399 | `geo_ordered_rtc_regions` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G400 | `consents` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | F7 covers telemetry/experiments. No consent updates in read paths. |
| G401 | `tutorial` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G402 | `shard` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | Bot shard metadata. Core user READY has no shard target. |
| G403 | `api_code_version` | dropped | Not echoed in `client_state` (4.2). | `reduce.rs:671-723` (not read) | — |
| G404 | `experiments` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | F7 experiment parity excluded. |
| G405 | `guild_experiments` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | F7 experiment parity excluded. |
| G406 | `apex_experiments` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | F7 experiment parity excluded. |
| G407 | `explicit_content_scan_version` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G408 | `pending_payments` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G409 | `av_sf_protocol_floor` | dropped | OAuth2 only. | `reduce.rs:671-723` (not read) | Scoped OAuth2 Gateway field for documented context. Do not require it with an ordinary account or bot token. |
| G410 | `feature_flags` | dropped | OAuth2 only. | `reduce.rs:671-723` (not read) | Scoped OAuth2 Gateway field for documented context. Do not require it with an ordinary account or bot token. |
| G411 | `lobbies` | dropped | No caller-visible loss recorded. | https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 12: needs bit 16, not set) | Scoped OAuth2 Gateway field for documented context. Do not require it with an ordinary account or bot token. |
| G412 | `user_application_profiles` | dropped | OAuth2 only. | `reduce.rs:671-723` (not read) | Scoped OAuth2 Gateway field for documented context. Do not require it with an ordinary account or bot token. |
| G413 | `connection_request_data` | dropped | OAuth2 only. | `reduce.rs:671-723` (not read) | Scoped OAuth2 Gateway field for documented context. Do not require it with an ordinary account or bot token. |
| G414 | `ad_personalization_toggles_disabled` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | F7 ad/personalization parity excluded. |
| G415 | `broadcaster_user_ids` (deprecated) | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |
| G416 | `regional_feature_config` | dropped | No caller-visible loss recorded. | `reduce.rs:671-723` (not read) | — |

## 4.7. READY_SUPPLEMENTAL fields

**Closes when** — Every READY_SUPPLEMENTAL field is consumed or explicitly dropped.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| G417 | `guilds[].id` | met | No caller-visible loss recorded. | `crates/discord-client/src/inbox/reduce/ready.rs:88` applies supplemental DMs and members by guild. `cloudflare/src/unread.rs:128` also applies supplemental dispatches. |
| G418 | `guilds[].voice_states` | met | Who is in voice is unknown. | `voice_rosters_reconcile_supplemental_passive_and_individual_updates` checks supplemental rosters, individual movement and passive removal. | — |
| G419 | `guilds[].activity_instances` | dropped | No caller-visible loss recorded. | `reduce.rs:484` |
| G420 | `merged_members` | dropped | Own roles still come from READY's `merged_members` (`reduce.rs:687-700`); other members' nicknames and roles are unknown. | `reduce.rs:484`; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 7) |
| G421 | `merged_presences` | dropped | No caller-visible loss recorded. | `reduce.rs:484` |
| G422 | `lazy_private_channels` | dropped | Populated only when `private_channels_version` is sent, which it never is. | `reduce.rs:484`; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 13) |
| G423 | `disclose` | dropped | No caller-visible loss recorded. | `reduce.rs:484` |
| G424 | `game_invites` | dropped | No caller-visible loss recorded. | `reduce.rs:484` |

## 4.8. Capability bits in `1_734_653` and their event effects

**Closes when** — Every capability bit is declared because a handler consumes it; no bit is set for an unhandled event.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| G425 | Bit 0 LAZY_USER_NOTES set | present-mismatch | READY has no `notes`; USER_NOTE_UPDATE is unhandled. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G426 | Bit 2 VERSIONED_READ_STATES set | met | `entries` are unwrapped; `version` and `partial` ignored. | `advertise_only_versions_with_a_complete_base_and_merge_partial_feature_markers` and `stale_delta_cannot_introduce_a_badge_and_null_clears_last_viewed`. | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G427 | Bit 3 VERSIONED_USER_GUILD_SETTINGS set | met | Same. | `advertise_only_versions_with_a_complete_base_and_merge_partial_feature_markers` and `stale_delta_cannot_introduce_a_badge_and_null_clears_last_viewed`. | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G428 | Bit 4 DEDUPE_USER_OBJECTS set | met | User objects are read from `users`, own member from `merged_members`, DM recipients from `recipient_ids`. | `crates/discord-client/src/inbox/reduce/channel.rs:400` updates group membership and resolves names from the user inventory. `crates/discord-client/src/inbox/reduce/ready.rs:150` loads deduplicated users and own members. | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G429 | Bit 5 PRIORITIZED_READY_PAYLOAD set | met | READY is split; READY_SUPPLEMENTAL is unhandled (4.7). | `crates/discord-client/src/inbox/reduce/ready.rs:88` applies supplemental DMs and members by guild. `cloudflare/src/unread.rs:128` also applies supplemental dispatches. | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G430 | Bit 6 MULTIPLE_GUILD_EXPERIMENT_POPULATIONS set | present-mismatch | `guild_experiments` is not read, so no effect on state. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning this bit. F7 excludes experiment parity. Undocumented bits have no accepted delivery claim. |
| G431 | Bit 7 NON_CHANNEL_READ_STATES set | met | Non-channel read states arrive and are discarded; USER_NON_CHANNEL_ACK and GUILD_FEATURE_ACK are unhandled. | `pages_non_channel_badges_and_applies_feature_ack` and `crates/discord-client/src/inbox/reduce/features.rs:84` cover typed feature heads and badges. `crates/discord-client/src/inbox/store/read_state.rs:253` computes feature unread state. | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G432 | Bit 8 AUTH_TOKEN_REFRESH set | present-mismatch | Native stores a refreshed token; the Worker drops it. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; `gateway/mod.rs:396-400` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G433 | Bit 9 USER_SETTINGS_PROTO set | present-mismatch | READY carries `user_settings_proto` (not decoded); USER_SETTINGS_PROTO_UPDATE is unhandled; USER_SETTINGS_UPDATE is suppressed. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G434 | Bit 10 CLIENT_STATE_V2 set | present-mismatch | `properties` is unwrapped; `data_mode`, `partial_updates`, `channel_updates` ignored. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; `reduce.rs:797-802` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G435 | Bit 12 AUTO_CALL_CONNECT set | present-mismatch | CALL_CREATE arrives for existing calls and is dropped. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G436 | Bit 13 DEBOUNCE_MESSAGE_REACTIONS set | met | MESSAGE_REACTION_ADD_MANY arrives and is dropped. | `vote_and_debounced_reaction_dispatches_update_cached_results_once` and `reactions_update_cached_counts`. | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G437 | Bit 14 PASSIVE_GUILD_UPDATE_V2 set | present-mismatch | PASSIVE_UPDATE_V2 is handled for `last_message_id` only. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G438 | Bits 17, 19, 20 set | limit | Undocumented; their effect on events is unknown. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; the docs table ends at bit 16 (https://docs.discord.food/gateway/using-gateway#list-of-capabilities) | F11 excludes copying or tuning this bit. F7 excludes experiment parity. Undocumented bits have no accepted delivery claim. |
| G439 | Bit 1 NO_AFFINE_USER_IDS not set | limit | Presences and member sync for implicit relationships are not suppressed. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G440 | Bit 11 PASSIVE_GUILD_UPDATE not set | limit | Superseded by bit 14. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G441 | Bit 15 CHANNEL_OBFUSCATION not set | limit | No caller-visible loss recorded. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G442 | Bit 16 AUTO_LOBBY_CONNECT not set | limit | No `lobbies` in READY; LOBBY_CREATE streams instead and is dropped. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | F11 excludes copying or tuning the capability bitfield. Verify any documented inbound consequence independently. |
| G443 | Bit 18 not set | limit | No caller-visible loss recorded. | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; undocumented | F11 excludes copying or tuning this bit. F7 excludes experiment parity. Undocumented bits have no accepted delivery claim. |

