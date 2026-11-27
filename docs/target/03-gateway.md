## 4. Gateway opcodes, events and READY data not handled

Scope: every gateway opcode, close code, dispatch event, READY field, READY_SUPPLEMENTAL field and capability bit that docs.discord.food lists, checked against the three gateway clients in this repo. (1) **Native**: `crates/discord-client/src/gateway/mod.rs` (connection), `gateway/live.rs` (READY wait, member search), `inbox/reduce.rs` (`State::apply`, the reducer), `inbox/tracker.rs` (sequence and session trust), `inbox/hub.rs` (native store host) and `inbox/store.rs` (how each `Op` is stored); short paths `gateway/…`, `inbox/…`, `transport/…` and `json.rs` are under `crates/discord-client/src/`, and `reduce.rs`, `store.rs`, `tracker.rs`, `perms.rs` are in `inbox/`. (2) **Worker inbox**: `cloudflare/src/inbox.rs` (Durable Object gateway), which runs the same `State::apply` reducer and `Tracker` (`inbox.rs:335-345`). (3) **Worker unread**: `cloudflare/src/unread.rs`, a one-shot connection that reads READY and closes. Docs pages: https://docs.discord.food/gateway/gateway-events, https://docs.discord.food/gateway/using-gateway, https://docs.discord.food/gateway/opcodes-and-close-codes and https://docs.discord.food/topics/read-state; a bare `#anchor` in a row is a heading on the gateway-events page. The sanitized desktop-app trace (`scratchpad/trace/app-api.json`) is keyed by REST method and path only; it has no gateway frames and no `GET v9 /gateway` key, so only G1 cites it. Every dispatch event that no arm names falls to `_ => Vec::new()` at `reduce.rs:484`; its sequence number is still recorded (`gateway/mod.rs:362-364`, `:372-373`, `tracker.rs:130-140`, with the empty-ops early return at `tracker.rs:155-157` after `last_seq` is set), so dropping it opens no sequence gap. Items marked present-mismatch are present in the code and are listed in README "Identity layer" (X2, X3, X6–X9); they are described here, not proposed for change. MESSAGE_REACTION_ADD, _REMOVE, _REMOVE_EMOJI and _REMOVE_ALL are handled through `Op::Reaction` (`reduce.rs:69-74`, `:459-469`, `store.rs:756-760`, `:932-961`); MESSAGE_REACTION_ADD_MANY is not (see 4.5).

### 4.1 Connection, encoding, compression, heartbeat, resume and reconnect

