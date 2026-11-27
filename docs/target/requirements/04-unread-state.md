# Unread and notification state: read-state types, acks, mention counting, mutes, visibility and ordering.

Scope: how unread state, `mention_count`, `muted`, visibility and ordering are computed, compared with Discord's documented read-state and notification rules, across the native reducer, the SQLite inbox and the Worker snapshot.

**Reading a row.** *Discord does* is the documented behaviour. *Today* is the
state in this repository. *What a caller loses* is the observable gap.
*Evidence* is where it lives in the code.

**Acceptance.** A row is met when its loss no longer reproduces. A family is
closed when its stated criterion holds and every row in it is met.

**Counts.** 153 requirements in 8 families; 148 open, 5 with no recorded gap.

Status values: `missing` (absent), `partial` (present, incomplete), `limit`
(present, capped or reformatted), `dropped` (returned by Discord, discarded
here), `present-mismatch` (present, does not match Discord's documented shape).

## 5.1. Read-state types and fields

**Closes when** — All read-state types and fields are stored and returned with Discord's semantics.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| N1 | Read state type 0 `CHANNEL` is the only type kept | partial | Discord is asked to send non-channel read states and then discards them. Unread state covers only channel messages. | `crates/discord-client/src/inbox/reduce.rs:707-716` (line 709 keeps `read_state_type == 0`, and a missing type counts as 0, matching RS "defaults to CHANNEL"); `cloudflare/src/unread.rs:111-115` (line 113, the same filter); identify asks for `NON_CHANNEL_READ_STATES` (1<<7) through `gateway/mod.rs:36`; RS "Read State Type"; GW |
| N2 | Type 1 `GUILD_EVENT` (scheduled-event `badge_count`) | dropped | Unseen scheduled events are never reported. | `reduce.rs:709`; RS "How Unreads Work" (compares the newest scheduled event with the ack), RS "Guild Read State Automations" |
| N3 | Type 2 `NOTIFICATION_CENTER` (`badge_count`) | dropped | The notification-center badge is not tracked. That badge counts notification items and incoming friend requests. | `reduce.rs:709`; RS "User Read State Automations" |
| N4 | Type 3 `GUILD_HOME` (unread when the ack is more than 24 h old) | dropped | Guild-home unread is not computed. | `reduce.rs:709`; RS "How Unreads Work" |
| N5 | Type 4 `GUILD_ONBOARDING_QUESTION` | dropped | New onboarding questions are not reported. | `reduce.rs:709`; `add_guild` never reads guild `latest_onboarding_question_id` (`reduce.rs:793-813`); GD (nullable snowflake `latest_onboarding_question_id`) |
| N6 | Type 5 `MESSAGE_REQUESTS` | dropped | The message-requests unread badge is not tracked. | `reduce.rs:709`; RS "Read State Type" |
| N7 | `badge_count` field | dropped | Badge counts are never stored or returned. | `reduce.rs:257-261` (`ReadState` holds only `last_acked_id` and `mention_count`); store `read_state` table `crates/discord-client/src/inbox/store.rs:42-47`; RS "Read State Structure" |
| N8 | `last_acked_id` field (non-channel types) | dropped | Non-channel acks could not be compared even if their types were kept. | `reduce.rs:711` reads only `last_message_id`; RS (`last_message_id` and `last_acked_id` are mutually exclusive) |
| N9 | `last_message_id` missing from a channel read-state entry | limit | A channel entry without `last_message_id` acts as if nothing was ever read. Any channel with messages is then reported unread. | `reduce.rs:711` and `cloudflare/src/unread.rs:138` turn an absent or non-string ID into 0 (`crates/discord-client/src/json.rs:30-32`, `unread.rs:88-90`); RS (`last_message_id` is optional) |
| N10 | Read-state `last_pin_timestamp` | dropped | Unacknowledged pins never make a channel unread. | `reduce.rs:257-261`; store schema `store.rs:42-47` has no pin column; RS (channels compare message IDs and pin timestamps) |
| N11 | Channel `last_pin_timestamp` | dropped | There is no channel-side pin value to compare against. | `add_channel` (`reduce.rs:826-854`) does not read it; CH "Channel Fields" |
| N12 | Read-state flag `IS_GUILD_CHANNEL` (1<<0) | dropped | Not stored or exposed. | `reduce.rs:710-713`; RS "Read State Flags" |
| N13 | Read-state flag `IS_THREAD` (1<<1) | dropped | Not stored or exposed. | `reduce.rs:710-713`; RS "Read State Flags" |
| N14 | Read-state flag `IS_MENTION_LOW_IMPORTANCE` (1<<2) | dropped | A count made only of non-ping (all-messages) mentions looks the same as real pings in `mentions` and `mention_count`. Such channels sort first in `discord_unread`. | `reduce.rs:710-713`; RS (set when `mention_count` holds only non-ping mentions) |
| N15 | `last_viewed` (days since the Discord epoch) | dropped | Not stored or exposed. | `reduce.rs:710-713`; RS "Calculating Last Viewed" |
| N16 | READY versioned array `partial` and `version` | dropped | A partial `read_state` or `user_guild_settings` array would be treated as complete. Channels whose entries were left out would look as if they had no read state. | `versioned` (`reduce.rs:954-958`) returns `entries` and ignores `partial` and `version`; `cloudflare/src/unread.rs:78-84` does the same; identify sends `client_state` with only `guild_versions: {}` (`gateway/mod.rs:303`); GE "Ready" (versioned structure `entries`, `partial`, `version`) |
| N17 | `mention_count` missing from a READY entry | limit | An omitted count is stored and returned as a known 0. `mention_count` is null only when no read-state row exists at all. | `reduce.rs:712` and `cloudflare/src/unread.rs:139` (`unwrap_or(0)`); READY always emits `Some` (`reduce.rs:306-310`), and the store writes it (`store.rs:690-702`); the contract says "Null unread/mention_count means unknown, not zero" (`crates/discord-mcp-server/src/contract.rs:19`, `crates/discord-client/src/inbox/model.rs:289-292`); RS (`mention_count` is optional) |
| N18 | Channel with no read-state entry, in the store and the Worker | limit | A guild channel without a READY read state is never unread in `discord_inbox` or the Worker's `discord_unread`. A DM without one is still listed in `discord_inbox` with `unread: null` and `last_read_message_id: null` (`crates/discord-client/src/inbox/read.rs:746-748`). | `store.rs:261` (`s.last_message_id > r.last_acked_id` is NULL for a guild row with no read state, so the row is excluded); `cloudflare/src/unread.rs:134-136` skips it |
| N19 | Channel with no read-state entry, native memory | present-mismatch | After one message from someone else, the native `discord_unread` lists a channel as unread with `last_read_message_id` "0". The store never gets that read state, so `discord_inbox` does not list the guild channel. The two tools disagree. | `on_message` creates a default read state (`last_acked_id` 0) for every `MESSAGE_CREATE` (`reduce.rs:895`); `Op::ReadState` is emitted only for own messages or counted mentions (`reduce.rs:919-925`); `State::unread` needs only an entry (`reduce.rs:500`) |
| N20 | Read states of deleted or inaccessible channels | partial | Read-state rows for gone or inaccessible channels stay in memory and in SQLite. None of the outputs prunes them on access loss (see N80). | `CHANNEL_DELETE` and `THREAD_DELETE` drop them from memory (`reduce.rs:374-377`). `GUILD_DELETE` (left) removes channels, guild and roles but not `read_states` or `settings` (`reduce.rs:392-396`). `purge` deletes `message`, `mention`, `coverage` and `cursor` but not `read_state` (`store.rs:835-842`). RS "Deleting Read States": clients prune deleted channels (with a 30-day grace period for archived threads) and channels without `VIEW_CHANNEL` and `READ_MESSAGE_HISTORY` |

## 5.2. Ack and unread-update events

**Closes when** — Ack and unread-update events update the same state Discord updates.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| N21 | `MESSAGE_ACK.version` | dropped | Acks are applied in arrival order whatever their version. | `reduce.rs:470-483`; GE "Message Ack" (`version` is required) |
| N22 | `MESSAGE_ACK.ack_type` | dropped | Not read. Every ack is treated as a channel ack. | `reduce.rs:470-483`; GE "Message Ack" (`ack_type?`) |
| N23 | `MESSAGE_ACK.manual` (mark unread) | partial | A manual mark-unread from another session does move the cursor back. The count changes only if the ack carries `mention_count`. | `reduce.rs:473` sets `last_acked_id` to the given ID unconditionally, even when it is lower. `manual` is not read. GE "Message Ack" |
| N24 | `MESSAGE_ACK.mention_count` omitted or null | limit | Matches GE. Recorded because apart from READY and sending a message (N53), this is the only path that lowers the count. | `reduce.rs:474-477` keeps the previous count; GE (omitted or null keeps the current value) |
| N25 | `MESSAGE_ACK.flags` | dropped | Low-importance changes are lost (N14). | `reduce.rs:470-483`; GE "Message Ack" (`flags?`) |
| N26 | `MESSAGE_ACK.last_viewed` | dropped | Not read. | `reduce.rs:470-483`; GE "Message Ack" |
| N27 | `MESSAGE_ACK` does not clear mention rows | present-mismatch | A mention stays in `discord_inbox` as a `mention` row after it is acked, in this session or another, and after the user replies in the channel. The rows are a recent-mentions list, not unread mentions. | The ack arm updates only `read_state` (`store.rs:690-702`). Mention rows are deleted only on `MessageDelete` (`store.rs:773-776`) and on `purge` (`store.rs:836`). `Store::mentions` does not filter on the read state (`store.rs:277-289`). |
| N28 | `CHANNEL_PINS_ACK` (`channel_id`, `timestamp`, `version`) | missing | Pin acks are ignored (N10). | Falls to `_ => Vec::new()` (`reduce.rs:484`); GE "Channel Pins Ack" |
| N29 | `CHANNEL_PINS_UPDATE` (`last_pin_timestamp`) | missing | New pins never mark a channel unread. | `reduce.rs:484`; GE "Channel Pins Update" |
| N30 | `GUILD_FEATURE_ACK` (`ack_type`, `resource_id`, `entity_id`, `version`) | missing | Guild event, home and onboarding acks are ignored (N2, N4, N5). | `reduce.rs:484`; GE "Guild Feature Ack" |
| N31 | `USER_NON_CHANNEL_ACK` (`ack_type`, `resource_id`, `entity_id`, `version`) | missing | Notification-center and message-request acks are ignored (N3, N6). | `reduce.rs:484`; GE "User Non Channel Ack" |
| N32 | `CHANNEL_UNREAD_UPDATE` (`guild_id`, `channel_unread_updates[]` of `id`, `last_message_id`, `last_pin_timestamp?`) | missing | `PASSIVE_GUILD_UPDATE_V2` is on, so only directory-channel (type 14) head updates would arrive this way. Those are ignored. | `reduce.rs:484`; GE "Channel Unread Update" (not sent when `PASSIVE_GUILD_UPDATE_V2` is enabled, except for directory channels) |
| N33 | `PASSIVE_UPDATE_V1` (`guild_id`, `channels`, `voice_states?`, `members?`) | limit | Not delivered with these capabilities, and not handled. | Only `PASSIVE_UPDATE_V2` is handled (`reduce.rs:405`); capability bit 1<<11 is not requested (`gateway/mod.rs:36`); GE "Passive Update V1" (requires `PASSIVE_GUILD_UPDATE`); GW |
| N34 | `PASSIVE_UPDATE_V2.updated_channels[].last_pin_timestamp` | dropped | Pin activity in passive guilds is lost. | `reduce.rs:405-419` reads only `id` and `last_message_id`; GE "Passive Update V2" (channel unread objects) |
| N35 | `PASSIVE_UPDATE_V2.guild_id`, `updated_members` | dropped | Changes to the user's own member (roles) carried here are not applied. Role-ping counting and access use the old roles. | `reduce.rs:405-419`; GE "Passive Update V2" (`guild_id`, `updated_members` are required) |
| N36 | `PASSIVE_UPDATE_V2` for a channel not yet known | dropped | Activity for a channel missing from local state produces no op and no unread. | `reduce.rs:409` (`if let Some(channel) = self.channels.get_mut(id)`) |
| N37 | Guild subscriptions are never sent | limit | Every guild that Discord treats as unsubscribed reports activity only through `PASSIVE_UPDATE_V2` (N38). | The `op` module defines only 0, 1, 2, 6, 7, 9, 10, 11, 40 and 41 (`gateway/mod.rs:43-54`), and the only sends are at `gateway/mod.rs:293`, `305`, `407` and `415`; GW (`PASSIVE_GUILD_UPDATE_V2` sends Passive Update V2 for unsubscribed guilds) |
| N38 | Mentions in passive guilds | limit | In guilds that deliver `PASSIVE_UPDATE_V2` instead of `MESSAGE_CREATE`, new pings raise neither `mention_count` nor mention rows. Only a later `MESSAGE_ACK` or READY corrects the count. | `reduce.rs:403-419` emits `Op::Activity` with no author or content and never calls `counts_as_mention`; `store.rs:704-713` updates only the head |
| N39 | Acking from this project | limit | Reading through the tools never clears unread or mention state. The desktop app sends `last_viewed` with its acks, and this project sends no ack. | `read.rs:7` ("Nothing here acknowledges a channel"); `contract.rs:19`, `22`, `25` ("Never marks anything as read"); trace `POST v9 /channels/{id}/messages/{id}/ack` (body keys `last_viewed`, `token`; response `token: null`); RS "Ack Tokens" (the new service returns null tokens) |

## 5.3. Mention counting (`MESSAGE_CREATE` automations)

**Closes when** — Mention counting matches the documented automations for author, DM, guild, everyone, role, reply and own-message cases.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| N40 | Author blocked: message not counted | partial | Blocked authors are excluded. Ignored authors are not (N101). | `reduce.rs:755-760`; RS "Channel Read State Automations" ("author is not blocked or ignored") |
| N41 | DM or group DM: every message counts unless the DM is muted, and a direct mention counts even when it is muted | limit | Matches RS. The DM mute lookup uses the settings key `""`, because `guild_id: null` turns into `""` through `string()` (`reduce.rs:720`, `728-733`, `json.rs:18-20`). If the DM channel is not yet known, it counts as unmuted (`reduce.rs:766-769`). | `reduce.rs:764-771`; RS (private channel rule) |
| N42 | `RECIPIENT_REMOVE` (type 2) excluded in private channels | limit | Matches RS. Applies only on the private-channel path. | `reduce.rs:19-20`, `reduce.rs:770`; RS |
| N43 | Ephemeral messages (no `guild_id`) go down the DM path | present-mismatch | An ephemeral message in a guild channel counts as a DM message. It raises `mention_count` unless the DM-level settings mute it. If the channel is unknown, it is created as a DM named `@author`. | `let Some(guild_id) = message["guild_id"].as_str() else { ... }` (`reduce.rs:764-771`); an unknown channel gets `kind = 1` when `guild_id` is null (`reduce.rs:887`); GE "Message Object Extra Fields" (ephemeral messages omit `guild_id`, `member` and `mentions`) |
| N44 | Guild channel, direct user mention | limit | Counts whether or not the channel or guild is muted, as the RS guild rule states. | `reduce.rs:761-763` (`mentions[].id == my_id`), `reduce.rs:780`; RS |
| N45 | Guild channel, `@everyone` or `@here` | partial | `@here` and `@everyone` cannot be told apart. Only the guild-level `suppress_everyone` is checked. | `reduce.rs:773-774` (`mention_everyone == true && !suppress_everyone`) |
| N46 | Guild channel, role mention | partial | When no own member entry exists for a guild, `my_roles` is empty and role pings never count there. | `reduce.rs:775-779` (`mention_roles` ∩ own roles, unless `suppress_roles`). Own roles come from READY `merged_members` (`reduce.rs:685-699`) or `GUILD_MEMBER_UPDATE` (`reduce.rs:426-434`). GE "Ready" (`merged_members` holds only the own member under `PRIORITIZED_READY_PAYLOAD`) |
| N47 | Role and everyone suppression by the channel's notification settings | missing | Channel-level settings never suppress role or everyone pings. | `reduce.rs:772-779` reads only guild `suppress_everyone` and `suppress_roles`; RS (role and everyone mentions count only if the channel's notification settings don't suppress them) |
| N48 | Reply mentions | limit | A reply counts only when the replied-to user is in `mentions`, meaning the reply pings. `referenced_message.author` is not considered. | `reduce.rs:761-763` (only `mentions[]`) |
| N49 | `MENTION_ON_ALL_MESSAGES` (notification settings flag 1<<5) with channel level `ALL_MESSAGES` | missing | Users who count all messages as mentions get lower counts than Discord shows. The voice and stage exclusion and low-importance marking (N14) do not exist either. | READY `notification_settings` is never read (`from_ready`, `reduce.rs:671-723`; the term does not occur anywhere in `inbox/`); RS (third automation bullet, which excludes voice and stage channels and muted channels); US "Notification Settings Flags" |
| N50 | `USE_NEW_NOTIFICATIONS` (notification settings flag 1<<4) | missing | Not read. Unread is never separated from notification level, or tied to it (N56). | `reduce.rs:671-723`; US "Notification Settings Flags" (separates unreads from the message notification level) |
| N51 | Edit that adds a mention (`MESSAGE_UPDATE`) | limit | A mention added by an edit raises neither the count nor the mention rows. | `reduce.rs:446-450` emits only `MessagePatch` and does not call `counts_as_mention` |
| N52 | Deleting a counted message | limit | `mention_count` and the mention rows drift apart until the next ack or READY. | `store.rs:761-778` deletes the `mention` row but leaves `read_state.mention_count` alone; `reduce.rs:451-458` leaves the in-memory count alone |
| N53 | Own message resets the read state | partial | An own `POLL_RESULT` message also acks the channel, which Discord does not do. | `reduce.rs:893-901`: any own message sets `last_acked_id` and `mention_count = 0` whatever its type; RS ("type isn't `POLL_RESULT`") |
| N54 | Own thread created in a thread-only parent acks the parent | missing | The forum or media parent stays unread after the user posts there. | `THREAD_CREATE` only restates scopes (`reduce.rs:352-357`); RS ("Thread Create" rule) |
| N55 | Message in a channel not yet known | limit | Category and parent mute inheritance are lost for that channel. A group DM is reported as `dm`, and a thread or voice chat as `text`. Access is computed without overwrites. | `reduce.rs:874-891` creates a `ChannelInfo` with `name` = raw channel ID (guild) or `@author` (no guild), `parent_id: None`, `kind = 1` when `guild_id` is null and 0 otherwise, no overwrites, and `last_message_id` 0 before the max. `MESSAGE_CREATE.channel_type` is not read. GE "Message Object Extra Fields" (`channel_type`) |

## 5.4. Notification settings, mute and muted-state timing

**Closes when** — Notification settings, mutes and their timing follow the documented precedence and expiry.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| N56 | Guild `message_notifications` (0 ALL_MESSAGES, 1 ONLY_MENTIONS, 2 NO_MESSAGES) | dropped | A guild set to ONLY_MENTIONS or NO_MESSAGES still lists every channel with a newer head as unread. | `Settings` keeps only `muted`, `muted_channels`, `suppress_everyone` and `suppress_roles` (`reduce.rs:218-237`); `cloudflare/src/unread.rs:144-171` reads only `muted`; US (with the unread flags unset, unreads follow `message_notifications`); GD "Message Notification Level" |
| N57 | Channel override `message_notifications` (including 3 INHERIT) | dropped | Per-channel notification levels are ignored. | `reduce.rs:230-233` keeps only overrides with `muted == true`; US "Channel Override Structure"; GD (3 INHERIT applies to overrides only) |
| N58 | Guild `default_message_notifications` | dropped | Not considered when no user setting exists. | `add_guild` (`reduce.rs:793-813`) does not read it; GD |
| N59 | `notify_highlights` (0 DEFAULT, 1 DISABLED, 2 ENABLED) | dropped | Not read. | `reduce.rs:226-237`; US "Highlight Level" |
| N60 | `mute_scheduled_events` | dropped | Not read. Event badges are absent anyway (N2). | `reduce.rs:226-237`; US; RS "Guild Read State Automations" |
| N61 | `hide_muted_channels` | dropped | Not read. | `reduce.rs:226-237`; US |
| N62 | `mobile_push` | dropped | Not read. | `reduce.rs:226-237`; US |
| N63 | Guild settings `version` | dropped | A settings update is applied whatever its version. | `reduce.rs:226-237`, `420-425`; US (`version` field) |
| N64 | Guild settings flags `UNREADS_ALL_MESSAGES` (1<<11) and `UNREADS_ONLY_MENTIONS` (1<<12) | dropped | A guild set to show unreads only for mentions still lists every unread channel. | `reduce.rs:226-237`; US "User Guild Settings Flags" |
| N65 | Guild settings flags `OPT_IN_CHANNELS_OFF` (1<<13) and `OPT_IN_CHANNELS_ON` (1<<14) | dropped | Channels the user has not opted into are still listed. | `reduce.rs:226-237`; US |
| N66 | Channel override flags `UNREADS_ONLY_MENTIONS` (1<<9) and `UNREADS_ALL_MESSAGES` (1<<10) | dropped | The per-channel unread mode is ignored. | `reduce.rs:230-233`; US "Channel Override Flags" |
| N67 | Channel override flag `FAVORITED` (1<<11) | dropped | Not exposed. | `reduce.rs:230-233`; US |
| N68 | Channel override flag `OPT_IN_ENABLED` (1<<12) | dropped | Opt-in state is ignored (N65). | `reduce.rs:230-233`; US |
| N69 | Channel override flags `NEW_FORUM_THREADS_OFF` (1<<13) and `NEW_FORUM_THREADS_ON` (1<<14) | dropped | Forum and media parents always follow their head ID, whatever this setting says. | `reduce.rs:230-233`; US (whether a thread-only channel is marked unread when a thread is created) |
| N70 | Channel override `collapsed` | dropped | Not read. | `reduce.rs:230-233`; US |
| N71 | Native mute `end_time` parsing | limit | A timed mute whose `end_time` cannot be parsed stays muted indefinitely. A non-UTC offset is read as UTC. | `Mute::from_json` (`reduce.rs:244-250`) uses `snowflake::parse` (`crates/discord-client/src/snowflake.rs:22-41`), which reads fixed offsets `YYYY-MM-DD[THH:MM[:SS]]` and ignores fractions and UTC offsets. An absent or unparseable `end_time` gives `Mute(None)`, which is active forever (`reduce.rs:252-254`). US "Mute Config Structure" (`end_time` optional, nullable ISO 8601) |
| N72 | Worker mute `end_time` parsing | limit | Offsets are honored here. A string `Date` cannot parse gives NaN, which never compares as later, so the mute counts as expired. That is the opposite of the native result for the same input (N71). | `cloudflare/src/unread.rs:91-101`: a JavaScript `Date` of `end_time`, compared in milliseconds with `Date::now()`; no `end_time` means muted |
| N73 | Mute config `selected_time_window` | dropped | Not read. | `reduce.rs:244-250`; `unread.rs:91-101`; US (seconds, or -1 for indefinite) |
| N74 | Category and parent mute inheritance | limit | Covers thread → channel → category → guild. A `parent_id` cycle in malformed data never ends in the native walk. The Worker stops after 32 hops. | Native: unbounded `while` walk over `parent_id` (`reduce.rs:737-747`). Worker: at most 32 hops (`cloudflare/src/unread.rs:149-166`) |
| N75 | Thread member mute (`muted`, `mute_config` on the thread member) | missing | A thread the user muted is reported as unmuted unless its parent, category or guild is muted. | `add_guild` and `add_channel` ignore the thread `member` object (`reduce.rs:810-812`, `826-854`); `THREAD_MEMBER_UPDATE` falls to `reduce.rs:484`; CH "Thread Member Structure"; GE "Thread Member Update" |
| N76 | Thread member flags `HAS_INTERACTED` (1<<0), `ALL_MESSAGES` (1<<1), `ONLY_MENTIONS` (1<<2), `NO_MESSAGES` (1<<3) | missing | The per-thread notification level is ignored. | As N75; CH "Thread Member Flags" |
| N77 | `muted` frozen when a scope is stated (store) | partial | In `discord_inbox`, a timed mute that has expired stays muted, and its channel stays hidden, until a guild, channel, role, settings or member event, or READY, restates the scope. The native `discord_unread` recomputes with the current time (`crates/discord-client/src/gateway/live.rs:91-93`). | `scope()` computes `muted` at dispatch time (`reduce.rs:590`); `store.rs:812` stores it; `read.rs:688` filters on the stored value; only a later `Op::Scope` restates it |
| N78 | Guild mute overrides every channel | limit | A guild mute marks every channel muted. Channels with mentions still show (`reduce.rs:501-502`, `read.rs:687-688`, `unread.rs:144`). | `reduce.rs:734-736`; `cloudflare/src/unread.rs:146-148` |
| N79 | `USER_GUILD_SETTINGS_UPDATE` replaces the guild's settings | limit | Correct for a full object. A partial object would reset every missing field to false or empty. | `reduce.rs:420-425` (`Settings::from_json(data)` replaces them whole); GE "User Guild Settings Update" (payload is a user guild settings object; the docs do not say whether it can be partial) |

## 5.5. Visibility by channel type and access

**Closes when** — Visibility follows channel type, overwrites, thread membership and archived state.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| N80 | `discord_unread` ignores access | present-mismatch | Channels the account cannot see are still listed whenever a read state with an older ack exists. | `State::unread` (`reduce.rs:495-523`) never calls `access()`; `cloudflare/src/unread.rs:133-203` checks no permission; RS "Deleting Read States" |
| N81 | `discord_inbox` channel rows need `VIEW_CHANNEL` only | partial | A channel with `VIEW_CHANNEL` but without `READ_MESSAGE_HISTORY` is listed as unread. | `store.rs:260` (`s.visible = 1`); `read.rs:725` (`grants.view`); `history` is required only for mention rows (`read.rs:732`, `store.rs:283`) |
| N82 | Guild with no known roles | limit | Every channel of such a guild is withheld from `discord_inbox`. `discord_unread` still lists them (N80). | `reduce.rs:634` (`filter(!roles.is_empty())?` gives `None`); `store.rs:792-796` stores unknown access with session 0 |
| N83 | Voice (2) and stage (13) text chat need `CONNECT` | limit | Without `CONNECT`, text-in-voice and stage chat are hidden from `discord_inbox`, and their cached messages are purged on access loss (`store.rs:797-803`). | `reduce.rs:657-662`; `crates/discord-client/src/inbox/perms.rs:16` |
| N84 | Thread access uses the parent's overwrites | limit | Private-thread membership is not checked. A private thread the user is not in counts as viewable whenever its parent is. | `reduce.rs:644-655`; a thread with an unknown parent gets `None` access (`reduce.rs:649`) |
| N85 | Thread membership (joined or not) | missing | Unread state takes no account of whether the user joined the thread. | `THREAD_CREATE` adds any thread (`reduce.rs:352-357`); `THREAD_LIST_SYNC.members` is ignored (`reduce.rs:359-365`); `THREAD_MEMBERS_UPDATE` falls to `reduce.rs:484`; GE "Thread List Sync", "Thread Members Update" (`added_members?`, `removed_member_ids?`); CH (`member` is present only if the user joined) |
| N86 | `thread_metadata.archived` and `locked` | dropped | An archived thread whose head is newer than its ack still appears as unread. | `add_channel` (`reduce.rs:826-854`); CH "Thread Metadata" |
| N87 | Forum (15) and media (16) parents | limit | Parent unread follows the newest post ID. The new-thread settings (N69) and the self-post ack (N54) are not applied. | `crates/discord-client/src/model.rs:131-143` maps them to `forum` and `media`; they are handled like any channel through `last_message_id` (`reduce.rs:836-839`) |
| N88 | Announcement (5), directory (14), lobby (17), ephemeral DM (18) | limit | No type-specific unread rules. Types 14, 17 and 18 are `other` in guilds. Without a guild, every type except 3 is reported as `dm`. | `model.rs:131-143` (5 maps to `announcement`, anything unlisted to `other`); `reduce.rs:582-586`; CH "Channel Type" |
| N89 | Categories | limit | Categories are never inbox rows. They matter only for mute inheritance. They can still appear in `discord_unread` if a read state exists, because `State::unread` does not filter by type (`reduce.rs:495-503`). | `scope()` returns `None` for type 4 (`reduce.rs:571-573`); `CATEGORY` = 4 (`reduce.rs:21`) |
| N90 | Channel `flags` (CH: `GUILD_FEED_REMOVED` 1<<0, `PINNED` 1<<1, `ACTIVE_CHANNELS_REMOVED` 1<<2, `REQUIRE_TAG` 1<<4, `IS_SPAM` 1<<5, `IS_GUILD_RESOURCE_CHANNEL` 1<<7, `CLYDE_AI` 1<<8, `IS_SCHEDULED_FOR_DELETION` 1<<9, `SUMMARIES_DISABLED` 1<<11, `IS_ROLE_SUBSCRIPTION_TEMPLATE_PREVIEW_CHANNEL` 1<<13, `IS_BROADCASTING` 1<<14, `HIDE_MEDIA_DOWNLOAD_OPTIONS` 1<<15, `IS_JOIN_REQUEST_INTERVIEW_CHANNEL` 1<<16, `OBFUSCATED` 1<<17, `IS_MODERATOR_REPORT_CHANNEL` 1<<19, `IS_SPOILER_CHANNEL` 1<<21) | dropped | Spam-flagged channels, channels scheduled for deletion and pinned channels are treated like any other. | `add_channel` never reads `flags` (`reduce.rs:826-854`); CH "Channel Flags" |
| N91 | Channel `nsfw` | dropped | NSFW channels are listed with no marker. | `reduce.rs:826-854`; CH "Channel Fields" |
| N92 | Guild `nsfw_level` (0 DEFAULT, 1 EXPLICIT, 2 SAFE, 3 AGE_RESTRICTED) and the deprecated `nsfw` | dropped | Not read. | `add_guild` (`reduce.rs:793-813`); GD |
| N93 | Search sends `include_nsfw=true` | limit | Search results include NSFW channels, with no gate or marker. | `read.rs:412-415` |
| N94 | Guild unavailable at READY | partial | Scopes of that guild cached in an earlier session keep the old session number and are withheld (`tracker.rs:42-44`). Nothing says why. | `from_ready` calls `add_guild` for every guild (`reduce.rs:691-700`). An unavailable stub has no channels, and no `ScopeUncertain` op is emitted. GE "Ready" (for users, guilds in an outage or geo-restricted are sent unavailable) |
| N95 | `GUILD_DELETE` with `unavailable: true` | partial | `discord_inbox` hides the guild, while `discord_unread` keeps listing it. The two outputs disagree during an outage. | `reduce.rs:386-389` returns `ScopeUncertain` and keeps the channels and read states in memory; `store.rs:684-689` sets `session = 0` |
| N96 | `GUILD_DELETE.geo_restricted`, `name`, `icon` | dropped | A geo-restriction looks the same as an outage. | `reduce.rs:384-401`; GE "Guild Delete" (`name` and `icon` are present only when `geo_restricted`) |
| N97 | `READY_SUPPLEMENTAL` (`merged_members`, `merged_presences`, `guilds`, `lazy_private_channels`) | missing | Private channels delivered only in `lazy_private_channels` never get a `ChannelInfo`. They are missing from `discord_unread` until a `MESSAGE_CREATE` or `CHANNEL_CREATE` arrives, and missing from the Worker snapshot entirely. | `READY_SUPPLEMENTAL` occurs nowhere in `inbox/` or `gateway/` and falls to `reduce.rs:484`; `PRIORITIZED_READY_PAYLOAD` (1<<5) is requested (`gateway/mod.rs:36`); GE "Ready Supplemental" (fields it carries are omitted from READY) |

## 5.6. DMs, message requests and relationships

**Closes when** — DMs, message requests and relationships are classified as Discord classifies them.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| N98 | DM `is_message_request` and `is_message_request_timestamp` | dropped | Message requests are listed as ordinary DMs. Every message in them raises `mention_count` (`reduce.rs:770`). | `reduce.rs:701-706`, `826-854`; CH "Channel Fields" |
| N99 | DM `is_spam` | dropped | Spam requests are listed and counted like normal DMs. | As N98; CH |
| N100 | DM `safety_warnings` (`id`, `type` 1–4, `expiry`, `dismiss_timestamp`) | dropped | Not exposed. | As N98; CH |
| N101 | `user_ignored` (ignored users) | missing | Messages from ignored users raise `mention_count` and appear as mentions. | `reduce.rs:679-683` reads only `type`; `RELATIONSHIP_UPDATE` falls to `reduce.rs:484`; RL; GE "Relationship Update" (`user_ignored`); RS ("not blocked or ignored") |
| N102 | Relationship type 2 `BLOCKED` | limit | Blocked authors are excluded from counting (N40). | `reduce.rs:17-18`, `435-440`, `679-683`; RL "Relationship Type" |
| N103 | `RELATIONSHIP_ADD` with another type for an ID that was blocked | partial | If a block becomes another relationship through `RELATIONSHIP_ADD`, the user stays in the blocked set and their pings stay uncounted until READY. | `reduce.rs:435-440` only inserts on BLOCKED and never removes on another type; GE "Relationship Update" (not sent on a type change; `RELATIONSHIP_ADD` is used instead) |
| N104 | `stranger_request`, `is_spam_request` | dropped | Not read. | `reduce.rs:679-683`; RL; GE "Relationship Update" |
| N105 | Relationship-driven notification-center badge (incoming request +1; accepted or removed request −1) | missing | Friend-request badges are not tracked (N3). | `reduce.rs:435-444`; RS "User Read State Automations" |
| N106 | Group DM first seen through `MESSAGE_CREATE` | limit | Such a group DM is reported as `dm` and named `@author` (`reduce.rs:880`). It keeps that name until a `CHANNEL_UPDATE` arrives. | `reduce.rs:887` (`kind = 1`), `reduce.rs:582-584`; `read.rs:755-760` |
| N107 | DMs listed with any activity, read or not | limit | `discord_inbox` includes fully read DMs (`unread: false`). `discord_unread` lists only DMs whose head is newer than the ack. | `store.rs:260-261` (`s.guild_id IS NULL OR ...`); `State::unread` requires a newer head (`reduce.rs:503`) |
| N108 | DMs and channels with no messages | limit | A scope whose head is 0 never appears in `discord_inbox`. | `store.rs:260` and `264` (`s.last_message_id > ?3` bound to 0) |
| N109 | "For You" inbox (`content-inventory`, `feature=inbox`) | missing | `discord_inbox` is built only from channel scopes, read states and mention rows. | trace `GET v9 /content-inventory/users/@me` (queries `feature=inbox`, `for_game_profile=false`; response `entries[content, rank]`, `unranked_game_entries`, `entries_hash`, `expired_at`, `refresh_stale_inbox_after_ms`, `refresh_token`, `wait_ms_until_next_fetch`) |

## 5.7. Output semantics and ordering

**Closes when** — Output ordering and filtering match the documented order, with no silent truncation.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| N110 | Unread is a single comparison of IDs | limit | Unread means `channel.last_message_id > last_acked_id`. Pins (N10), badge types (N1) and notification levels (N56) play no part. | `reduce.rs:503`; `read.rs:747`; `store.rs:261`; `cloudflare/src/unread.rs:140`; RS "How Unreads Work" |
| N111 | `discord_unread` ordering | limit | Ordered by mention count first, not by recency. | `reduce.rs:519-521` (`mentions` descending, then `last_message_id` descending); `cloudflare/src/unread.rs:204` (the same) |
| N112 | `discord_inbox` ordering | limit | Ordered by recency. The two tools order the same account differently. | `read.rs:706-712` (`activity` descending, then rank Mention 0 < Dm 1 < GroupDm 2 < Channel 3, then channel ID, then message ID); `read.rs:87-95` |
| N113 | Channel and mention rows for the same channel | limit | A channel with mentions appears once as a channel row and once for each cached mention. | `read.rs:686-705` |
| N114 | Muted filter applied after the SQL `LIMIT` | partial | Muted rows use up the 500-row window. With `include_muted=false`, an unmuted unread channel outside the 500 newest scopes is never listed. | `store.rs:262` (`LIMIT ?2`, with `MANIFEST_ROWS` passed at `read.rs:686`), then `read.rs:688` drops muted rows |
| N115 | Mention rows need a cached, complete body and history access | limit | Mentions counted in `mention_count` but never seen through the gateway or preload produce no mention row. Neither does a mention whose stored body is partial. | `store.rs:280-284` (JOIN `message`, `history = 1`, `deleted = 0`); `hydrate` drops the row when `store.message` returns nothing, which requires `partial = 0` (`read.rs:730-734`, `store.rs:292-299`) |
| N116 | Preloaded mention rows ignore read state and suppression | present-mismatch | `discord_inbox` mention rows include read mentions and suppressed `@everyone` or role pings. Those are not counted in `mention_count` (N45, N46). | Preload fetches `/users/@me/mentions` with `roles=true` and `everyone=true` (`read.rs:554-559`) and inserts every hit as a mention row (`read.rs:568-571`, `store.rs:420-424`), whatever the read state, `suppress_everyone` or `suppress_roles` |
| N117 | `coverage.state = complete` after preload | present-mismatch | The inbox reports complete coverage when at most 25 recent mentions were fetched. | `read.rs:186-191` (complete when `preloaded`); `preloaded` is set after one HTTP 200 page of `/users/@me/mentions` with `limit=25` (`read.rs:559-573`) and reset on each new session (`tracker.rs:162`) |
| N118 | Preload mention query | limit | Only the 25 newest mentions across all guilds are backfilled. | `read.rs:554-559` (`limit=25`, `roles=true`, `everyone=true`, no `guild_id`) |
| N119 | Preload targets | limit | Unread guild channels without mentions are never preloaded. Their preview stays null until history is opened. | `store.rs:376-389` (unread DMs, and guild channels with `mention_count > 0`, requiring `visible = 1` and `history = 1`, newest first); channels whose coverage already reaches the head are skipped (`read.rs:579-582`) |
| N120 | Preview truncation | limit | Longer content is cut in inbox rows. | `read.rs:763-772` (first 120 characters, then `...`, formatted `author: text`) |
| N121 | `muted` in `discord_unread` output | dropped | With `include_muted=true`, callers cannot tell muted rows from unmuted ones. | `Unread` has no `muted` field (`reduce.rs:268-281`); `cloudflare/src/unread.rs:192` |
| N122 | Worker `discord_unread` requires `read_state` in READY | limit | The Worker fails outright where the native tool would return an empty list. | `cloudflare/src/unread.rs:18-20` returns an error when `read_state` is neither an array nor has `entries`; the native reducer has no such check (`reduce.rs:707`) |

## 5.8. Inbox constants and limits

**Closes when** — Every constant is Discord's documented value or a named, justified deviation.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| N123 | `DEFAULT_PAGE` = 25 | limit | Default page size for inbox and history. | `crates/discord-client/src/inbox/model.rs:12` |
| N124 | `MAX_PAGE` = 100, and `page_size` clamps to 1..=100 | limit | 0 becomes 1, and anything over 100 becomes 100. | `model.rs:13`, `model.rs:20-22` |
| N125 | `SEARCH_PAGE` = 25 | limit | Hits per search call, the cursor offset step, and the cap on cached fallback hits. | `model.rs:15`; `read.rs:413`, `read.rs:519-521`, `read.rs:469` |
| N126 | `MAX_SEARCH_OFFSET` = 9975 | limit | No search cursor is issued past offset 9975. | `model.rs:17`; `read.rs:521` |
| N127 | Search fingerprint = the first 32 hex characters of a SHA-256 | limit | The key that binds cursors and coverage. | `model.rs:83-84` |
| N128 | `CURSOR_TTL_MS` = 15 min | limit | Inbox, history and search cursors expire 15 minutes after they are issued. | `read.rs:29`, `read.rs:787` |
| N129 | `CURSOR_HORIZON_MS` = 24 h | limit | Expired cursors are deleted once they are 24 h older than a newly issued one. | `store.rs:147`, `store.rs:453-456` |
| N130 | `MANIFEST_ROWS` = 500 | limit | At most 500 scope rows are queried, and the merged manifest is cut to 500. | `read.rs:31`, `read.rs:686`, `read.rs:713` |
| N131 | `MENTION_ROWS` = 50 | limit | At most 50 mention rows per manifest, which N130 can cut further. | `read.rs:32`, `read.rs:698` |
| N132 | `PRELOAD_CHANNELS` = 8 | limit | At most 8 channels are preloaded per READY. | `read.rs:34`, `read.rs:575` |
| N133 | Preload history page = 25 | limit | The newest 25 messages of each preloaded channel. | `read.rs:585` |
| N134 | Preload mentions `limit` = 25 | limit | See N118. | `read.rs:555` |
| N135 | Native `PRELOAD_PAUSE` = 300 ms | limit | A pause before each preload history request. | `crates/discord-client/src/api/inbox.rs:29`, `api/inbox.rs:63-65`; `read.rs:583` |
| N136 | Worker `PRELOAD_PAUSE` = 300 ms | limit | The same pause in the Durable Object. | `cloudflare/src/inbox.rs:44`, `cloudflare/src/inbox.rs:417-419` |
| N137 | Worker `ACTIVE_WINDOW_MS` = 10 min | limit | The Worker gateway closes 10 minutes after the last request. Unread and mention state then stop updating until the next request. | `cloudflare/src/inbox.rs:43`, `inbox.rs:331-333`, `inbox.rs:445-447` |
| N138 | Worker `RECOVERY` alarm = 60 s | limit | Sync health is checked every 60 s while the window is open. | `cloudflare/src/inbox.rs:46`, `inbox.rs:199`, `inbox.rs:225` |
| N139 | Worker initial heartbeat interval = 41 250 ms | limit | Used until HELLO supplies the real interval. | `cloudflare/src/inbox.rs:442` |
| N140 | Native `READY_TIMEOUT` = 20 s | limit | The native `discord_unread` fails if READY has not been processed within 20 s. | `crates/discord-client/src/gateway/mod.rs:41`, `gateway/mod.rs:139-141`; `live.rs:63-68` |
| N141 | Worker `discord_unread` READY timeout = 20 s | limit | The same limit for the one-shot snapshot. | `cloudflare/src/unread.rs:11-17` |
| N142 | Worker `discord_unread` is a READY snapshot only | limit | No live counting. The blocked-author, role, everyone and own-message rules (N40–N55) never apply. Counts are as of READY. | `cloudflare/src/unread.rs:27-73` (returns at READY and closes the socket), `unread.rs:103-206` |
| N143 | Worker `discord_unread` `limit` default 30, max 1000 | limit | At most 1000 rows. | `cloudflare/src/unread.rs:22-23` |
| N144 | Native `discord_unread` `limit` default 30, no maximum | limit | Any limit is accepted, and 0 returns nothing. | `crates/discord-mcp-server/src/tools.rs:376`; `crates/discord-mcp-server/src/params.rs:127-133` |
| N145 | Worker read cache `TTL_MS` = 15 000 ms | limit | The Worker's `discord_unread` can return a snapshot up to 15 s old. | `cloudflare/src/cache.rs:9`, `cache.rs:72-79`, `cache.rs:86`; `discord_unread` goes through it (`cloudflare/src/discord.rs:38`) |
| N146 | Worker read cache `MAX_KEY_BYTES` = 16 KiB, `MAX_VALUE_BYTES` = 256 KiB, `MAX_ROWS` = 256 | limit | Larger results are not cached. Past 256 rows, the entries that expire soonest are evicted. | `cloudflare/src/cache.rs:10-12`, `cache.rs:59`, `cache.rs:85`, `cache.rs:92-95` |
| N147 | Search 202 default retry = 5 s | limit | `retry_after_ms` is 5000 when Discord gives no delay for an indexing response. | `read.rs:474` |
| N148 | Reply `MAX_CONTENT_CHARS` = 2000 and `MAX_REQUEST_ID_CHARS` = 64 | limit | Input bounds for inbox replies. | `crates/discord-client/src/api/inbox.rs:30-31`, `api/inbox.rs:128-140` |
| N149 | Reply `allowed_mentions` = `{"parse": ["users"], "replied_user": false}` | limit | Inbox replies never ping the replied-to author, roles or everyone. | `api/inbox.rs:225` |
| N150 | Store `SCHEMA_VERSION` = 1 | limit | A database with a newer schema is refused. | `store.rs:20`, `store.rs:166-171` |
| N151 | Session 0 means unverified | limit | Rows stated with unknown access, or in an unavailable guild, are withheld until a live session restates them. | `store.rs:792-796`, `store.rs:684-689`; `crates/discord-client/src/inbox/tracker.rs:42-44` |
| N152 | Reducer constants `BLOCKED` = 2, `RECIPIENT_REMOVE` = 2, `CATEGORY` = 4; thread types 10..=12 | limit | Match the RL, RS and CH values. | `reduce.rs:17-21`, `reduce.rs:950-952` |
| N153 | Permission bits `ADMINISTRATOR` 1<<3, `VIEW_CHANNEL` 1<<10, `SEND_MESSAGES` 1<<11, `READ_MESSAGE_HISTORY` 1<<16, `CONNECT` 1<<20, `SEND_MESSAGES_IN_THREADS` 1<<38; overwrite `ROLE` = 0 | limit | The only permissions that affect visibility (N81, N83). | `crates/discord-client/src/inbox/perms.rs:12-21` |