| ID | Item | Status | Evidence | Effect |
|---|---|---|---|---|
| G1 | Native gateway URL `wss://gateway.discord.gg` + `/?encoding=json&v=9&compress=zlib-stream` | limit | `gateway/mod.rs:32-33`, `:252`; https://docs.discord.food/gateway/using-gateway#connecting ; `app-api.json` has no `GET v9 /gateway` key | Hard-coded host. Get Gateway (`GET /gateway`) is never called: no `/gateway` REST path exists in `crates/`, `src/` or `cloudflare/src`, so no URL is fetched or cached. API v9, JSON. |
| G2 | Native resume host | limit | `gateway/mod.rs:247-250` (`resume_gateway_url` used only when `session.id` and `session.resume_url` are both set), `:291-294` (op 6 sent when `session.id` and `session.seq` are set) | A READY without `resume_gateway_url` still leads to an op 6 on the default host, which the docs say raises the disconnect rate (https://docs.discord.food/gateway/using-gateway#preparing-to-resume). |
| G3 | Native ETF encoding | missing | `gateway/mod.rs:33` (`encoding=json`); https://docs.discord.food/gateway/using-gateway#using-etf-encoding | JSON only. |
| G4 | Native zlib-stream transport compression | limit | `gateway/mod.rs:469-509` (`Inflater`; `Decompress::new(true)` at `:481`; `SYNC_FLUSH = [0, 0, 0xff, 0xff]` at `:477`; suffix check at `:488`); new `Inflater` per connection at `:253`; https://docs.discord.food/gateway/using-gateway#zlib-stream-compression | Buffers frames until the 4-byte suffix, then inflates through one context per connection, as documented. |
| G5 | Native inflate buffers | limit | `gateway/mod.rs:487` (`pending.extend_from_slice`), `:491` (output capacity `pending.len() * 4`), `:494-496` (grows by `max(capacity, 4096)` whenever spare capacity is under 4096 bytes), `:506` (`pending.clear()`) | No upper bound on `pending` or on one inflated payload. |
| G6 | Native zstd-stream transport compression | missing | `gateway/mod.rs:33`; https://docs.discord.food/gateway/using-gateway#zstd-stream-compression | Not supported. |
| G7 | Native WebSocket `permessage-deflate` offer | present-mismatch | `transport/browser.rs:75-87` (`WEBSOCKET_HEADERS` sends `sec-websocket-extensions: permessage-deflate; client_max_window_bits`), `transport/mod.rs:155-158`; README "Identity layer" X2 | The extension is offered but cannot be decoded. If Discord accepts it, the connect fails with "accepted permessage-deflate, which this client can't decode" and backs off (`gateway/mod.rs:226-234`). |
| G8 | Legacy payload compression (`compress: true` in IDENTIFY), all three clients | missing | `gateway/mod.rs:302`, `cloudflare/src/inbox.rs:483`, `cloudflare/src/unread.rs:60` (all `"compress": false`); https://docs.discord.food/gateway/using-gateway#payload-compression | Always off. |
| G9 | Native uncompressed text frames | limit | `gateway/mod.rs:444` | Parsed as JSON alongside binary frames. |
| G10 | Native ping, pong and other non-text, non-binary, non-close frames | dropped | `gateway/mod.rs:448` (`Some(Ok(_)) => Ok(None)`) | Ignored. |
| G11 | Native close frame without a code, and end of stream | limit | `gateway/mod.rs:445-447` (missing code becomes 1005), `:450` (end of stream becomes 1006), `:465` | Both fall to the default arm of `closed()`, which reconnects and keeps the session for an op 6. |
| G12 | Native close codes 1000 and 1001 received from Discord | limit | `gateway/mod.rs:456-466` (no arm for 1000/1001; default `End::Reconnect`); https://docs.discord.food/gateway/using-gateway#initiating-a-disconnect | The session is kept and an op 6 is attempted, although a 1000/1001 close ends the session. |
| G13 | Native decode, inflate or read error | limit | `gateway/mod.rs:440-441` (`?` on inflate and `serde_json::from_slice`), `:444` (`serde_json::from_str`), `:449`, `:349` (`closed()` returns `None` for a non-close error, so the error is returned), `:226-234` | The connection ends with a warning and backs off. `Session` is not reset, so the next connection resumes. |
| G14 | Worker inbox gateway URL `wss://gateway.discord.gg/?encoding=json&v=9` | limit | `cloudflare/src/inbox.rs:41`, overridable by the `DISCORD_GATEWAY_URL` var (`inbox.rs:254`) | No `compress` query parameter, so frames are uncompressed text. Get Gateway is never called. |
| G15 | Worker inbox binary frames | dropped | `cloudflare/src/inbox.rs:466-468` (`message.text()` else `continue`) | Skipped silently. A binary frame's `s` is never seen. |
| G16 | Worker inbox invalid JSON text frame | limit | `cloudflare/src/inbox.rs:469-470` (`"invalid gateway JSON"`), `:426-432` | Ends the gateway task; `connected` is cleared and the tracker marks the session unhealthy. |
| G17 | Worker unread gateway URL | limit | `cloudflare/src/unread.rs:28-31` (hard-coded `wss://gateway.discord.gg/?encoding=json&v=9`) | No compression; not configurable. |
| G18 | Worker unread frame handling before READY | limit | `cloudflare/src/unread.rs:46-47` (any non-message event, including a close, ends with "Discord gateway closed before READY"), `:49-51` (binary frame: "unexpected binary message"), `:52-53` (invalid JSON), `:72` | Any of these fails the `discord_unread` call. The close code is not read. |
| G19 | HELLO `heartbeat_interval` default (native, Worker inbox) | limit | `gateway/mod.rs:286`; `cloudflare/src/inbox.rs:442`, `:476-478` (`41_250` ms when the field is missing) | Falls back to 41.25 s. |
| G20 | HELLO `heartbeat_interval` (Worker unread) | dropped | `cloudflare/src/unread.rs:55-61` (op 10 only triggers IDENTIFY) | No heartbeat timer at all (see Worker unread heartbeats). |
| G21 | HELLO `_trace` | dropped | `gateway/mod.rs:283-287` (reads only `op` and `heartbeat_interval`); `cloudflare/src/inbox.rs:475-478`; `cloudflare/src/unread.rs:55-61`; https://docs.discord.food/gateway/gateway-events#hello-structure | — |
| G22 | Native payload before HELLO | limit | `gateway/mod.rs:278-285` | Any other first op aborts the connection with "gateway sent op N before HELLO", which then backs off (`mod.rs:226-234`). |
| G23 | Native order of IDENTIFY and first heartbeat | limit | `gateway/mod.rs:260-262` (`hello` → `identify_or_resume` → `run`), `:314` (first heartbeat at `interval * jitter`, jitter in [0, 1) at `:512-514`); https://docs.discord.food/gateway/using-gateway#heartbeat-interval | IDENTIFY or RESUME goes out first; the first heartbeat follows after the documented random offset. |
| G24 | Native heartbeat cadence | limit | `gateway/mod.rs:320-327` (fixed deadline, re-armed to `now + interval` after each send) | Independent of incoming traffic, as documented. |
| G25 | Native heartbeat opcode: op 40 QoS Heartbeat only | present-mismatch | `gateway/mod.rs:52`, `:403-409` (`{"seq", "qos": {"active": true, "ver": 31, "reasons": ["foregrounded"]}}`), `QOS_VERSION = 31` at `:39`; https://docs.discord.food/gateway/gateway-events#qos-heartbeat ; README "Identity layer" X7 | Every heartbeat reports a focused window, including those answering a server op 1 (`mod.rs:378`) and those after each op 41 (`:416`). |
| G26 | Native op 41 Update Time Spent Session ID | present-mismatch | `gateway/mod.rs:53`; `:315-316` (interval created per connection, first tick 30 min after the socket opens, `TIME_SPENT_INTERVAL` at `:40`); `:328-330` (only while `session.id` is set); `:370` (right after READY); `:413-417` (each followed by an op 40); payload `{initialization_timestamp, session_id, client_launch_id}` from `transport/browser.rs:193-198`, `:221-223`; https://docs.discord.food/gateway/gateway-events#update-time-spent-session-id ; README "Identity layer" X8 | Sent on every READY and every 30 minutes. After RESUMED it is not sent immediately; the periodic tick resumes 30 minutes after the new socket opens. Sent whether or not anything is focused. |
| G27 | Native zombie connection (no ACK before the next beat) | partial | `gateway/mod.rs:321-323` (returns `End::Reconnect`, no close frame sent); https://docs.discord.food/gateway/using-gateway#heartbeat-interval | The socket is dropped instead of closed with a non-1000/1001 code. The session is kept, so the next connection resumes after backoff. |
| G28 | Native HEARTBEAT_ACK | partial | `gateway/mod.rs:351-352` | Sets `acked`. No round-trip latency is measured or reported. |
| G29 | Native op 1 heartbeat request (receive) | partial | `gateway/mod.rs:378`; `:326` is only in the timer arm; https://docs.discord.food/gateway/using-gateway#heartbeat-requests | Answered at once with an op 40. The interval deadline and the `acked` flag are not changed. |
| G30 | Worker inbox heartbeat timer | partial | `cloudflare/src/inbox.rs:449-452` (`Delay::from(interval)` rebuilt on every loop iteration and raced against the next frame), `:453-460`; https://docs.discord.food/gateway/using-gateway#heartbeat-interval | Each received frame restarts the timer, so a heartbeat goes out only after a full `heartbeat_interval` with no incoming frame. While dispatches keep arriving, no heartbeat is sent and the zombie check never runs. |
| G31 | Worker inbox timer before HELLO | limit | `cloudflare/src/inbox.rs:442` (initial `interval = 41_250` ms), `:453-459` | If no frame arrives within 41.25 s of the socket opening, an op 1 with `d: null` goes out before IDENTIFY. |
| G32 | Worker inbox first-heartbeat jitter | missing | `cloudflare/src/inbox.rs:450` | The first beat waits a full interval. |
| G33 | Worker inbox heartbeat opcode | limit | `cloudflare/src/inbox.rs:458` (`{"op": 1, "d": seq}`) | Plain op 1; no op 40, no op 41. |
| G34 | Worker inbox op 1 heartbeat request (receive) | limit | `cloudflare/src/inbox.rs:487` | Answered with op 1 and the last `s`; `acked` is not changed. |
| G35 | Worker inbox zombie handling | limit | `cloudflare/src/inbox.rs:454-456` (closes with 4000 "heartbeat not acknowledged") | The task then ends; reconnecting waits for the next request or alarm, and is a fresh IDENTIFY. |
| G36 | Worker unread heartbeats | limit | `cloudflare/src/unread.rs:62-64`; https://docs.discord.food/gateway/gateway-events#gateway-payload-structure | Heartbeats only when Discord sends op 1, and echoes that packet's `s`, which the docs give as `null` for non-dispatch ops. The whole snapshot has a 20 s timeout (`unread.rs:12`, `:14-17`). |
| G37 | Native RESUME (op 6) | limit | `gateway/mod.rs:47`, `:290-294` (`{token, session_id, seq}`); https://docs.discord.food/gateway/using-gateway#resuming | Resumes whenever both `session.id` and `session.seq` are set. |
| G38 | Native `seq` tracking | limit | `gateway/mod.rs:362-364` (any payload with a numeric `s`); reset to none on a fresh IDENTIFY (`:295`) | The first heartbeat of a new session carries `seq: null`. |
| G39 | Native RESUMED | partial | `gateway/mod.rs:374-376` → `inbox/hub.rs:71-73` → `tracker.rs:175-180` (marks the store session healthy when `session != 0`); https://docs.discord.food/gateway/gateway-events#resumed | `_trace` is ignored. In-memory `State` from before the drop is kept. Healthy is restored even if a sequence gap was reported during the replay. |
| G40 | Store-side sequence checks | limit | `tracker.rs:127-129` (READY resets `last_seq`), `:131-132` (`seq <= last` is ignored), `:133-136` (`seq > last + 1` marks the session unhealthy and reports "gateway sequence gap"), `:139`; `tracker.rs:184-186` via `gateway/mod.rs:202` (every connection end marks the session unhealthy) | A gap stays unhealthy until the next READY or RESUMED. |
| G41 | Native in-memory `State` sequence checks | missing | `gateway/mod.rs:372` (`live.handle` applies the event) runs before `:373` (`inbox.dispatch`, where `Tracker` filters repeats) | A repeated sequence number is ignored by the store but still applied to the in-memory `State` (for example a second `mention_count` increment). |
| G42 | Native gateway without an inbox store | limit | `inbox/hub.rs:51-59` (returns before `Tracker::dispatch` when no store directory is set) | No store ops, sequence checks or health tracking; only the in-memory `State` is kept. |
| G43 | Native op 7 RECONNECT | limit | `gateway/mod.rs:48`, `:379` → `End::ReconnectNow` → `:207` (reconnects immediately, no backoff); https://docs.discord.food/gateway/gateway-events#reconnect | No close frame is sent before the socket is dropped. The session is kept, so it resumes. |
| G44 | Native op 9 INVALID_SESSION | partial | `gateway/mod.rs:49`, `:380-386` (resets the session unless `d == true`, sleeps `1 + 4 * jitter` s, i.e. 1–5 s, then `End::ReconnectNow`); https://docs.discord.food/gateway/gateway-events#invalid-session | Always opens a new socket; the docs say the existing connection can be reused. `End::ReconnectNow` skips the exponential backoff (`:207`), so repeated op 9s retry every 1–5 s. |
| G45 | Worker inbox RESUME | missing | `cloudflare/src/inbox.rs:436-506` (no `session_id` or `resume_gateway_url` kept; op 6 never sent) | Every reconnect is a fresh IDENTIFY and a new READY baseline. Events between the drop and the new READY are lost; the new READY's state replaces them. |
| G46 | Worker inbox op 7 / op 9 | partial | `cloudflare/src/inbox.rs:500` (both return `Err("Discord asked to reconnect")`); `run_gateway` then marks the tracker disconnected and clears `connected` (`inbox.rs:426-432`) | No immediate reconnect. The next `fetch` (`inbox.rs:193-200`) or the alarm (`RECOVERY = 60 s`, `inbox.rs:46`, `:210-227`) starts a new IDENTIFY. `d` of op 9 is not read. |
| G47 | Worker inbox close by Discord | partial | `cloudflare/src/inbox.rs:461-463` (any close or stream end is "Discord closed the gateway"; the close code is not read) | A 4004 authentication failure is retried on every request and every 60 s alarm within the active window. |
| G48 | Worker inbox idle close | limit | `cloudflare/src/inbox.rs:43` (`ACTIVE_WINDOW_MS = 10 min`), `:331-333`, `:445-448` (closes with 1000 "idle"); https://docs.discord.food/gateway/using-gateway#initiating-a-disconnect | Checked once per loop iteration, so the close waits for the next frame or timer. Code 1000 ends the session. |
| G49 | Worker inbox READY without a usable store | limit | `cloudflare/src/inbox.rs:491-498` (closes with 1000 "account mismatch" whenever the tracker has no store after READY); `:295-305` (`open` refuses an account other than `DISCORD_ACCOUNT_ID`, or fails in `Store::new`) | Any store-open failure closes the socket with the reason "account mismatch"; the error returned is the tracker's `unavailable` text. |
| G50 | Worker unread connection lifetime | limit | `cloudflare/src/unread.rs:35-41` (closes with 1000 "snapshot finished" on drop), `:10-17` | Each `discord_unread` call is one full IDENTIFY plus READY, then a 1000 close that ends the session. |
| G51 | Native reconnect backoff | limit | `gateway/mod.rs:177` (starts at 1 s), `:233-234` (sleeps `backoff * (0.5 + jitter)`, then doubles), `MAX_BACKOFF = 60 s` at `:37`, `:230-232` (reset to 1 s after a connection that lasted more than 60 s) | — |
| G52 | Native close on token change or going offline | limit | `gateway/mod.rs:331-340`, `:419-428` (sends close 1000 with an empty reason, `End::Stopped`), `:214-218` (clears the session and `Live`) | — |
| G53 | Native READY wait | limit | `gateway/mod.rs:41` (`READY_TIMEOUT = 20 s`, used by `unread` at `:140` and `find_users` at `:145`), `:162-164` (5 s for mention resolution); `gateway/live.rs:63-69` | Tools fail with "the Discord gateway didn't become ready in time; try again" after 20 s. Mention resolution proceeds unresolved after 5 s. |
| G54 | Native `ready` flag across reconnects | limit | `gateway/live.rs:53-56` (reset only by `Live::reset`), called only for `Stopped` and `AuthFailed` (`gateway/mod.rs:216`, `:222`); set at `live.rs:84-86` | After an ordinary drop, a fresh IDENTIFY or an op 9, `is_ready()` stays true. Tools read the previous session's `State` until the new READY replaces it (`reduce.rs:300`). |
| G55 | Native `auth_token` refresh | limit | `gateway/mod.rs:396-400`; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 3, AUTH_TOKEN_REFRESH) | Stores the new token through `credentials.refresh`. |
| G56 | Worker inbox `auth_token` | dropped | `cloudflare/src/inbox.rs:488-499` | A refreshed token in READY is not stored; the `DISCORD_TOKEN` secret is used as-is (`inbox.rs:235-239`). |
| G57 | Worker unread `auth_token` | dropped | `cloudflare/src/unread.rs:65-67` | Same. |
| G58 | Gateway send rate limit (120 events per 60 s per connection) | missing | `gateway/live.rs:36` (`mpsc::unbounded_channel`), `gateway/mod.rs:341-344` (each queued command sent as it arrives); https://docs.discord.food/gateway/using-gateway#rate-limiting | No client-side count or queue limit. |
| G59 | Native queued op 8 after its waiter timed out | limit | `gateway/mod.rs:341` (commands are taken only while `live.is_ready()`); `gateway/live.rs:118-124` (the waiter is dropped after 10 s, the queued command is not) | An op 8 that timed out can still be sent later, after the tool has returned an error. |
| G60 | Native queued op 8 on a new connection before its READY | limit | `gateway/mod.rs:341` with the stale `ready` flag (`live.rs:53-56`); `gateway/mod.rs:261-262` (the command arm runs right after IDENTIFY or RESUME is sent) | A member search issued during a reconnect can be sent before the new session's READY or RESUMED. |

### 4.2 Gateway send opcodes and IDENTIFY fields

Source: https://docs.discord.food/gateway/opcodes-and-close-codes#gateway-opcodes and https://docs.discord.food/gateway/gateway-events#send-events. Ops the clients send: native 2, 6, 8, 40, 41 (`gateway/mod.rs:43-54`, `gateway/live.rs:24-25`); Worker inbox 1, 2 (`cloudflare/src/inbox.rs:458`, `:480`, `:487`); Worker unread 1, 2 (`cloudflare/src/unread.rs:57`, `:63`). Every `"op"` literal in the repo is at `gateway/mod.rs:432`, `gateway/live.rs:115`, `cloudflare/src/inbox.rs:458,480,487` and `cloudflare/src/unread.rs:57,63`. Struck-out ops 12, 15, 16 and 23–27 are omitted.

| ID | Item | Status | Evidence | Effect |
|---|---|---|---|---|
| G61 | op 1 Heartbeat, native | missing | `gateway/mod.rs:45` (`op::HEARTBEAT` only matched on receive at `:378`) | Op 40 is sent instead (4.1). |
| G62 | op 1 Heartbeat, Worker inbox and unread | limit | `cloudflare/src/inbox.rs:458`, `:487`; `cloudflare/src/unread.rs:62-64` | See 4.1. |
| G63 | op 2 Identify `token` | limit | `gateway/mod.rs:297`; `cloudflare/src/inbox.rs:480`; `cloudflare/src/unread.rs:57` | — |
| G64 | op 2 Identify `capabilities = 1_734_653`, native | present-mismatch | `gateway/mod.rs:36`, `:298`; README "Identity layer" X6 | Bits listed in 4.8. |
| G65 | op 2 Identify `capabilities = 1734653`, Worker inbox and unread | present-mismatch | `cloudflare/src/inbox.rs:480`; `cloudflare/src/unread.rs:57`; README "Identity layer" X9 | Same value as native. |
| G66 | op 2 Identify `properties`, native | present-mismatch | `gateway/mod.rs:299` → `transport/browser.rs:203-204` (the super-properties object plus `is_fast_connect: true`), `:215-217`; README "Identity layer" X3 | — |
| G67 | op 2 Identify `properties`, Worker | limit | `{"os": "Cloudflare Workers", "browser": "discord-mcp", "device": "discord-mcp"}` at `cloudflare/src/inbox.rs:481`, `cloudflare/src/unread.rs:58` | — |
| G68 | op 2 Identify `presence` | limit | `gateway/mod.rs:301`, `cloudflare/src/inbox.rs:482`, `cloudflare/src/unread.rs:59` (`{"status": "unknown", "since": 0, "activities": [], "afk": false}`); https://docs.discord.food/gateway/gateway-events#identify-structure (footnote 1) | Lets Discord apply the saved status, as the docs advise. |
| G69 | op 2 Identify `compress` | limit | `gateway/mod.rs:302`; `cloudflare/src/inbox.rs:483`; `cloudflare/src/unread.rs:60` (`false`) | See 4.1. |
| G70 | op 2 Identify `client_state.guild_versions = {}`, native | present-mismatch | `gateway/mod.rs:303`; https://docs.discord.food/gateway/gateway-events#client-state-structure ; README "Identity layer" X6 | No cached versions, so every READY carries full guild objects. |
| G71 | op 2 Identify `client_state.guild_versions = {}`, Worker | limit | `cloudflare/src/inbox.rs:483`; `cloudflare/src/unread.rs:60` | Same. |
| G72 | op 2 `client_state.highest_last_message_id` | missing | `gateway/mod.rs:303`, `cloudflare/src/inbox.rs:483`, `cloudflare/src/unread.rs:60`; https://docs.discord.food/gateway/gateway-events#client-state-structure | — |
| G73 | op 2 `client_state.read_state_version` | missing | Same lines | Read states are always sent in full. |
| G74 | op 2 `client_state.user_guild_settings_version` | missing | Same lines | User guild settings are always sent in full. |
| G75 | op 2 `client_state.user_settings_version` | missing | Same lines | — |
| G76 | op 2 `client_state.private_channels_version` | missing | Same lines; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 13) | `lazy_private_channels` is never produced. |
| G77 | op 2 `client_state.api_code_version` | missing | Same lines | — |
| G78 | op 2 `client_state.initial_guild_id` | missing | Same lines; https://docs.discord.food/gateway/gateway-events#initial-guild | INITIAL_GUILD is never produced. |
| G79 | op 2 Identify `large_threshold` | missing | `gateway/mod.rs:296-304`; `cloudflare/src/inbox.rs:480-483`; `cloudflare/src/unread.rs:57-60`; https://docs.discord.food/gateway/gateway-events#identify-structure | The server default applies (250 for users). For users, guilds over it stop sending non-stateful events without a subscription (op 37 row). |
| G80 | op 2 Identify `shard` | missing | `gateway/mod.rs:296-304` | Never needed for users (https://docs.discord.food/gateway/using-gateway#sharding). |
| G81 | op 2 Identify `intents` | missing | `gateway/mod.rs:296-304` | Required only for bots. |
| G82 | op 3 Presence Update | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#update-presence | Presence cannot be changed. |
| G83 | op 4 Voice State Update | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#update-voice-state | No voice join, leave or move. |
| G84 | op 5 Voice Server Ping | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#ping-voice-server | — |
| G85 | op 8 Request Guild Members: sender | partial | `gateway/live.rs:24-25` (`REQUEST_GUILD_MEMBERS = 8`), `:111-121`; https://docs.discord.food/gateway/gateway-events#request-guild-members | Native only, used by `discord_find_user` with `guild_id`. The Worker has no member search. |
| G86 | op 8 `guild_id` | limit | `gateway/live.rs:116` (`[guild_id]`, one element) | One guild per request. |
| G87 | op 8 `query` | limit | `gateway/live.rs:116`; `crates/discord-mcp-server/src/params.rs:136-141` (`query: String`, no length or emptiness check); https://docs.discord.food/gateway/gateway-events#request-guild-members-structure | Prefix match on username or nickname, as documented. |
| G88 | op 8 `limit` | limit | `gateway/live.rs:116` (`10`); https://docs.discord.food/gateway/gateway-events#request-guild-members-structure (0–100; a prefix query returns at most 100) | At most 10 members per search. |
| G89 | op 8 with an empty `query` | limit | `gateway/live.rs:116` (`limit: 10` always); https://docs.discord.food/gateway/gateway-events#request-guild-members-structure (`limit` must be 0 with an empty query; a full list needs MANAGE_ROLES, KICK_MEMBERS or BAN_MEMBERS) | An empty query sends an invalid request; the tool then waits out the 10 s timeout. |
| G90 | op 8 `presences` | limit | `gateway/live.rs:116` (`false`) | No presences are requested. |
| G91 | op 8 `user_ids` | missing | `gateway/live.rs:115-117` | Members cannot be looked up by ID. |
| G92 | op 8 `nonce` | limit | `gateway/live.rs:112` (`format!("{:x}", OsRng.next_u64())`, 1–16 hex characters); https://docs.discord.food/gateway/gateway-events#request-guild-members-structure (max 32 bytes) | Within the limit. |
| G93 | op 8 reply wait | limit | `gateway/live.rs:122-125` (10 s, then "Discord didn't answer the member search in time") | — |
| G94 | `discord_find_user` result assembly | limit | `gateway/mod.rs:144-155` (known users first, then members not already listed); `reduce.rs:551-566` (known users matched by case-insensitive substring of username or global name, `nick: None`); `crates/discord-mcp-server/src/tools.rs:393` (`truncate(25)`) | Known users match anywhere in the name while gateway members match only by prefix. At most 25 results. |
| G95 | op 13 Call Connect | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-call-connect | Bit 12 AUTO_CALL_CONNECT makes it unnecessary; CALL_CREATE is still dropped (4.5). |
| G96 | op 14 Guild Subscriptions (deprecated) | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/opcodes-and-close-codes#gateway-opcodes | No guild subscription. |
| G97 | op 17 Lobby Voice States | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#update-lobby-voice-states | — |
| G98 | op 18 Stream Create | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#create-stream | No Go Live. |
| G99 | op 19 Stream Delete | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#delete-stream | — |
| G100 | op 20 Stream Watch | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#watch-stream | — |
| G101 | op 21 Stream Ping | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#ping-stream-server | — |
| G102 | op 22 Stream Set Paused | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#set-stream-paused | — |
| G103 | op 28 Request Forum Unreads | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/opcodes-and-close-codes#gateway-opcodes | Per-thread unread counts in forum and media channels are not requested. |
| G104 | op 29 Remote Command | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#remote-command-(send) | — |
| G105 | op 30 Request Deleted Entity IDs | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#get-deleted-entity-ids-not-matching-hash | Not needed while `guild_versions` is empty. |
| G106 | op 31 Request Soundboard Sounds | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-soundboard-sounds | — |
| G107 | op 32 Speed Test Create (deprecated) | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#create-speed-test | — |
| G108 | op 33 Speed Test Delete (deprecated) | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#delete-speed-test | — |
| G109 | op 34 Request Last Messages | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-last-messages | LAST_MESSAGES is never produced. |
| G110 | op 35 Search Recent Members | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#search-recent-members | — |
| G111 | op 36 Request Channel Statuses (deprecated) | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-channel-statuses | — |
| G112 | op 37 Guild Subscriptions Bulk | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#identify-structure (`large_threshold`); https://docs.discord.food/gateway/gateway-events#passive-update-v2 | No guild is ever subscribed. In guilds over `large_threshold` the docs say non-stateful events stop; the reducer's comment at `reduce.rs:403-404` states that new messages then arrive only as PASSIVE_UPDATE_V2 `last_message_id`. Message bodies, edits, deletes, reactions and mention counting are then missing for those guilds until the next READY. |
| G113 | op 38 Guild Channels Resync | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#resync-guild-channels | CHANNEL_SYNC is never produced. |
| G114 | op 39 Request Channel Member Count | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-channel-member-count | — |
| G115 | op 42 Lobby Voice Server Ping | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#ping-lobby-voice-server | — |
| G116 | op 43 Request Channel Info | missing | not in the sent-op list (4.2 note); https://docs.discord.food/gateway/gateway-events#request-channel-info | Voice channel statuses and extra fields are not requested. |

### 4.3 Gateway receive opcodes and close codes

Source: https://docs.discord.food/gateway/opcodes-and-close-codes#gateway-close-event-codes. Native close handling is `closed()` at `gateway/mod.rs:456-467`. The Worker inbox does not read any close code (`cloudflare/src/inbox.rs:461-463`); Worker unread does not either (`cloudflare/src/unread.rs:46-47`). Op 1, 7, 9, 10 and 11 are in 4.1.

| ID | Item | Status | Evidence | Effect |
|---|---|---|---|---|
| G117 | op 0 Dispatch with an unknown `t` | dropped | `reduce.rs:484`; `gateway/live.rs:83`; `cloudflare/src/inbox.rs:337` | Sequence still recorded (scope note). |
| G118 | op 0 Dispatch without `t` | limit | `gateway/mod.rs:367`; `cloudflare/src/inbox.rs:489` (`unwrap_or_default()` gives `""`) | Treated as an unknown event. |
| G119 | Other receive opcodes | dropped | `gateway/mod.rs:387` (`_ => {}`); `cloudflare/src/inbox.rs:501`; `cloudflare/src/unread.rs:69` | — |
| G120 | Close 4000 Unknown error | limit | `gateway/mod.rs:465` (default arm: reconnect, keep the session) | Reconnects with backoff and resumes. |
| G121 | Close 4001 Unknown opcode | partial | `gateway/mod.rs:465` | Treated as transient: reconnect and resume with backoff. |
| G122 | Close 4002 Decode error | partial | `gateway/mod.rs:465` | Same. |
| G123 | Close 4003 Not authenticated | limit | `gateway/mod.rs:57`, `:460-463` (clears the session, reconnects) | Fresh IDENTIFY after backoff. |
| G124 | Close 4004 Authentication failed, native | limit | `gateway/mod.rs:58`, `:459`, `:219-225` (warns, clears the session and `Live`, rejects the token) | Waits for a new token. |
| G125 | Close 4004 Authentication failed, Worker inbox | missing | `cloudflare/src/inbox.rs:461-463` | Retried like any close (4.1). |
| G126 | Close 4005 Already authenticated | partial | `gateway/mod.rs:465` | Reconnects and keeps the session. |
| G127 | Close 4007 Invalid `seq` | limit | `gateway/mod.rs:59`, `:460-463` | Fresh IDENTIFY. |
| G128 | Close 4008 Rate limited | partial | `gateway/mod.rs:465` | Normal backoff and resume; no separate throttle. |
| G129 | Close 4009 Session timed out | limit | `gateway/mod.rs:60`, `:460-463` | Fresh IDENTIFY. |
| G130 | Close 4010 Invalid shard | partial | `gateway/mod.rs:465` | Retried forever with backoff. |
| G131 | Close 4011 Sharding required | partial | `gateway/mod.rs:465` | Same. |
| G132 | Close 4012 Invalid API version | partial | `gateway/mod.rs:465` | Same. |
| G133 | Close 4013 Invalid intent(s) | partial | `gateway/mod.rs:465` | Same. |
| G134 | Close 4014 Disallowed intent(s) | partial | `gateway/mod.rs:465` | Same. |
| G135 | Close 4015 Too many sessions | limit | `gateway/mod.rs:61`, `:464`, `:208-213` (warns, sets backoff to `MAX_BACKOFF` = 60 s) | Session kept; retried with 30–90 s sleeps (`:233`). |
| G136 | Close 4016 Connection request canceled | partial | `gateway/mod.rs:465` | Retried. |

### 4.4 Handled dispatch events: fields read and fields ignored

"Read" lists every key the reducer touches. MESSAGE_CREATE and MESSAGE_UPDATE also store the whole payload as the message body (`reduce.rs:912-918`, `:446-450`, `store.rs:734`, `:889-928`); fields that are only stored, not interpreted, count as ignored here.

| ID | Item | Status | Evidence | Effect |
|---|---|---|---|---|
| G137 | READY | partial | `reduce.rs:299-312`, `:671-723`; `gateway/mod.rs:368-371`, `:392-401`; `gateway/live.rs:84-86` | Replaces the whole `State`, emits `Op::Baseline`, an `Op::Scope` for every channel except categories (`reduce.rs:571-573`), and an `Op::ReadState` for every type-0 read state. Field detail in 4.6. |
| G138 | MESSAGE_CREATE: read | partial | `reduce.rs:870-927`, `:754-781`: `channel_id`, `id`, `author.id`, `author.username`, `author.global_name` (via `add_user`, `:783-791`), `guild_id`, `mentions[].id`, `mention_everyone`, `mention_roles[]`, `type` (`RECIPIENT_REMOVE = 2`, `:20`, `:770`), `nonce` (own messages only, `:917`); `message_reference.message_id` (`store.rs:742`) | — |
| G139 | MESSAGE_CREATE: ignored | dropped | `reduce.rs:870-927`; https://docs.discord.food/gateway/gateway-events#message-object-extra-fields | `channel_type`, `member`, `mentions[].member`, `metadata`, `moderation_metadata`, `flags` (incl. SUPPRESS_NOTIFICATIONS), `author.bot`, `webhook_id`, `thread`, `position` are not interpreted. A mention counts even when the message suppresses notifications. |
| G140 | MESSAGE_CREATE in a DM or group DM | limit | `reduce.rs:764-770` | Every message from someone else counts as a mention unless the DM is muted; a direct mention counts even when muted. Only type 2 (RECIPIENT_REMOVE) is excluded. |
| G141 | MESSAGE_CREATE from a blocked user | limit | `reduce.rs:755-760` | Never counts as a mention; the message is still stored and advances `last_message_id`. |
| G142 | MESSAGE_CREATE without `guild_id` in a guild channel (ephemeral) | partial | `reduce.rs:764-770`; https://docs.discord.food/gateway/gateway-events#message-object-extra-fields (footnote 1: ephemeral messages omit `guild_id`, `member`, `mentions`) | Takes the DM branch: it counts as a mention unless the channel is muted, and in an unknown channel it creates a DM-type entry (`:887`). |
| G143 | MESSAGE_CREATE in an unknown channel | limit | `reduce.rs:874-890` (new `ChannelInfo`: `name` = raw channel ID for guild channels or `@author` for DMs, `parent_id: None`, `kind` = 1 if `guild_id` is null else 0, no overwrites), `:909-911` (emits an `Op::Scope`); https://docs.discord.food/gateway/gateway-events#gateway-guild-structure (footnote 3) | User accounts are synced only threads they joined, so a message in an unjoined thread becomes a type-0 "channel" with no parent. Its access uses guild base permissions without the parent's overwrites (`reduce.rs:644-655`). |
| G144 | MESSAGE_CREATE own message | limit | `reduce.rs:893`, `:896-901` (acks the channel, zeroes mentions), `:919-925` | — |
| G145 | MESSAGE_UPDATE: read | partial | `reduce.rs:446-450` (`channel_id`, `id`, whole payload as `fields`); `store.rs:889-928` (shallow `extend` into the cached body at `:907-909`; stored as `partial = 1` when not cached, `:912`; skipped when the row is deleted, `:901`) | Top-level keys replace cached ones; a nested object such as `embeds` is replaced whole. An update for an uncached message becomes a partial row. |
| G146 | MESSAGE_UPDATE: mentions | dropped | `reduce.rs:446-450` (no `counts_as_mention`); `store.rs:889-928` (the `mention` table is not touched) | An edit that adds a mention does not count; one that removes it leaves the mention row and `mention_count`. |
| G147 | MESSAGE_UPDATE `tts` | limit | https://docs.discord.food/gateway/gateway-events#message-update (always `false` in updates); `store.rs:907-909` | The merge overwrites a cached `tts: true` with `false`. |
| G148 | MESSAGE_DELETE: read | partial | `reduce.rs:451-454` (`channel_id`, `id`); `store.rs:761-777` (body becomes `'{}'`, `deleted = 1`, even for a message never stored; the mention row is removed) | `guild_id` ignored. |
| G149 | MESSAGE_DELETE: read state | partial | `reduce.rs:451-454` | In-memory `read_states.mention_count` and `channels.last_message_id` are not adjusted, so a deleted unread mention still counts in native `discord_unread` (`reduce.rs:495-523`). |
| G150 | MESSAGE_DELETE_BULK | partial | `reduce.rs:455-458` (`channel_id`, `ids[]`); `store.rs:761-777` | `guild_id` ignored. Same read-state limit as MESSAGE_DELETE. |
| G151 | MESSAGE_REACTION_ADD / _REMOVE: read | partial | `reduce.rs:87-98` (`emoji`, `user_id` compared to own ID for `me`, `burst == true`), `:463-466` (`channel_id`, `message_id`), `:101-147` (updates `count`, `count_details.normal`/`burst`, `me`/`me_burst`; removes the entry at count 0) | — |
| G152 | MESSAGE_REACTION_ADD / _REMOVE `type` | partial | `reduce.rs:90` reads `burst`; the docs list `type`, not `burst` (https://docs.discord.food/gateway/gateway-events#message-reaction-add-structure, #message-reaction-remove-structure) | If a payload carries only `type`, a super reaction is counted as normal: wrong `count_details`, and `me` set instead of `me_burst`. |
| G153 | MESSAGE_REACTION_ADD: ignored | dropped | `reduce.rs:87-98`, `:125-126` (new entries get no `burst_colors`) | `message_author_id`, `guild_id`, `member`, `burst_colors` are not read. |
| G154 | Reaction on an uncached or deleted message | limit | `store.rs:939-949` (only rows with `deleted = 0` and a body) | Dropped; nothing is backfilled. |
| G155 | MESSAGE_REACTION_REMOVE_EMOJI / _REMOVE_ALL | partial | `reduce.rs:94-95`, `:117-118`; emoji matched by `id`, or by `name` when neither has an id (`:102-106`) | `guild_id` ignored. |
| G156 | MESSAGE_ACK: read | partial | `reduce.rs:470-483` (`channel_id`, `message_id`, `mention_count` when numeric); https://docs.discord.food/gateway/gateway-events#message-ack-structure | A missing or null `mention_count` keeps the earlier value, as documented. `last_acked_id` is overwritten, not maxed (`:473`), so an older ack moves it back. An ack for an unknown channel creates a read state (`:472`). |
| G157 | MESSAGE_ACK: ignored | dropped | `reduce.rs:470-483`; https://docs.discord.food/gateway/gateway-events#message-ack-structure | `ack_type`, `manual`, `flags`, `last_viewed`, `version` are not read. An ack with a non-zero `ack_type` is applied as a channel read state. |
| G158 | CHANNEL_CREATE / CHANNEL_UPDATE: read | partial | `reduce.rs:352-358`, `:826-854`: `id`, `guild_id`, `name`, `last_message_id` (max with the previous value, `:837-839`), `permission_overwrites[]` `id`/`type`/`allow`/`deny` (`perms.rs:32-43`; previous ones kept when the key is absent, `:840-844`), `parent_id`, `type`, `recipient_ids[]`, `recipients[].id` (`:856-868`) | Re-emits an `Op::Scope` for the channel and its direct children (`:355-357`). |
| G159 | CHANNEL_CREATE for a DM or group DM | partial | `reduce.rs:352-353`, `:856-868` (`recipients[]` user objects are not passed to `add_user`) | A DM with someone not seen before is named by raw user ID instead of `@username`. |
| G160 | CHANNEL_CREATE / CHANNEL_UPDATE: ignored | dropped | `reduce.rs:826-854`; https://docs.discord.food/gateway/gateway-events#channel-create | `origin_channel_id`, `topic`, `nsfw`, `position`, `rate_limit_per_user`, `flags`, `owner_id`, `icon`, `last_pin_timestamp`, `available_tags`, `default_*`, `bitrate`, `user_limit`, `rtc_region`, `video_quality_mode`, `status` are not read. |
| G161 | CHANNEL_DELETE / THREAD_DELETE | partial | `reduce.rs:366-383` (`id`; also removes child threads, `:369-373`; removes channel and read state, `:374-377`); `Op::ScopeGone` purges the store (`store.rs:676-683`) | Non-thread children of a deleted category keep a `parent_id` that points at nothing. |
| G162 | THREAD_CREATE / THREAD_UPDATE | partial | `reduce.rs:352-358` (same fields as CHANNEL_CREATE); https://docs.discord.food/gateway/gateway-events#thread-create | `newly_created`, `member` (incl. `muted`, `mute_config`), `thread_metadata` (archived, locked), `member_count`, `message_count`, `applied_tags` are not read. Archived threads stay listed. |
| G163 | THREAD_CREATE in a forum or media channel | partial | `reduce.rs:352-358`, `:826-853` (only the thread's own entry is written); https://docs.discord.food/gateway/gateway-events#channel-update | The parent's `last_message_id`, which the docs say tracks the last thread created, is not advanced. |
| G164 | THREAD_LIST_SYNC | partial | `reduce.rs:359-365` (`threads[]`, `guild_id`); https://docs.discord.food/gateway/gateway-events#thread-list-sync-structure | `channel_ids[]` is ignored, so threads absent from the sync are not removed. `members[]` is ignored. |
| G165 | GUILD_CREATE: read | partial | `reduce.rs:313-316`, `:793-813`: `id`, `properties.name` or `name`, `properties.owner_id` or `owner_id`, `roles[]` `id`/`name`/`permissions`, `channels[]`, `threads[]` | — |
| G166 | GUILD_CREATE: own member | missing | `reduce.rs:793-813` (`members[]` not read); https://docs.discord.food/gateway/gateway-events#gateway-guild-structure (footnote 1) | For a guild joined mid-session, or unavailable at READY, `my_roles` stays empty until a GUILD_MEMBER_UPDATE. Access then uses @everyone only (`reduce.rs:636`), so role-granted channels look inaccessible, and role mentions don't count (`:775-779`). |
| G167 | GUILD_CREATE: ignored | dropped | `reduce.rs:793-813`; https://docs.discord.food/gateway/gateway-events#gateway-guild-structure | `joined_at`, `large`, `unavailable`, `geo_restricted`, `member_count`, `presences`, `voice_states`, `activity_instances`, `stage_instances`, `guild_scheduled_events`, `data_mode`, `partial_updates`, `channel_updates`, `unable_to_sync_deletes`, `stickers`, `emojis`, `premium_subscription_count`, and every `properties` key other than `name` and `owner_id`. (`soundboard_sounds` is omitted under bit 10.) |
| G168 | GUILD_UPDATE | partial | `reduce.rs:317-330` (`id`, `name`, `owner_id`, `roles[]`) | Other guild fields are ignored. Roles missing from a `roles` array are not deleted (`set_roles` only inserts, `:815-824`). |
| G169 | GUILD_DELETE `unavailable: true` | partial | `reduce.rs:386-390` → `Op::ScopeUncertain` → `store.rs:684-689` (session 0 for the guild's scopes) | In-memory channels, roles and settings are kept. `geo_restricted` ignored. |
| G170 | GUILD_DELETE (left or removed) | partial | `reduce.rs:391-401` (removes channels incl. threads, `guilds`, `my_roles`; `Op::ScopeGone` per channel) | `guild_names`, `settings`, `role_names` and `read_states` for the guild are kept. |
| G171 | GUILD_ROLE_CREATE / _UPDATE | partial | `reduce.rs:331-341` (`guild_id`, `role.id`, `role.name`, `role.permissions`) | `color`, `position`, `hoist`, `mentionable`, `flags`, `tags` ignored. |
| G172 | GUILD_ROLE_DELETE | partial | `reduce.rs:342-351` (`guild_id`, `role_id`) | `role_names` keeps the deleted role, so `<@&id>` still resolves to the old name (`reduce.rs:940-941`). |
| G173 | GUILD_MEMBER_UPDATE | partial | `reduce.rs:426-434` (`user.id` must be own; `guild_id`, `roles[]`); https://docs.discord.food/gateway/gateway-events#guild-member-update-structure | `communication_disabled_until` (timeout), `pending`, `flags`, `nick` and the rest are ignored; a timed-out account still reports `send = true`. Other members' updates are dropped (`:427-429`). |
| G174 | GUILD_MEMBERS_CHUNK | partial | `gateway/live.rs:74-82` (routed by `nonce` to a waiter, never applied to `State`), `:126-134` (`members[].user.id`, `.username`, `.global_name`, `members[].nick`); https://docs.discord.food/gateway/gateway-events#guild-members-chunk-structure | `chunk_index`/`chunk_count` are ignored, so the first chunk resolves the request. `guild_id`, `not_found`, `presences` are ignored. A chunk with no matching waiter is dropped. Found members are not added to `State.users`. The Worker has no handler (falls to `reduce.rs:484`). |
| G175 | PASSIVE_UPDATE_V2 | partial | `reduce.rs:405-419` (`updated_channels[].id`, `.last_message_id`; known channels only, `:409`) → `Op::Activity` → `store.rs:704-713`; https://docs.discord.food/gateway/gateway-events#passive-update-v2-structure | `guild_id`, `updated_channels[].last_pin_timestamp`, `updated_voice_states`, `removed_voice_states`, `updated_members` ignored. Mentions in passive guilds are not counted. |
| G176 | USER_GUILD_SETTINGS_UPDATE | partial | `reduce.rs:420-425`, `:226-255` (`guild_id`, `null` → `""` for DMs via `json.rs:18-20`; `muted`; `mute_config.end_time`; `channel_overrides[].channel_id/muted/mute_config.end_time`; `suppress_everyone`; `suppress_roles`) | `message_notifications`, `channel_overrides[].message_notifications`, `mobile_push`, `hide_muted_channels`, `mute_scheduled_events`, `notify_highlights`, `flags`, `channel_overrides[].collapsed`, `version` ignored. "Only @mentions" and "Nothing" levels do not hide channels from unread. |
| G177 | Thread mutes | dropped | `reduce.rs:727-749` (mutes come only from `settings`); `reduce.rs:810-811` (thread `member` not read); https://docs.discord.food/resources/channel#thread-member-structure | A muted thread is still reported unread and still counts as unmuted in scopes. |
| G178 | RELATIONSHIP_ADD | partial | `reduce.rs:435-440` (`type == 2` adds `id` to `blocked`); https://docs.discord.food/gateway/gateway-events#relationship-update | `user` is not passed to `add_user`, so new friends are not found by `discord_find_user` until the next READY. A type change arrives as RELATIONSHIP_ADD, and a change from blocked to another type does not unblock. `nickname`, `since`, `should_notify`, `user_ignored` ignored. |
| G179 | RELATIONSHIP_REMOVE | partial | `reduce.rs:441-444` (`id`) | `type` ignored; any removal clears a block. |

### 4.5 Dispatch events not handled

Each row: no arm in `State::apply` (`reduce.rs:298-485`, default `reduce.rs:484`); the Worker inbox uses the same reducer (`cloudflare/src/inbox.rs:337`); Worker unread reads only READY (`cloudflare/src/unread.rs:65-67`). Anchors are on https://docs.discord.food/gateway/gateway-events. The event list is the docs' dispatch-event table plus the Initial Guild, Lobby Member Connect and Lobby Member Disconnect headings.

| ID | Item | Status | Evidence | Effect |
|---|---|---|---|---|
| G180 | INITIAL_GUILD | missing | `reduce.rs:484`; #initial-guild | Never produced, because `initial_guild_id` is not sent (4.2). |
| G181 | READY_SUPPLEMENTAL | missing | `reduce.rs:484`; #ready-supplemental | Arrives because bit 5 is set; fields in 4.7. |
| G182 | RATE_LIMITED | missing | `reduce.rs:484`; #rate-limited | A rate-limited op 8 (1 per guild per session per 30 s, https://docs.discord.food/gateway/using-gateway#sub-rate-limits) is reported as "didn't answer the member search in time" after 10 s (`gateway/live.rs:122-125`). |
| G183 | REMOTE_COMMAND | missing | `reduce.rs:484`; #remote-command-(receive) | — |
| G184 | ACTIVITY_INVITE_CREATE | missing | `reduce.rs:484`; #activity-invite-create | — |
| G185 | AUTH_SESSION_CHANGE | missing | `reduce.rs:484`; #auth-session-change | — |
| G186 | AUTHENTICATOR_CREATE | missing | `reduce.rs:484`; #authenticator-create | — |
| G187 | AUTHENTICATOR_UPDATE | missing | `reduce.rs:484`; #authenticator-update | — |
| G188 | AUTHENTICATOR_DELETE | missing | `reduce.rs:484`; #authenticator-delete | — |
| G189 | APPLICATION_COMMAND_PERMISSIONS_UPDATE | missing | `reduce.rs:484`; #application-command-permissions-update | — |
| G190 | AUTO_MODERATION_RULE_CREATE | missing | `reduce.rs:484`; #auto-moderation-rule-create | — |
| G191 | AUTO_MODERATION_RULE_UPDATE | missing | `reduce.rs:484`; #auto-moderation-rule-update | — |
| G192 | AUTO_MODERATION_RULE_DELETE | missing | `reduce.rs:484`; #auto-moderation-rule-delete | — |
| G193 | AUTO_MODERATION_ACTION_EXECUTION | missing | `reduce.rs:484`; #auto-moderation-action-execution | — |
| G194 | AUTO_MODERATION_MENTION_RAID_DETECTION | missing | `reduce.rs:484`; #auto-moderation-mention-raid-detection | — |
| G195 | BILLING_POPUP_BRIDGE_CALLBACK | missing | `reduce.rs:484`; #billing-popup-bridge-callback | — |
| G196 | CALL_CREATE | missing | `reduce.rs:484`; #call-create | Bit 12 AUTO_CALL_CONNECT delivers it for existing calls; ringing DM calls are not visible. |
| G197 | CALL_UPDATE | missing | `reduce.rs:484`; #call-update | — |
| G198 | CALL_DELETE | missing | `reduce.rs:484`; #call-delete | — |
| G199 | CHANNEL_SYNC | missing | `reduce.rs:484`; #channel-sync | Never requested (op 38). |
| G200 | CHANNEL_UPDATE_PARTIAL | missing | `reduce.rs:484`; #channel-update-partial | OAuth2 contexts only. |
| G201 | CHANNEL_INFO | missing | `reduce.rs:484`; #channel-info | — |
| G202 | CHANNEL_STATUSES | missing | `reduce.rs:484`; #channel-statuses | — |
| G203 | CHANNEL_MEMBER_COUNT_UPDATE | missing | `reduce.rs:484`; #channel-member-count-update | — |
| G204 | CHANNEL_UNREAD_UPDATE | missing | `reduce.rs:484`; #channel-unread-update | Replaced by PASSIVE_UPDATE_V2 under bit 14, except for directory channels, which still send it and are dropped. |
| G205 | CHANNEL_PINS_UPDATE | missing | `reduce.rs:484`; #channel-pins-update | `last_pin_timestamp` is not tracked. A MESSAGE_UPDATE `pinned` change is merged into a cached body (`store.rs:907-909`). |
| G206 | CHANNEL_PINS_ACK | missing | `reduce.rs:484`; #channel-pins-ack | — |
| G207 | CHANNEL_RECIPIENT_ADD | missing | `reduce.rs:484`; #channel-recipient-add | The name of an unnamed group DM (`dm_name`, `reduce.rs:856-868`) goes stale. |
| G208 | CHANNEL_RECIPIENT_REMOVE | missing | `reduce.rs:484`; #channel-recipient-remove | Same. Leaving a group DM yourself also arrives as CHANNEL_DELETE (handled). |
| G209 | CONSOLE_COMMAND_UPDATE | missing | `reduce.rs:484`; #console-command-update | — |
| G210 | CONVERSATION_SUMMARY_UPDATE | missing | `reduce.rs:484`; #conversation-summary-update | — |
| G211 | CREATOR_MONETIZATION_RESTRICTIONS_UPDATE | missing | `reduce.rs:484`; #creator-monetization-restrictions-update | — |
| G212 | DELETED_ENTITY_IDS | missing | `reduce.rs:484`; #deleted-entity-ids | — |
| G213 | DM_SETTINGS_UPSELL_SHOW | missing | `reduce.rs:484`; #dm-settings-upsell-show | — |
| G214 | THREAD_MEMBER_UPDATE | missing | `reduce.rs:484`; #thread-member-update | Own joined-thread state and per-thread mute (`flags`, `muted`, `mute_config`) are not tracked. |
| G215 | THREAD_MEMBERS_UPDATE | missing | `reduce.rs:484`; #thread-members-update | Being removed from a private thread (`removed_member_ids`) does not remove its scope. |
| G216 | EMBEDDED_ACTIVITY_UPDATE_V2 | missing | `reduce.rs:484`; #embedded-activity-update-v2 | — |
| G217 | ENTITLEMENT_CREATE | missing | `reduce.rs:484`; #entitlement-create | — |
| G218 | ENTITLEMENT_UPDATE | missing | `reduce.rs:484`; #entitlement-update | — |
| G219 | ENTITLEMENT_DELETE | missing | `reduce.rs:484`; #entitlement-delete | — |
| G220 | EXPERIMENT_SESSION_OVERRIDE_CREATE | missing | `reduce.rs:484`; #experiment-session-override-create | — |
| G221 | EXPERIMENT_SESSION_OVERRIDE_DELETE | missing | `reduce.rs:484`; #experiment-session-override-delete | — |
| G222 | FRIEND_SUGGESTION_CREATE | missing | `reduce.rs:484`; #friend-suggestion-create | — |
| G223 | FRIEND_SUGGESTION_DELETE | missing | `reduce.rs:484`; #friend-suggestion-delete | — |
| G224 | GAME_SERVER_CREATE | missing | `reduce.rs:484`; #game-server-create | — |
| G225 | GAME_SERVER_UPDATE | missing | `reduce.rs:484`; #game-server-update | — |
| G226 | GAME_SERVER_DELETE | missing | `reduce.rs:484`; #game-server-delete | — |
| G227 | GIFT_CODE_CREATE | missing | `reduce.rs:484`; #gift-code-create | — |
| G228 | GIFT_CODE_UPDATE | missing | `reduce.rs:484`; #gift-code-update | — |
| G229 | GUILD_APPLICATION_COMMAND_INDEX_UPDATE | missing | `reduce.rs:484`; #guild-application-command-index-update | — |
| G230 | GUILD_APPLIED_BOOSTS_UPDATE | missing | `reduce.rs:484`; #guild-applied-boosts-update | — |
| G231 | GUILD_AUDIT_LOG_ENTRY_CREATE | missing | `reduce.rs:484`; #guild-audit-log-entry-create | — |
| G232 | GUILD_BAN_ADD | missing | `reduce.rs:484`; #guild-ban-add | — |
| G233 | GUILD_BAN_REMOVE | missing | `reduce.rs:484`; #guild-ban-remove | — |
| G234 | GUILD_BULK_BAN_UPDATE | missing | `reduce.rs:484`; #guild-bulk-ban-update | — |
| G235 | GUILD_DIRECTORY_ENTRY_CREATE | missing | `reduce.rs:484`; #guild-directory-entry-create | Directory channels' `last_message_id` advances only through this event (#channel-update), so their unread state goes stale. |
| G236 | GUILD_DIRECTORY_ENTRY_UPDATE | missing | `reduce.rs:484`; #guild-directory-entry-update | — |
| G237 | GUILD_DIRECTORY_ENTRY_DELETE | missing | `reduce.rs:484`; #guild-directory-entry-delete | — |
| G238 | GUILD_EMOJIS_UPDATE | missing | `reduce.rs:484`; #guild-emojis-update | Custom emoji names are not tracked. |
| G239 | GUILD_STICKERS_UPDATE | missing | `reduce.rs:484`; #guild-stickers-update | — |
| G240 | GUILD_FEATURE_ACK | missing | `reduce.rs:484`; #guild-feature-ack | Non-channel read states are not tracked (also filtered at READY, `reduce.rs:709`). |
| G241 | GUILD_JOIN_REQUEST_CREATE | missing | `reduce.rs:484`; #guild-join-request-create | — |
| G242 | GUILD_JOIN_REQUEST_UPDATE | missing | `reduce.rs:484`; #guild-join-request-update | — |
| G243 | GUILD_JOIN_REQUEST_DELETE | missing | `reduce.rs:484`; #guild-join-request-delete | — |
| G244 | GUILD_MEMBER_ADD | missing | `reduce.rs:484`; #guild-member-add | — |
| G245 | GUILD_MEMBER_REMOVE | missing | `reduce.rs:484`; #guild-member-remove | Removal of the account itself arrives as GUILD_DELETE (handled). |
| G246 | GUILD_OFFICIAL_GAME_APPLICATIONS_UPDATE | missing | `reduce.rs:484`; #guild-official-game-applications-update | — |
| G247 | GUILD_POWERUP_ENTITLEMENTS_CREATE | missing | `reduce.rs:484`; #guild-powerup-entitlements-create | — |
| G248 | GUILD_POWERUP_ENTITLEMENTS_DELETE | missing | `reduce.rs:484`; #guild-powerup-entitlements-delete | — |
| G249 | GUILD_SCHEDULED_EVENT_CREATE | missing | `reduce.rs:484`; #guild-scheduled-event-create | — |
| G250 | GUILD_SCHEDULED_EVENT_UPDATE | missing | `reduce.rs:484`; #guild-scheduled-event-update | — |
| G251 | GUILD_SCHEDULED_EVENT_DELETE | missing | `reduce.rs:484`; #guild-scheduled-event-delete | — |
| G252 | GUILD_SCHEDULED_EVENT_EXCEPTION_CREATE | missing | `reduce.rs:484`; #guild-scheduled-event-exception-create | — |
| G253 | GUILD_SCHEDULED_EVENT_EXCEPTION_UPDATE | missing | `reduce.rs:484`; #guild-scheduled-event-exception-update | — |
| G254 | GUILD_SCHEDULED_EVENT_EXCEPTION_DELETE | missing | `reduce.rs:484`; #guild-scheduled-event-exception-delete | — |
| G255 | GUILD_SCHEDULED_EVENT_EXCEPTIONS_DELETE | missing | `reduce.rs:484`; #guild-scheduled-event-exceptions-delete | — |
| G256 | GUILD_SCHEDULED_EVENT_USER_ADD | missing | `reduce.rs:484`; #guild-scheduled-event-user-add | — |
| G257 | GUILD_SCHEDULED_EVENT_USER_REMOVE | missing | `reduce.rs:484`; #guild-scheduled-event-user-remove | — |
| G258 | GUILD_SOUNDBOARD_SOUND_CREATE | missing | `reduce.rs:484`; #guild-soundboard-sound-create | — |
| G259 | GUILD_SOUNDBOARD_SOUND_UPDATE | missing | `reduce.rs:484`; #guild-soundboard-sound-update | — |
| G260 | GUILD_SOUNDBOARD_SOUND_DELETE | missing | `reduce.rs:484`; #guild-soundboard-sound-delete | — |
| G261 | GUILD_SOUNDBOARD_SOUNDS_UPDATE | missing | `reduce.rs:484`; #guild-soundboard-sounds-update | — |
| G262 | SOUNDBOARD_SOUNDS | missing | `reduce.rs:484`; #soundboard-sounds | — |
| G263 | GUILD_INTEGRATIONS_UPDATE | missing | `reduce.rs:484`; #guild-integrations-update | — |
| G264 | INTEGRATION_CREATE | missing | `reduce.rs:484`; #integration-create | — |
| G265 | INTEGRATION_UPDATE | missing | `reduce.rs:484`; #integration-update | — |
| G266 | INTEGRATION_DELETE | missing | `reduce.rs:484`; #integration-delete | — |
| G267 | INTERACTION_CREATE | missing | `reduce.rs:484`; #interaction-create | — |
| G268 | INTERACTION_FAILURE | missing | `reduce.rs:484`; #interaction-failure | — |
| G269 | INTERACTION_SUCCESS | missing | `reduce.rs:484`; #interaction-success | — |
| G270 | APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE | missing | `reduce.rs:484`; #application-command-autocomplete-response | — |
| G271 | INTERACTION_MODAL_CREATE | missing | `reduce.rs:484`; #interaction-modal-create | — |
| G272 | INTERACTION_IFRAME_MODAL_CREATE | missing | `reduce.rs:484`; #interaction-iframe-modal-create | — |
| G273 | SOCIAL_LAYER_SKU_PURCHASE_ELIGIBILITY_RESPONSE | missing | `reduce.rs:484`; #social-layer-sku-purchase-eligibility-response | — |
| G274 | INVITE_CREATE | missing | `reduce.rs:484`; #invite-create | — |
| G275 | INVITE_DELETE | missing | `reduce.rs:484`; #invite-delete | — |
| G276 | MESSAGE_POLL_VOTE_ADD | missing | `reduce.rs:484`; #message-poll-vote-add | Cached `poll.results` is not updated. |
| G277 | MESSAGE_POLL_VOTE_REMOVE | missing | `reduce.rs:484`; #message-poll-vote-remove | Same. |
| G278 | MESSAGE_REACTION_ADD_MANY | missing | `reduce.rs:484`; #message-reaction-add-many | Bit 13 makes Discord debounce reactions into this event (`reactions[].users[]`, `reactions[].emoji`); they are dropped and cached `reactions` counts fall behind (`reduce.rs:91-97` has no arm for it). |
| G279 | REACTION_NOTIFICATION_SENT | missing | `reduce.rs:484`; #reaction-notification-sent | Reactions to the account's own messages are not surfaced. |
| G280 | RECENT_MENTION_DELETE | missing | `reduce.rs:484`; #recent-mention-delete | The store's `mention` row is kept after Discord drops the recent mention. |
| G281 | LAST_MESSAGES | missing | `reduce.rs:484`; #last-messages | Never requested (op 34). |
| G282 | NOTIFICATION_CENTER_ITEM_CREATE | missing | `reduce.rs:484`; #notification-center-item-create | — |
| G283 | NOTIFICATION_CENTER_ITEM_DELETE | missing | `reduce.rs:484`; #notification-center-item-delete | — |
| G284 | NOTIFICATION_CENTER_ITEMS_ACK | missing | `reduce.rs:484`; #notification-center-items-ack | — |
| G285 | NOTIFICATION_CENTER_ITEM_COMPLETED | missing | `reduce.rs:484`; #notification-center-item-completed | — |
| G286 | NOTIFICATION_SETTINGS_UPDATE | missing | `reduce.rs:484`; #notification-settings-update | — |
| G287 | OAUTH2_TOKEN_CREATE | missing | `reduce.rs:484`; #oauth2-token-create | — |
| G288 | OAUTH2_TOKEN_DELETE | missing | `reduce.rs:484`; #oauth2-token-delete | — |
| G289 | OAUTH2_TOKEN_REVOKE | missing | `reduce.rs:484`; #oauth2-token-revoke | — |
| G290 | PAYMENT_UPDATE | missing | `reduce.rs:484`; #payment-update | — |
| G291 | PRESENCE_UPDATE | missing | `reduce.rs:484`; #presence-update | Status, activities and profile changes of others are not tracked. |
| G292 | QUESTS_USER_STATUS_UPDATE | missing | `reduce.rs:484`; #quests-user-status-update | — |
| G293 | QUESTS_USER_COMPLETION_UPDATE | missing | `reduce.rs:484`; #quests-user-completion-update | — |
| G294 | RELATIONSHIP_UPDATE | missing | `reduce.rs:484`; #relationship-update | Friend nickname changes are ignored. |
| G295 | GAME_RELATIONSHIP_ADD | missing | `reduce.rs:484`; #game-relationship-add | — |
| G296 | GAME_RELATIONSHIP_REMOVE | missing | `reduce.rs:484`; #game-relationship-remove | — |
| G297 | GAME_INVITE_CREATE | missing | `reduce.rs:484`; #game-invite-create | — |
| G298 | GAME_INVITE_DELETE | missing | `reduce.rs:484`; #game-invite-delete | — |
| G299 | GAME_INVITE_DELETE_MANY | missing | `reduce.rs:484`; #game-invite-delete-many | — |
| G300 | LOBBY_CREATE | missing | `reduce.rs:484`; #lobby-create | Bit 16 is not set, so LOBBY_CREATE streams on connect if lobbies exist. |
| G301 | LOBBY_UPDATE | missing | `reduce.rs:484`; #lobby-update | — |
| G302 | LOBBY_DELETE | missing | `reduce.rs:484`; #lobby-delete | — |
| G303 | LOBBY_MEMBER_ADD | missing | `reduce.rs:484`; #lobby-member-add | — |
| G304 | LOBBY_MEMBER_CONNECT | missing | `reduce.rs:484`; #lobby-member-connect | — |
| G305 | LOBBY_MEMBER_DISCONNECT | missing | `reduce.rs:484`; #lobby-member-disconnect | — |
| G306 | LOBBY_MEMBER_UPDATE | missing | `reduce.rs:484`; #lobby-member-update | — |
| G307 | LOBBY_MEMBER_REMOVE | missing | `reduce.rs:484`; #lobby-member-remove | — |
| G308 | LOBBY_MESSAGE_CREATE | missing | `reduce.rs:484`; #lobby-message-create | — |
| G309 | LOBBY_MESSAGE_UPDATE | missing | `reduce.rs:484`; #lobby-message-update | — |
| G310 | LOBBY_MESSAGE_DELETE | missing | `reduce.rs:484`; #lobby-message-delete | — |
| G311 | LOBBY_VOICE_STATE_UPDATE | missing | `reduce.rs:484`; #lobby-voice-state-update | — |
| G312 | LOBBY_VOICE_SERVER_UPDATE | missing | `reduce.rs:484`; #lobby-voice-server-update | — |
| G313 | PASSIVE_UPDATE_V1 | missing | `reduce.rs:484`; #passive-update-v1 | Bit 11 is not set and bit 14 supersedes it. |
| G314 | SAVED_MESSAGE_CREATE | missing | `reduce.rs:484`; #saved-message-create | Bookmarks are not tracked. |
| G315 | SAVED_MESSAGE_DELETE | missing | `reduce.rs:484`; #saved-message-delete | — |
| G316 | SESSIONS_REPLACE | missing | `reduce.rs:484`; #sessions-replace | Other sessions' status is not tracked. |
| G317 | STAGE_INSTANCE_CREATE | missing | `reduce.rs:484`; #stage-instance-create | — |
| G318 | STAGE_INSTANCE_UPDATE | missing | `reduce.rs:484`; #stage-instance-update | — |
| G319 | STAGE_INSTANCE_DELETE | missing | `reduce.rs:484`; #stage-instance-delete | — |
| G320 | STREAM_CREATE | missing | `reduce.rs:484`; #stream-create | — |
| G321 | STREAM_SERVER_UPDATE | missing | `reduce.rs:484`; #stream-server-update | — |
| G322 | STREAM_UPDATE | missing | `reduce.rs:484`; #stream-update | — |
| G323 | STREAM_DELETE | missing | `reduce.rs:484`; #stream-delete | — |
| G324 | SPEED_TEST_CREATE | missing | `reduce.rs:484`; #speed-test-create | — |
| G325 | SPEED_TEST_SERVER_UPDATE | missing | `reduce.rs:484`; #speed-test-server-update | — |
| G326 | SPEED_TEST_UPDATE | missing | `reduce.rs:484`; #speed-test-update | — |
| G327 | SPEED_TEST_DELETE | missing | `reduce.rs:484`; #speed-test-delete | — |
| G328 | TYPING_START | missing | `reduce.rs:484`; #typing-start | — |
| G329 | USER_UPDATE | missing | `reduce.rs:484`; #user-update | Own profile changes are ignored; the account's own name is not kept anyway (4.6). |
| G330 | USER_APPLICATION_UPDATE | missing | `reduce.rs:484`; #user-application-update | — |
| G331 | USER_APPLICATION_REMOVE | missing | `reduce.rs:484`; #user-application-remove | — |
| G332 | USER_APPLICATION_IDENTITY_UPDATE | missing | `reduce.rs:484`; #user-application-identity-update | — |
| G333 | USER_APPLICATION_IDENTITY_REMOVE | missing | `reduce.rs:484`; #user-application-identity-remove | — |
| G334 | USER_CONNECTIONS_UPDATE | missing | `reduce.rs:484`; #user-connections-update | — |
| G335 | USER_MERGE_OPERATION_COMPLETED | missing | `reduce.rs:484`; #user-merge-operation-completed | — |
| G336 | USER_NON_CHANNEL_ACK | missing | `reduce.rs:484`; #user-non-channel-ack | Bit 7 is set; non-channel read states are not tracked. |
| G337 | USER_NOTE_UPDATE | missing | `reduce.rs:484`; #user-note-update | Bit 0 is set; notes are not tracked. |
| G338 | USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_CREATE | missing | `reduce.rs:484`; #user-premium-guild-subscription-slot-create | — |
| G339 | USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_UPDATE | missing | `reduce.rs:484`; #user-premium-guild-subscription-slot-update | — |
| G340 | USER_PREMIUM_GUILD_SUBSCRIPTION_SLOT_DELETE | missing | `reduce.rs:484`; #user-premium-guild-subscription-slot-delete | — |
| G341 | USER_SETTINGS_PROTO_UPDATE | missing | `reduce.rs:484`; #user-settings-proto-update | Bit 9 is set; protobuf settings changes are ignored. |
| G342 | USER_SETTINGS_UPDATE | missing | `reduce.rs:484`; #user-settings-update | Not expected: bit 9 suppresses it. |
| G343 | AUDIO_SETTINGS_UPDATE | missing | `reduce.rs:484`; #audio-settings-update | — |
| G344 | USER_PAYMENT_BROWSER_CHECKOUT_DONE | missing | `reduce.rs:484`; #user-payment-browser-checkout-done | — |
| G345 | USER_PAYMENT_CLIENT_ADD | missing | `reduce.rs:484`; #user-payment-client-add | — |
| G346 | USER_PAYMENT_SOURCES_UPDATE | missing | `reduce.rs:484`; #user-payment-sources-update | — |
| G347 | USER_SUBSCRIPTIONS_UPDATE | missing | `reduce.rs:484`; #user-subscriptions-update | — |
| G348 | USER_REQUIRED_ACTION_UPDATE | missing | `reduce.rs:484`; #user-required-action-update | A required action is not surfaced. |
| G349 | VOICE_STATE_UPDATE | missing | `reduce.rs:484`; #voice-state-update | — |
| G350 | VOICE_SERVER_UPDATE | missing | `reduce.rs:484`; #voice-server-update | — |
| G351 | VOICE_CHANNEL_EFFECT_SEND | missing | `reduce.rs:484`; #voice-channel-effect-send | — |
| G352 | VOICE_CHANNEL_START_TIME_UPDATE | missing | `reduce.rs:484`; #voice-channel-start-time-update | — |
| G353 | VOICE_CHANNEL_STATUS_UPDATE | missing | `reduce.rs:484`; #voice-channel-status-update | — |
| G354 | VIRTUAL_CURRENCY_BALANCE_UPDATE | missing | `reduce.rs:484`; #virtual-currency-balance-update | — |
| G355 | WEBHOOKS_UPDATE | missing | `reduce.rs:484`; #webhooks-update | — |

### 4.6 READY fields

Source: https://docs.discord.food/gateway/gateway-events#ready-structure. Consumers: native and Worker inbox `State::from_ready` (`reduce.rs:671-723`), native `on_ready` (`gateway/mod.rs:392-401`), and Worker unread `reduce` (`cloudflare/src/unread.rs:103-206`). Worker unread reads only `users`, `relationships[].user`, `read_state`, `user_guild_settings`, `guilds[].id/channels/threads/properties.name/name` and `private_channels`; every other field below is also unread there.

| ID | Item | Status | Evidence | Effect |
|---|---|---|---|---|
| G356 | `user` | partial | `reduce.rs:673` (`user.id` only) | `username`, `global_name`, flags and the rest are ignored; the account's own name is not in `State.users`. |
| G357 | `users[]` | partial | `reduce.rs:676-678`, `:783-791` (`id`, `username`, `global_name`); `cloudflare/src/unread.rs:105-110` (`id`, `username`) | `discriminator`, `avatar`, `bot`, `public_flags` and the rest are ignored. |
| G358 | `relationships[]` | partial | `reduce.rs:679-684` (`user` → `add_user`; `type == 2` → `blocked` by `id`); `cloudflare/src/unread.rs:107` (`user.id`, `user.username`); https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 6) | `nickname`, `since`, `user_ignored`, `stranger_request` and non-block types are ignored. Under DEDUPE_USER_OBJECTS (bit 4) user objects move to `users`, so names come from there. Worker unread ignores blocks. |
| G359 | `guilds[]` read keys | partial | `reduce.rs:691-692`, `:793-813` (`id`, `properties.name`/`name`, `properties.owner_id`/`owner_id`, `roles[]` `id`/`name`/`permissions`, `channels[]`, `threads[]`); `cloudflare/src/unread.rs:121-128`, `:195-198` | Worker unread ignores roles and overwrites, so it can list channels the account cannot view. |
| G360 | `guilds[]` other keys | dropped | `reduce.rs:793-813`; https://docs.discord.food/gateway/gateway-events#gateway-guild-structure | Same list as GUILD_CREATE: ignored (4.4). |
| G361 | `guilds[]` with `unavailable: true` | partial | `reduce.rs:691-700` (added with no name, roles or channels); no `Op::ScopeUncertain`; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 2) | Stored scopes of that guild keep an older session number, so `View::verified` (`tracker.rs:42-44`) fails them until GUILD_CREATE arrives. In-memory unread omits the guild. |
| G362 | `guilds[].channels[]`, `guilds[].threads[]`, `private_channels[]`: channel keys | partial | `reduce.rs:826-854` (`id`, `name`, `last_message_id`, `permission_overwrites[]`, `parent_id`, `type`, `recipient_ids[]`, `recipients[]`); `cloudflare/src/unread.rs:137`, `:149-166`, `:172-191` | Other channel keys as in CHANNEL_CREATE: ignored (4.4). |
| G363 | `guilds[].threads[].member` | dropped | `reduce.rs:810-811` | Thread join and mute state from READY is ignored. |
| G364 | `private_channels[].recipients[]` | partial | `reduce.rs:701-705` | Used only when present; under bit 4 they are `recipient_ids`, resolved through `users[]` (`reduce.rs:856-868`). |
| G365 | `merged_members[][]` | partial | `reduce.rs:687-700` (matched by index to `guilds`; own entry by `user_id` or `user.id`; `roles[]`) | `nick`, `communication_disabled_until`, `pending`, `flags`, `joined_at` are ignored. Worker unread ignores `merged_members`. |
| G366 | `read_state` (versioned `entries` or a plain array) | partial | `reduce.rs:707-716`, `:954-958` (`read_state_type` 0 or missing, `id`, `last_message_id`, `mention_count`); `cloudflare/src/unread.rs:111-115`; https://docs.discord.food/topics/read-state#read-state-structure | `partial` and `version` ignored. Entry keys `last_acked_id` (non-channel types only), `badge_count`, `last_pin_timestamp`, `flags`, `last_viewed` ignored. |
| G367 | `read_state` missing (Worker unread) | limit | `cloudflare/src/unread.rs:18-20` | The call fails with "Discord READY did not include account read states". |
| G368 | Channels with no read-state entry | limit | `reduce.rs:500` (`self.read_states.get(id)?`); `cloudflare/src/unread.rs:134-136` | Never reported unread at READY time, even when they have messages; native gains an entry on the next MESSAGE_CREATE (`reduce.rs:895`). |
| G369 | `read_state` types 1–5 | dropped | `reduce.rs:709`; `cloudflare/src/unread.rs:113`; https://docs.discord.food/topics/read-state#read-state-type | GUILD_EVENT, NOTIFICATION_CENTER, GUILD_HOME, GUILD_ONBOARDING_QUESTION and MESSAGE_REQUESTS read states, delivered because bit 7 is set, are discarded. |
| G370 | `user_guild_settings` (versioned or plain) | partial | `reduce.rs:717-721`, `:226-255`; `cloudflare/src/unread.rs:116-119`, `:91-101`, `:144-170` | Same keys read and ignored as USER_GUILD_SETTINGS_UPDATE (4.4). Worker unread reads only `muted` and `mute_config.end_time` (guild and overrides) and skips `suppress_*`; its parent walk stops after 32 levels (`unread.rs:152`). |
| G371 | `session_id`, native | limit | `gateway/mod.rs:393` | Kept for op 6. |
| G372 | `session_id`, Worker | dropped | `cloudflare/src/inbox.rs:488-499` | No resume (4.1). |
| G373 | `resume_gateway_url`, native | limit | `gateway/mod.rs:394`, `:247-250` | — |
| G374 | `resume_gateway_url`, Worker | dropped | `cloudflare/src/inbox.rs:488-499` | — |
| G375 | `auth_token` | limit | `gateway/mod.rs:396-400` (native stores it); `cloudflare/src/inbox.rs:488-499`, `cloudflare/src/unread.rs:65-67` (Worker drops it) | See 4.1. |
| G376 | `_trace` | dropped | `reduce.rs:671-723` (not read) | — |
| G377 | `v` | dropped | `reduce.rs:671-723` (not read) | — |
| G378 | `user_settings` (deprecated) | dropped | https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 4: omitted under bit 9) | — |
| G379 | `user_settings_proto` | dropped | `reduce.rs:671-723` (not read) | The base64 protobuf is not decoded. |
| G380 | `notification_settings` | dropped | `reduce.rs:671-723` (not read) | — |
| G381 | `guild_join_requests` | dropped | `reduce.rs:671-723` (not read) | — |
| G382 | `game_relationships` | dropped | `reduce.rs:671-723` (not read) | — |
| G383 | `friend_suggestion_count` | dropped | `reduce.rs:671-723` (not read) | — |
| G384 | `connected_accounts` | dropped | `reduce.rs:671-723` (not read) | — |
| G385 | `notes` | dropped | https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 5: omitted under bit 0) | — |
| G386 | `presences` | dropped | https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 6: replaced by `merged_presences` under bit 4) | — |
| G387 | `merged_presences` | dropped | `reduce.rs:671-723` (not read) | — |
| G388 | `linked_users` | dropped | `reduce.rs:671-723` (not read) | — |
| G389 | `application` | dropped | `reduce.rs:671-723` (not read) | OAuth2 or bot only. |
| G390 | `scopes` | dropped | `reduce.rs:671-723` (not read) | OAuth2 only. |
| G391 | `session_type` | dropped | `reduce.rs:671-723` (not read) | — |
| G392 | `sessions` | dropped | `reduce.rs:671-723` (not read) | — |
| G393 | `static_client_session_id` | dropped | `reduce.rs:671-723` (not read) | — |
| G394 | `auth_session_id_hash` | dropped | `reduce.rs:671-723` (not read) | — |
| G395 | `analytics_token` | dropped | `reduce.rs:671-723` (not read) | — |
| G396 | `auth` | dropped | `reduce.rs:671-723` (not read) | — |
| G397 | `required_action` | dropped | `reduce.rs:671-723` (not read) | Not surfaced. |
| G398 | `country_code` | dropped | `reduce.rs:671-723` (not read) | — |
| G399 | `geo_ordered_rtc_regions` | dropped | `reduce.rs:671-723` (not read) | — |
| G400 | `consents` | dropped | `reduce.rs:671-723` (not read) | — |
| G401 | `tutorial` | dropped | `reduce.rs:671-723` (not read) | — |
| G402 | `shard` | dropped | `reduce.rs:671-723` (not read) | — |
| G403 | `api_code_version` | dropped | `reduce.rs:671-723` (not read) | Not echoed in `client_state` (4.2). |
| G404 | `experiments` | dropped | `reduce.rs:671-723` (not read) | — |
| G405 | `guild_experiments` | dropped | `reduce.rs:671-723` (not read) | — |
| G406 | `apex_experiments` | dropped | `reduce.rs:671-723` (not read) | — |
| G407 | `explicit_content_scan_version` | dropped | `reduce.rs:671-723` (not read) | — |
| G408 | `pending_payments` | dropped | `reduce.rs:671-723` (not read) | — |
| G409 | `av_sf_protocol_floor` | dropped | `reduce.rs:671-723` (not read) | OAuth2 only. |
| G410 | `feature_flags` | dropped | `reduce.rs:671-723` (not read) | OAuth2 only. |
| G411 | `lobbies` | dropped | https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 12: needs bit 16, not set) | — |
| G412 | `user_application_profiles` | dropped | `reduce.rs:671-723` (not read) | OAuth2 only. |
| G413 | `connection_request_data` | dropped | `reduce.rs:671-723` (not read) | OAuth2 only. |
| G414 | `ad_personalization_toggles_disabled` | dropped | `reduce.rs:671-723` (not read) | — |
| G415 | `broadcaster_user_ids` (deprecated) | dropped | `reduce.rs:671-723` (not read) | — |
| G416 | `regional_feature_config` | dropped | `reduce.rs:671-723` (not read) | — |

### 4.7 READY_SUPPLEMENTAL fields

Source: https://docs.discord.food/gateway/gateway-events#ready-supplemental-structure. Sent because bit 5 PRIORITIZED_READY_PAYLOAD (which needs bit 4) is set; falls to `reduce.rs:484` in native and Worker inbox, and is never read by Worker unread (`cloudflare/src/unread.rs:65-67`).

| ID | Item | Status | Evidence | Effect |
|---|---|---|---|---|
| G417 | `guilds[].id` | dropped | `reduce.rs:484` | — |
| G418 | `guilds[].voice_states` | dropped | `reduce.rs:484` | Who is in voice is unknown. |
| G419 | `guilds[].activity_instances` | dropped | `reduce.rs:484` | — |
| G420 | `merged_members` | dropped | `reduce.rs:484`; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 7) | Own roles still come from READY's `merged_members` (`reduce.rs:687-700`); other members' nicknames and roles are unknown. |
| G421 | `merged_presences` | dropped | `reduce.rs:484` | — |
| G422 | `lazy_private_channels` | dropped | `reduce.rs:484`; https://docs.discord.food/gateway/gateway-events#ready-structure (footnote 13) | Populated only when `private_channels_version` is sent, which it never is. |
| G423 | `disclose` | dropped | `reduce.rs:484` | — |
| G424 | `game_invites` | dropped | `reduce.rs:484` | — |

### 4.8 Capability bits in `1_734_653` and their event effects

Source: https://docs.discord.food/gateway/using-gateway#list-of-capabilities. `1_734_653` = `0b110100111011111111101`: bits 0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 12, 13, 14, 17, 19, 20 set. The value is identical in `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`. Set bits are present-mismatchs under README "Identity layer" X6 (native) and X9 (Worker).

| ID | Item | Status | Evidence | Effect |
|---|---|---|---|---|
| G425 | Bit 0 LAZY_USER_NOTES set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | READY has no `notes`; USER_NOTE_UPDATE is unhandled. |
| G426 | Bit 2 VERSIONED_READ_STATES set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; `reduce.rs:954-958`; `cloudflare/src/unread.rs:78-84` | `entries` are unwrapped; `version` and `partial` ignored. |
| G427 | Bit 3 VERSIONED_USER_GUILD_SETTINGS set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; `reduce.rs:717`, `:954-958`; `cloudflare/src/unread.rs:116` | Same. |
| G428 | Bit 4 DEDUPE_USER_OBJECTS set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; `reduce.rs:676-678`, `:687-700`, `:856-868` | User objects are read from `users`, own member from `merged_members`, DM recipients from `recipient_ids`. |
| G429 | Bit 5 PRIORITIZED_READY_PAYLOAD set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | READY is split; READY_SUPPLEMENTAL is unhandled (4.7). |
| G430 | Bit 6 MULTIPLE_GUILD_EXPERIMENT_POPULATIONS set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | `guild_experiments` is not read, so no effect on state. |
| G431 | Bit 7 NON_CHANNEL_READ_STATES set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; `reduce.rs:709` | Non-channel read states arrive and are discarded; USER_NON_CHANNEL_ACK and GUILD_FEATURE_ACK are unhandled. |
| G432 | Bit 8 AUTH_TOKEN_REFRESH set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; `gateway/mod.rs:396-400` | Native stores a refreshed token; the Worker drops it. |
| G433 | Bit 9 USER_SETTINGS_PROTO set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | READY carries `user_settings_proto` (not decoded); USER_SETTINGS_PROTO_UPDATE is unhandled; USER_SETTINGS_UPDATE is suppressed. |
| G434 | Bit 10 CLIENT_STATE_V2 set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; `reduce.rs:797-802` | `properties` is unwrapped; `data_mode`, `partial_updates`, `channel_updates` ignored. |
| G435 | Bit 12 AUTO_CALL_CONNECT set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | CALL_CREATE arrives for existing calls and is dropped. |
| G436 | Bit 13 DEBOUNCE_MESSAGE_REACTIONS set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | MESSAGE_REACTION_ADD_MANY arrives and is dropped. |
| G437 | Bit 14 PASSIVE_GUILD_UPDATE_V2 set | present-mismatch | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | PASSIVE_UPDATE_V2 is handled for `last_message_id` only. |
| G438 | Bits 17, 19, 20 set | limit | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; the docs table ends at bit 16 (https://docs.discord.food/gateway/using-gateway#list-of-capabilities) | Undocumented; their effect on events is unknown. |
| G439 | Bit 1 NO_AFFINE_USER_IDS not set | limit | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | Presences and member sync for implicit relationships are not suppressed. |
| G440 | Bit 11 PASSIVE_GUILD_UPDATE not set | limit | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | Superseded by bit 14. |
| G441 | Bit 15 CHANNEL_OBFUSCATION not set | limit | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | — |
| G442 | Bit 16 AUTO_LOBBY_CONNECT not set | limit | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57` | No `lobbies` in READY; LOBBY_CREATE streams instead and is dropped. |
| G443 | Bit 18 not set | limit | `gateway/mod.rs:36`, `cloudflare/src/inbox.rs:480`, `cloudflare/src/unread.rs:57`; undocumented | — |
