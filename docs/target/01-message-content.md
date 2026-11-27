## 1. Message content the SDK drops or flattens

Scope: this section compares the Discord message object (https://docs.discord.food/resources/message), the extra gateway message fields (https://docs.discord.food/topics/gateway-events, "Message Object Extra Fields") and the message-formatting tokens (https://docs.discord.food/reference, "Message Formatting") with what a tool caller actually receives. Almost every message surface goes through `impl From<&Value> for Message` in `crates/discord-client/src/model.rs:204-247`. That includes native REST history, search, pins, recent mentions, send and edit (`crates/discord-client/src/api/rest.rs:126,138,166,173,218,273`), the Worker's history, search, pins and mentions (`cloudflare/src/discord.rs:142,194,211,242`, which imports the same model through `pub(crate) use discord_client as model` at `cloudflare/src/discord.rs:8`), inbox history (`crates/discord-client/src/inbox/model.rs:307-316`), inbox search hits, context and cache hits (`crates/discord-client/src/inbox/read.rs:479,514,516`), and inbox previews (`crates/discord-client/src/inbox/read.rs:763-772`). Thread and forum previews use the private helper `readable_content` through `Thread::new` (`crates/discord-client/src/model.rs:292-306`). The one exception is the Worker-only `discord_get_message` tool, which returns the raw Discord JSON (`cloudflare/src/discord.rs:23-28`). The output `Message` struct has 15 fields: `id, channel_id, guild_id, author, author_id, timestamp, content, edited, reply_to, reply_preview, forwarded, pinned, attachments, embeds, reactions` (`crates/discord-client/src/model.rs:171-202`). The inbox store keeps the raw JSON body (`crates/discord-client/src/inbox/store.rs:48-56,872-883`), so most fields below are lost when a stored row is read back through `Message::from`, not when it is written. Status values: **dropped** (never read), **partial** (read in part or lossily), **missing** (an event or capability is not handled), **limit** (a fixed constant or format choice), **present-violation** (output or documentation that misstates what the message is).

### 1a. Top-level message fields

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M1 | `type` (message type integer) | dropped | Never read in `crates/discord-client/src/model.rs:204-247`. Read only to skip RECIPIENT_REMOVE (`const RECIPIENT_REMOVE: u64 = 2`, `crates/discord-client/src/inbox/reduce.rs:20`) in DM mention counting (`crates/discord-client/src/inbox/reduce.rs:770`). https://docs.discord.food/resources/message#message-type | Callers cannot tell a normal message from any system message. Per-value effects are in table 1b. |
| M2 | `flags` (message flags bitfield) | dropped | Not read in `crates/discord-client/src/model.rs:204-247`. The only `"flags"` strings in the crates are the outgoing `"flags": 0` in send bodies (`crates/discord-client/src/api/rest.rs:201`, `crates/discord-client/src/api/inbox.rs:219`). https://docs.discord.food/resources/message#message-flags | Every flag bit is lost. Per-bit effects are in table 1c. |
| M3 | `guild_id` on REST history and search hits | partial | Read from the body (`crates/discord-client/src/model.rs:215`). The trace response keys for `GET v9 /channels/{id}/messages` and for each hit of `GET v9 /guilds/{id}/messages/search` contain no `guild_id` (trace `app-api.json`). The field is documented as a gateway extra (https://docs.discord.food/topics/gateway-events, Message Object Extra Fields). | `guild_id` is omitted (`skip_serializing_if`, `crates/discord-client/src/model.rs:175-176`) on REST history and search output for guild channels, and on inbox rows stored from those pages, so guild and DM messages look the same there. |
| M4 | `channel_type` (gateway extra) | dropped | Not read in `crates/discord-client/src/model.rs:204-247`. https://docs.discord.food/topics/gateway-events (Message Object Extra Fields) | The kind of channel a live message came from is not exposed. |
| M5 | `member` (gateway extra: the author's partial guild member) | dropped | Grep finds no `"member"` read anywhere in `crates/*/src` or `cloudflare/src`. https://docs.discord.food/topics/gateway-events (Message Object Extra Fields) | The author's guild nickname, roles, guild avatar and timeout state are lost (table 1d). |
| M6 | `metadata` (gateway extra, map of up to 25 keys, 1024 chars per key and value) | dropped | Grep finds no `metadata` read on messages (the three hits are `thread_metadata` at `crates/discord-client/src/model.rs:300` and two unrelated Worker strings at `cloudflare/src/protocol.rs:40` and `cloudflare/src/modern.rs:35`). https://docs.discord.food/topics/gateway-events | Custom message metadata is lost. |
| M7 | `moderation_metadata` (map of up to 5 keys, 2000 chars per key and value) | dropped | Not read in `crates/discord-client/src/model.rs:204-247`. https://docs.discord.food/topics/gateway-events and https://docs.discord.food/resources/message (Partial Message Structure) | Moderation metadata is lost. |
| M8 | `lobby_id` | dropped | Not read (`crates/discord-client/src/model.rs:204-247`). https://docs.discord.food/resources/message | Lobby messages lose the lobby reference. |
| M9 | `tts` | dropped | Not read in `crates/discord-client/src/model.rs:204-247`. Present in the trace keys of `GET v9 /channels/{id}/messages`. | Text-to-speech messages cannot be told apart. |
| M10 | `mention_everyone` | dropped | Not a `Message` field (`crates/discord-client/src/model.rs:171-202`). Read only for mention counting (`crates/discord-client/src/inbox/reduce.rs:773-774`). | Callers see literal `@everyone` or `@here` text but cannot tell whether it actually pinged, for example when the author lacked MENTION_EVERYONE. |
| M11 | `mentions` (array of partial users) | partial | Used only to rewrite `<@id>` and `<@!id>` into `@username` (`crates/discord-client/src/model.rs:252-257`). Not returned as a list. | There is no structured list of mentioned user IDs, and the rewritten text no longer carries the ID. |
| M12 | `mentions[].member` (gateway: each mention's guild member) | dropped | `crates/discord-client/src/model.rs:253` reads only `id` and `username`. https://docs.discord.food/topics/gateway-events | Nicknames of mentioned users are lost. |
| M13 | `mentions[].global_name` | dropped | `crates/discord-client/src/model.rs:253` reads only `username`. | A mention shows the account name, not the display name used for `author` (`crates/discord-client/src/model.rs:216-219`). |
| M14 | `mention_roles` (array of role IDs) | dropped | Not a `Message` field. Read only for mention counting (`crates/discord-client/src/inbox/reduce.rs:776-779`). | There is no structured list of mentioned role IDs. |
| M15 | `mention_channels` (partial channels; only on crossposted messages) | dropped | Grep finds no `mention_channels` in the repo. Docs: "Only crossposted messages (via Channel Following) currently include mention_channels at all" (https://docs.discord.food/resources/message). | Channel mentions in crossposts point at channels in another guild and stay unnamed (see M286). |
| M16 | `nonce` | dropped | Not a `Message` field. Used internally only to confirm the account's own inbox replies (`crates/discord-client/src/inbox/reduce.rs:917`, `crates/discord-client/src/inbox/store.rs:741-749`). | Not exposed. |
| M17 | `webhook_id` | dropped | Grep finds no `webhook_id` in `crates/*/src`, `cloudflare/src` or `src`. Docs: webhook authors "may not be a valid user ... you can recognize this by checking for the webhook_id key" (https://docs.discord.food/resources/message). | Webhook posts look like posts from a user named after the webhook. |
| M18 | `application_id` | dropped | Grep finds no `application_id` in the repo source. https://docs.discord.food/resources/message | The app behind an interaction response or OAuth2 message is unknown. |
| M19 | `application` (integration application of a rich presence activity) | dropped | Grep finds no `"application"` read. https://docs.discord.food/resources/message | The activity app's name and icon are lost. |
| M20 | `activity.type` | dropped | Grep finds no `"activity"` read. https://docs.discord.food/resources/message (Message Activity Structure) | Join, spectate, listen and watch invites are not identified as invites. |
| M21 | `activity.party_id` | dropped | Same as M20. | The activity party is lost. |
| M22 | `activity.name_override` / `activity.icon_override` | dropped | Same as M20. Both are receive-only per the docs. | The overridden invite name and image are lost. |
| M23 | `message_reference.message_id` | partial | Copied to `reply_to` only when the message is not a forward (`.filter(\|_\| !forwarded)`, `crates/discord-client/src/model.rs:224-226`), regardless of `type`. | For forwards the source message ID is discarded. For other reference kinds it is labelled a reply (M82, M97, M122, M145). |
| M24 | `message_reference.channel_id` | dropped | Only `message_id` is read (`crates/discord-client/src/model.rs:224`). The trace shows `message_reference` keys `channel_id, guild_id, message_id, type`. Docs: `channel_id` "will always be present when receiving" (https://docs.discord.food/resources/message#message-reference-structure). | A reply to, forward of, crosspost of or thread-start from a message in another channel cannot be located. |
| M25 | `message_reference.guild_id` | dropped | Only `message_id` is read (`crates/discord-client/src/model.rs:224`). Trace key `GET v9 /channels/{id}/messages`. | The source guild of a forward or crosspost is unknown. |
| M26 | `message_reference.type` | dropped | Not read. Forward detection uses `message_snapshots[0].message` being an object instead (`crates/discord-client/src/model.rs:208-209`). Docs: "A forwarded message can be identified by looking at it's message_reference.type field" (https://docs.discord.food/resources/message). | A FORWARD (1) reference whose snapshot is missing or not an object is shown as a reply to `message_id` with empty content. |
| M27 | `referenced_message` present but `null` | dropped | `referenced.is_object()` is false for both `null` and absent (`crates/discord-client/src/model.rs:211,227`). Docs: "If the field exists but is null, the referenced message was deleted"; absent means "the backend did not attempt to fetch the message" (https://docs.discord.food/resources/message). | A reply to a deleted message cannot be told apart from a reply whose target was not fetched. Both show `reply_to` with no `reply_preview`. |
| M28 | `referenced_message.author` | partial | The preview uses `referenced["author"]["username"]` only (`crates/discord-client/src/model.rs:229`), while the message author is `"{global_name} (@{username})"` (`crates/discord-client/src/model.rs:216-219`). | The replied-to author is named in a different format from `author`. The display name, nickname and author ID are missing. |
| M29 | `referenced_message.content` | limit | `truncate(&readable_content(referenced), 200)` (`crates/discord-client/src/model.rs:228`). | Replied-to text over 200 Unicode scalar values is cut (see 1m). |
| M30 | `referenced_message.message_snapshots` (reply to a forward) | dropped | `readable_content(referenced)` reads `referenced["content"]` directly (`crates/discord-client/src/model.rs:228,251`) and never looks at the referenced message's snapshot. | A reply to a forwarded message gets the preview `username: ` with no text. |
| M31 | `referenced_message.attachments` / `embeds` / `components` / `poll` | dropped | Only `content`, `mentions` and `sticker_items` of the referenced message are used (`crates/discord-client/src/model.rs:250-265`). The trace's `referenced_message` keys include `attachments`, `components` and `embeds`. | A reply to an image-only, embed-only or Components V2 message shows an empty preview. |
| M32 | `referenced_message.edited_timestamp` / `timestamp` / `id` | dropped | Not read (`crates/discord-client/src/model.rs:227-230`). | When the replied-to message was sent or edited is lost. |
| M33 | `message_snapshots[1..]` | dropped | Only index `[0]` is read (`crates/discord-client/src/model.rs:208`). Docs: "Currently only 1 snapshot is supported" (https://docs.discord.food/resources/message). | Any further snapshots would be lost. |
| M34 | `message_snapshots[0].message.timestamp` | dropped | `timestamp` comes from the outer message (`crates/discord-client/src/model.rs:221`). | The original send time of forwarded content is lost. Only the forward time is shown. |
| M35 | `message_snapshots[0].message.edited_timestamp` | dropped | `edited` comes from the outer message (`crates/discord-client/src/model.rs:223`). | Whether the original was edited is lost. |
| M36 | `message_snapshots[0].message.type` | dropped | Not read (`crates/discord-client/src/model.rs:208-247`). https://docs.discord.food/resources/message (Snapshot Message Structure) | The type of the forwarded message is lost. |
| M37 | `message_snapshots[0].message.flags` | dropped | Not read (`crates/discord-client/src/model.rs:208-247`). | Forwarded voice messages and forwarded Components V2 messages cannot be identified. |
| M38 | `message_snapshots[0].message.components` | dropped | Not read. https://docs.discord.food/resources/message (Snapshot Message Structure) | Forwarded Components V2 text is lost and the forward reads as empty. |
| M39 | `message_snapshots[0].message.resolved` | dropped | Not read (`crates/discord-client/src/model.rs:208-247`). | Lost on forwards. |
| M40 | `message_snapshots[0].message.soundboard_sounds` | dropped | Not read (`crates/discord-client/src/model.rs:208-247`). | Lost on forwards. |
| M41 | `message_snapshots[0].message.mention_roles` | dropped | Not read. Role tokens in snapshot text are named only by the gateway resolver (M282). | No structured role list for forwards. |
| M42 | Outer `content` of a forward | dropped | When a snapshot exists, `body` is the snapshot and `content` is `readable_content(body)` (`crates/discord-client/src/model.rs:210,222`). The outer `content` is never read. | Any text on the outer forward message is lost. |
| M43 | Outer `attachments` and `embeds` of a forward | dropped | Taken from `body`, which is the snapshot (`crates/discord-client/src/model.rs:210,233-237`). | Any attachments and embeds on the outer forward message are lost. |
| M44 | `pinned` | partial | `v["pinned"] == true` on the outer message (`crates/discord-client/src/model.rs:232`). | When it was pinned is lost (M276). |
| M45 | `call.participants` | dropped | Grep finds no `"call"` read. https://docs.discord.food/resources/message (Message Call Structure) | CALL (type 3) messages lose who took part. |
| M46 | `call.ended_timestamp` | dropped | Same as M45. | Whether the call ended, and its duration, are lost. |
| M47 | `interaction` (deprecated partial message interaction: `id`, `type`, `name`, `user`) | dropped | Grep finds no `"interaction"` read. https://docs.discord.food/resources/message (Partial Message Interaction Structure) | The command name and invoking user on older payloads are lost. |
| M48 | `interaction_metadata.id` / `type` | dropped | Grep finds no `interaction_metadata` in the repo. https://docs.discord.food/resources/message (Message Interaction Structure) | The interaction kind is lost. |
| M49 | `interaction_metadata.user` | dropped | Same as M48. | The user who ran a command is lost. The author shown is the bot. |
| M50 | `interaction_metadata.name` | dropped | Same as M48. | The command name, including subcommands, is lost. |
| M51 | `interaction_metadata.command_type` | dropped | Same as M48. | Slash, user-context and message-context commands cannot be told apart. |
| M52 | `interaction_metadata.ephemerality_reason` | dropped | Same as M48. | Lost. |
| M53 | `interaction_metadata.authorizing_integration_owners` | dropped | Same as M48. | User-installed versus guild-installed context is lost. |
| M54 | `interaction_metadata.original_response_message_id` | dropped | Same as M48. | The link from a follow-up to the original response is lost. |
| M55 | `interaction_metadata.interacted_message_id` | dropped | Same as M48. | The message whose component was pressed is unknown. |
| M56 | `interaction_metadata.triggering_interaction_metadata` | dropped | Same as M48. | The command that opened a modal is unknown. |
| M57 | `interaction_metadata.target_user` | dropped | Same as M48. | The target of a user-context command is lost. |
| M58 | `interaction_metadata.target_message_id` | dropped | Same as M48. | The target of a message-context command is lost. |
| M59 | `resolved` (users, members, roles and channels referenced by the message) | dropped | Grep finds `resolved` only in comments unrelated to messages (`crates/discord-client/src/inbox/store.rs:1217`, `crates/discord-client/src/inbox/model.rs:71,342`). https://docs.discord.food/resources/message | Names that select menus and V2 text rely on are lost. |
| M60 | `thread` (the thread started from this message) | dropped | The only `"thread"` string is a channel-kind label (`crates/discord-client/src/model.rs:137`). https://docs.discord.food/resources/message | A thread's starter message does not reveal the thread's ID, name or message count. |
| M61 | `position` (a message's index inside a thread) | dropped | Not a `Message` field. Present in the trace's `GET v9 /channels/{id}/threads/search` `first_messages` keys. | A message's order inside a thread cannot be read directly. |
| M62 | `role_subscription_data` (`role_subscription_listing_id`, `tier_name`, `total_months_subscribed`, `is_renewal`) | dropped | Grep finds no `role_subscription` in the repo. https://docs.discord.food/resources/message (Message Role Subscription Structure) | ROLE_SUBSCRIPTION_PURCHASE (type 25) notices are empty. |
| M63 | `purchase_notification` (`type`, `guild_product_purchase.listing_id`, `guild_product_purchase.product_name`) | dropped | Grep finds no `purchase_notification`. https://docs.discord.food/resources/message | PURCHASE_NOTIFICATION (type 44) notices are empty. |
| M64 | `gift_info` (`emoji`, `sound.id`) | dropped | Grep finds no `gift_info`. https://docs.discord.food/resources/message | CUSTOM_GIFT (type 41) details are lost. |
| M65 | `components` | dropped | Grep finds no `components` in the repo source. https://docs.discord.food/resources/components | All components are lost (table 1g). |
| M66 | `sticker_items` | partial | Only `name` is rendered, as `[sticker: NAME]` (`crates/discord-client/src/model.rs:258-263`). | See table 1j. |
| M67 | `stickers` (full sticker objects) | dropped | Only `sticker_items` is iterated (`crates/discord-client/src/model.rs:258`). Grep finds no `"stickers"`. | Messages that carry only `stickers` show no sticker. |
| M68 | `poll` | dropped | Grep finds no `poll` in the repo source. https://docs.discord.food/resources/message#poll-object | All poll data is lost (table 1h). |
| M69 | `changelog_id` | dropped | Grep finds no `changelog`. https://docs.discord.food/resources/message | CHANGELOG (type 47) messages lose their changelog reference. |
| M70 | `soundboard_sounds` | dropped | Grep finds no `soundboard`. https://docs.discord.food/resources/message | Soundboard sounds on a message are lost. |
| M71 | `potions` (`used_by`, `type`, `emoji`, `created_at`) | dropped | Grep finds no `potions`. https://docs.discord.food/resources/message (Potion Structure) | Confetti potions are lost. |
| M72 | `shared_client_theme` (`colors` 1-5 items, `gradient_angle` 0-360, `base_mix` 0-100, `base_theme`) | dropped | Grep finds no `shared_client_theme`. https://docs.discord.food/resources/message (Shared Client Theme Structure) | A shared theme renders as empty content. |
| M73 | `edited_timestamp` | limit | Passed through as the raw ISO8601 string (`crates/discord-client/src/model.rs:223`). | Kept, but not reflected in `reply_preview` or inbox `preview`. |
| M74 | Worker `discord_get_message` output | present-violation | Returns the raw Discord JSON with no `Message::from` (`cloudflare/src/discord.rs:23-28`), under output schema `{"type":"object"}` (`cloudflare/src/protocol.rs:39-43`). | On the Worker, this one tool returns every field in this section unflattened and with no mention naming, while every other message tool returns the 15-field `Message`. |
| M75 | Native single-message read | missing | The native tool list has no `discord_get_message` (`async fn discord_*` entries in `crates/discord-mcp-server/src/tools.rs:102-596`). | The native surface has no tool that returns a full message body. |

### 1b. Message `type` values (none exposed; `type` is never read in `crates/discord-client/src/model.rs:204-247`; values and rendered text from https://docs.discord.food/resources/message#message-type)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M76 | 0 DEFAULT | dropped | as table header | Cannot be told from system types that carry `content`. |
| M77 | 1 RECIPIENT_ADD | dropped | as table header. Rendered as "{author} added {mentions[0]} ...". `mentions` is not output (M11). | An empty message from the adder. Who was added is lost. |
| M78 | 2 RECIPIENT_REMOVE | dropped | as table header. Only used to skip DM mention counting (`crates/discord-client/src/inbox/reduce.rs:770`). | An empty message. Who left or was removed is lost. |
| M79 | 3 CALL | dropped | as table header. `call` is dropped (M45, M46). | An empty message. Missed versus ended call and duration are lost. |
| M80 | 4 CHANNEL_NAME_CHANGE | dropped | as table header. Rendered from `{content}` as the new name. | `content` is the bare new name. An empty `content` (custom name removed) reads as an empty message. |
| M81 | 5 CHANNEL_ICON_CHANGE | dropped | as table header | An empty message. |
| M82 | 6 CHANNEL_PINNED_MESSAGE | present-violation | as table header. Docs: pin messages "have message_id and channel_id" in `message_reference`. `reply_to` is set from `message_reference.message_id` for any type (`crates/discord-client/src/model.rs:224-226`). | Shown as an empty reply to the pinned message, not as a pin notice. |
| M83 | 7 USER_JOIN | dropped | as table header. Docs: the rendered text is chosen by `timestamp_ms % 13`. | An empty message from the joining user. |
| M84 | 8 PREMIUM_GUILD_SUBSCRIPTION | dropped | as table header. `{content}` is the boost count. | `content` is a bare number or empty, with no boost context. |
| M85 | 9 PREMIUM_GUILD_SUBSCRIPTION_TIER_1 | dropped | as table header | Same as M84. The "Level 1" part is lost. |
| M86 | 10 PREMIUM_GUILD_SUBSCRIPTION_TIER_2 | dropped | as table header | Same as M84, for Level 2. |
| M87 | 11 PREMIUM_GUILD_SUBSCRIPTION_TIER_3 | dropped | as table header | Same as M84, for Level 3. |
| M88 | 12 CHANNEL_FOLLOW_ADD | dropped | as table header. Docs: these carry only `channel_id` and `guild_id` in `message_reference`, so `reply_to` stays `None` (`crates/discord-client/src/model.rs:224-226`). Both IDs are dropped (M24, M25). | `content` is the bare followed-channel name. The followed channel's ID and guild are lost. |
| M89 | 13 GUILD_STREAM | dropped | as table header | Not identifiable as a stream notice. |
| M90 | 14 GUILD_DISCOVERY_DISQUALIFIED | dropped | as table header | An empty message. |
| M91 | 15 GUILD_DISCOVERY_REQUALIFIED | dropped | as table header | An empty message. |
| M92 | 16 GUILD_DISCOVERY_GRACE_PERIOD_INITIAL_WARNING | dropped | as table header | An empty message. |
| M93 | 17 GUILD_DISCOVERY_GRACE_PERIOD_FINAL_WARNING | dropped | as table header | An empty message. |
| M94 | 18 THREAD_CREATED | dropped | as table header. `{content}` is the thread name. Docs: `message_reference` carries only `channel_id` and `guild_id` of the new thread, which are dropped (M24, M25). | `content` is the bare thread name with no "started a thread" context and no thread ID. |
| M95 | 19 REPLY | partial | as table header. Reply-ness is inferred from `message_reference.message_id` (`crates/discord-client/src/model.rs:224-226`). | Cannot be told from types 6, 21, 46 and crossposts, which also set `reply_to`. |
| M96 | 20 CHAT_INPUT_COMMAND | dropped | as table header. `interaction_metadata` is dropped (M48-M58). | Shown as a plain bot message. The command and invoker are lost. |
| M97 | 21 THREAD_STARTER_MESSAGE | present-violation | as table header. Docs: these "will never have content, embeds, or attachments, mainly just the message_reference and referenced_message fields". | Shown as an empty reply whose preview is truncated to 200 chars (`crates/discord-client/src/model.rs:228`), not as the thread's opening post. The parent channel of the referenced message is dropped (M24). |
| M98 | 22 GUILD_INVITE_REMINDER | dropped | as table header | An empty message. |
| M99 | 23 CONTEXT_MENU_COMMAND | dropped | as table header. Gets `referenced_message` per docs, so it gets a `reply_preview`. | Shown as a bot reply. The command name and invoker are lost. |
| M100 | 24 AUTO_MODERATION_ACTION | partial | as table header. Docs: "Special embed rendered from embeds[0]". Only that embed's `title` and `description` survive (`crates/discord-client/src/model.rs:267-273`). | The rule name, channel, keyword and other AutoMod `fields` are lost (M215). |
| M101 | 25 ROLE_SUBSCRIPTION_PURCHASE | dropped | as table header. `role_subscription_data` is dropped (M62). | An empty message. |
| M102 | 26 INTERACTION_PREMIUM_UPSELL | dropped | as table header | Not identifiable. |
| M103 | 27 STAGE_START | dropped | as table header. `{content}` is the stage topic. | `content` is the bare topic with no "started" context. |
| M104 | 28 STAGE_END | dropped | as table header | `content` is the bare topic with no "ended" context. |
| M105 | 29 STAGE_SPEAKER | dropped | as table header | An empty message. |
| M106 | 30 STAGE_RAISE_HAND | dropped | as table header | An empty message. |
| M107 | 31 STAGE_TOPIC | dropped | as table header | `content` is the bare new topic. |
| M108 | 32 GUILD_APPLICATION_PREMIUM_SUBSCRIPTION | dropped | as table header. Rendered from `application`, which is dropped (M19). | An empty message. |
| M109 | 33 PRIVATE_CHANNEL_INTEGRATION_ADDED | dropped | as table header. Rendered from `application`. | An empty message. Which app was added is lost. |
| M110 | 34 PRIVATE_CHANNEL_INTEGRATION_REMOVED | dropped | as table header | An empty message. Which app was removed is lost. |
| M111 | 35 PREMIUM_REFERRAL | dropped | as table header | Not identifiable. |
| M112 | 36 GUILD_INCIDENT_ALERT_MODE_ENABLED | dropped | as table header. `{content}` is the end time. | `content` is a bare timestamp. |
| M113 | 37 GUILD_INCIDENT_ALERT_MODE_DISABLED | dropped | as table header | An empty message. |
| M114 | 38 GUILD_INCIDENT_REPORT_RAID | dropped | as table header | An empty message. |
| M115 | 39 GUILD_INCIDENT_REPORT_FALSE_ALARM | dropped | as table header | An empty message. |
| M116 | 40 GUILD_DEADCHAT_REVIVE_PROMPT | dropped | as table header | Not identifiable. |
| M117 | 41 CUSTOM_GIFT | dropped | as table header. Rendered from `embeds[0].url` and `gift_info`, both dropped (M205, M64). | The gift link and details are lost. |
| M118 | 42 GUILD_GAMING_STATS_PROMPT | dropped | as table header | Not identifiable. |
| M119 | 43 POLL | dropped | as table header. `poll` is dropped (M68). | A poll post reads as empty. |
| M120 | 44 PURCHASE_NOTIFICATION | dropped | as table header. Rendered from `purchase_notification.guild_product_purchase.product_name`. | An empty message. |
| M121 | 45 VOICE_HANGOUT_INVITE | dropped | as table header. Rendered from `embeds[0]`. | Only the embed title and description, if any, remain. |
| M122 | 46 POLL_RESULT | dropped | as table header. Docs: the data is only in a `poll_result` embed's `fields` (`poll_question_text`, `total_votes`, `victor_answer_id`, `victor_answer_text`, `victor_answer_emoji_id`, `victor_answer_emoji_name`, `victor_answer_emoji_animated`, `victor_answer_votes`) and "the message has a reference pointing to the original poll message". `embed_summary` returns `None` with no title or description (`crates/discord-client/src/model.rs:267-273`). | Shown as an empty reply to the poll message (`reply_to` set by `crates/discord-client/src/model.rs:224-226`). The winner and totals are lost. |
| M123 | 47 CHANGELOG | dropped | as table header. `changelog_id` is dropped (M69). | Not identifiable. |
| M124 | 48 NITRO_NOTIFICATION | dropped | as table header | Not identifiable. |
| M125 | 49 CHANNEL_LINKED_TO_LOBBY | dropped | as table header. `lobby_id` is dropped (M8). | Not identifiable. |
| M126 | 50 GIFTING_PROMPT | dropped | as table header | Not identifiable. |
| M127 | 51 IN_GAME_MESSAGE_NUX | dropped | as table header | Not identifiable. |
| M128 | 52 GUILD_JOIN_REQUEST_ACCEPT_NOTIFICATION | dropped | as table header. `{content}` is the guild name. | `content` is a bare guild name. That the request was approved is lost. |
| M129 | 53 GUILD_JOIN_REQUEST_REJECT_NOTIFICATION | dropped | as table header | Same as M128, for a rejection. |
| M130 | 54 GUILD_JOIN_REQUEST_WITHDRAWN_NOTIFICATION | dropped | as table header | Same as M128, for a withdrawal. |
| M131 | 55 HD_STREAMING_UPGRADED | dropped | as table header | An empty message. |
| M132 | 56 CHAT_WALLPAPER_SET | dropped | as table header | An empty message. The wallpaper name is lost. |
| M133 | 57 CHAT_WALLPAPER_REMOVE | dropped | as table header | An empty message. |
| M134 | 58 REPORT_TO_MOD_DELETED_MESSAGE | dropped | as table header | An empty message. The moderator action is lost. |
| M135 | 59 REPORT_TO_MOD_TIMEOUT_USER | dropped | as table header. Target is `mentions[0]`, which is not output (M11). | An empty message. Who was timed out is lost. |
| M136 | 60 REPORT_TO_MOD_KICK_USER | dropped | as table header | Same as M135, for a kick. |
| M137 | 61 REPORT_TO_MOD_BAN_USER | dropped | as table header | Same as M135, for a ban. |
| M138 | 62 REPORT_TO_MOD_CLOSED_REPORT | dropped | as table header | An empty message. |
| M139 | 63 EMOJI_ADDED | dropped | as table header | `content` is shown with no "added a new emoji" context. |
| M140 | 64 PREMIUM_GROUP_INVITE | dropped | as table header | Not identifiable. |
| M141 | 65 VOICE_SESSION | dropped | as table header | An empty message. |
| M142 | 66 GUILD_BOOST_UPSELL | dropped | as table header | Not identifiable. |
| M143 | 67 FRIEND_REQUEST_ACCEPTED | dropped | as table header | An empty message. |
| M144 | 68 MEDIA_MENTION_MESSAGE | dropped | as table header | Not identifiable. |
| M145 | Crossposted message (IS_CROSSPOST) | present-violation | Docs: crossposts' `message_reference` has "all three fields, with data of the original message" (https://docs.discord.food/resources/message). `reply_to` is set from `message_id` (`crates/discord-client/src/model.rs:224-226`). `referenced_message` is only returned for REPLY, THREAD_STARTER_MESSAGE and CONTEXT_MENU_COMMAND (same page). | A crosspost is shown as a reply to a message ID in another guild, with no preview and no way to locate it (M24, M25). |

### 1c. Message `flags` bits (none exposed; `flags` is never read, M2; bits from https://docs.discord.food/resources/message#message-flags)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M146 | `1<<0` CROSSPOSTED | dropped | as table header | Whether an announcement was published to followers is lost. |
| M147 | `1<<1` IS_CROSSPOST | dropped | as table header | A crosspost is not marked as coming from another guild (M145). |
| M148 | `1<<2` SUPPRESS_EMBEDS | dropped | as table header | Embeds the author hid are not marked. |
| M149 | `1<<3` SOURCE_MESSAGE_DELETED | dropped | as table header | A crosspost whose source was deleted is not marked. |
| M150 | `1<<4` URGENT | dropped | as table header | Urgent system messages are not marked. |
| M151 | `1<<5` HAS_THREAD | dropped | as table header. Docs: the thread has "the same ID as the message". | Callers cannot tell that a thread hangs off a message. |
| M152 | `1<<6` EPHEMERAL | dropped | as table header | "Only you can see this" messages are not marked. |
| M153 | `1<<7` LOADING | dropped | as table header | A "bot is thinking" placeholder reads as an empty message. |
| M154 | `1<<8` FAILED_TO_MENTION_SOME_ROLES_IN_THREAD | dropped | as table header | Lost. |
| M155 | `1<<9` GUILD_FEED_HIDDEN | dropped | as table header | Lost. |
| M156 | `1<<10` SHOULD_SHOW_LINK_NOT_DISCORD_WARNING | dropped | as table header. Docs: "contains a link that impersonates Discord". | The impersonation-link warning is not passed on. |
| M157 | `1<<12` SUPPRESS_NOTIFICATIONS (`@silent`) | dropped | as table header | Silent messages look the same as notifying ones. |
| M158 | `1<<13` IS_VOICE_MESSAGE | dropped | as table header. Attachment `duration_secs` and `waveform` are also dropped (M190, M191). | A voice message appears as a bare attachment URL. |
| M159 | `1<<14` HAS_SNAPSHOT | dropped | as table header. Forwards are inferred from the snapshot object (`crates/discord-client/src/model.rs:208-209`). | See M26. |
| M160 | `1<<15` IS_COMPONENTS_V2 | dropped | as table header. V2 text lives in TEXT_DISPLAY components (https://docs.discord.food/resources/components), which are dropped (M65). | V2 messages read as empty, and their inbox previews are `author: ` with no text (`crates/discord-client/src/inbox/read.rs:763-772`). |
| M161 | `1<<16` SENT_BY_SOCIAL_LAYER_INTEGRATION | dropped | as table header | Messages relayed from a game or app are not marked. |
| M162 | `1<<17` HIDDEN_SUSPENDED_USER | dropped | as table header | Messages hidden because the author is suspended are returned unmarked. |
| M163 | `1<<18` IS_FIRST_BOOSTER | dropped | as table header | Lost. |
| M164 | `1<<19` IS_GUILD_OFFICIAL | dropped | as table header | Official guild messages are not marked. |

### 1d. Author and member

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M165 | `author` rendering format | limit | `"{display_name} (@{username})"`, or `username` alone when there is no `global_name` (`crates/discord-client/src/model.rs:216-219`). `User::from` reads only `id`, `username` and `global_name` (as `display_name`) (`crates/discord-client/src/model.rs:12-28`). | One flattened string. The username has to be parsed back out of it. |
| M166 | `author.bot` | dropped | Grep finds no `"bot"` in the repo source. https://docs.discord.food/resources/user | Bot and app messages look the same as human ones. |
| M167 | `author.system` | dropped | Grep finds no `"system"`. https://docs.discord.food/resources/user | Official system messages are not marked. |
| M168 | `author.discriminator` | dropped | Not read (the only `discriminator` is a comment at `crates/discord-client/src/session/remote_auth.rs:93`). Present in the trace author keys. | Legacy `name#1234` tags of bots and webhooks are lost. |
| M169 | `author.avatar` | dropped | Not read (`crates/discord-client/src/model.rs:20-28`). Trace author keys. | Lost. |
| M170 | `author.banner` / `banner_color` / `accent_color` | dropped | Not read (`crates/discord-client/src/model.rs:20-28`). Trace author keys. | Lost. |
| M171 | `author.public_flags` / `author.flags` | dropped | Not read. Trace author keys. | Staff, verified-bot and other badges are lost. |
| M172 | `author.primary_guild` / `author.clan` | dropped | Not read. Trace author keys. | The author's server tag is lost. |
| M173 | `author.avatar_decoration_data` / `collectibles` / `display_name_styles` | dropped | Not read. Trace author keys. | Lost. |
| M174 | `member.nick` (author's guild nickname) | dropped | `member` is never read (M5). A `nick` field exists only on `FoundUser` (`crates/discord-client/src/inbox/reduce.rs:284-292`), filled from member search (`crates/discord-client/src/gateway/live.rs:132`). | The author is named by global name, not by the name shown in that guild. |
| M175 | `member.roles` | dropped | `member` is never read (M5). | The author's roles, and whether they are a moderator, are unknown. |
| M176 | `member.avatar` / `joined_at` / `communication_disabled_until` | dropped | `member` is never read (M5). | The guild avatar, join date and timeout state are lost. |
| M177 | Webhook author identity | dropped | `webhook_id` is never read (M17). Docs: messages sent by webhooks do not include `member` (https://docs.discord.food/topics/gateway-events). | A webhook named like a user cannot be told apart from that user except by `author_id`. |

### 1e. Attachments (only `url` is kept: `body["attachments"].items().map(|a| a["url"].string())`, `crates/discord-client/src/model.rs:233-236`; fields from https://docs.discord.food/resources/message#attachment-object)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M178 | `id` | dropped | as table header | Attachments cannot be referenced by ID. |
| M179 | `filename` (1-1024 chars) | dropped | as table header | The name is only recoverable from the URL path. |
| M180 | `title` | dropped | as table header | A title that differs from the file name, such as a clip title, is lost. |
| M181 | `uploaded_filename` | dropped | as table header | Lost. |
| M182 | `description` (alt text, max 1024 chars) | dropped | as table header | Image alt text is lost. |
| M183 | `content_type` | dropped | as table header | Whether a file is an image, video, audio or other must be guessed from the URL. |
| M184 | `size` | dropped | as table header | File size is lost. |
| M185 | `proxy_url` | dropped | as table header. Grep finds no `proxy_url`. | Only the CDN URL is given. |
| M186 | `height` / `width` | dropped | as table header | Image and video dimensions are lost. |
| M187 | `placeholder` / `placeholder_version` | dropped | as table header | Lost. |
| M188 | `content_scan_version` | dropped | as table header | Lost. |
| M189 | `ephemeral` | dropped | as table header | Attachments that are removed after a set time are not marked. |
| M190 | `duration_secs` (voice messages) | dropped | as table header | Voice-message length is lost. |
| M191 | `waveform` (voice messages) | dropped | as table header | Lost. |
| M192 | `flags` `1<<0` IS_CLIP / `is_clip` | dropped | as table header (Attachment Flags) | Stream clips are not marked. |
| M193 | `flags` `1<<1` IS_THUMBNAIL / `is_thumbnail` | dropped | as table header | Lost. |
| M194 | `flags` `1<<2` IS_REMIX / `is_remix` | dropped | as table header | Remixed images are not marked. |
| M195 | `flags` `1<<3` IS_SPOILER / `is_spoiler` (and the `SPOILER_` filename prefix) | dropped | as table header | Spoilered images are returned as plain URLs with no marker. |
| M196 | `flags` `1<<4` CONTAINS_EXPLICIT_MEDIA / `1<<6` CONTAINS_GORE_CONTENT / `1<<7` CONTAINS_SELF_HARM_CONTENT | dropped | as table header | Media Discord has flagged as sensitive is returned with no marker. |
| M197 | `flags` `1<<5` IS_ANIMATED | dropped | as table header | Animated images are not marked. |
| M198 | `clip_created_at` / `clip_participant_ids` / `clip_participants` (max 100) | dropped | as table header | Clip metadata is lost. |
| M199 | `application_id` / `application` (clip app) | dropped | as table header | The game a clip was taken in is lost. |
| M200 | Signed URL expiry | limit | Docs: attachment CDN URLs are "signed URLs with a preset expiry time" (https://docs.discord.food/reference, Signed Attachment URLs). The URL is returned as stored (`crates/discord-client/src/model.rs:235`), the store keeps bodies with no expiry (`crates/discord-client/src/inbox/store.rs:872-883`), and grep finds no attachment URL refresh call. | URLs returned from older inbox rows may have expired. |
| M201 | Attachments on a forward's outer message | dropped | `attachments` reads `body`, which is the snapshot when forwarded (`crates/discord-client/src/model.rs:210,233`). | See M43. |

### 1f. Embeds (`embed_summary` keeps `title` and `description` joined by `": "`, and returns `None` when both are absent: `crates/discord-client/src/model.rs:267-273`; fields from https://docs.discord.food/resources/message#embed-object)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M202 | Embed with no `title` and no `description` | dropped | `(!parts.is_empty()).then(...)` (`crates/discord-client/src/model.rs:272`). | Image-only, gifv, video-only, fields-only and `poll_result` embeds vanish from `embeds` entirely. |
| M203 | Title-only or description-only embed | limit | The two parts are filtered with `Value::as_str` and joined by `": "` (`crates/discord-client/src/model.rs:268-272`). | The output does not say which part it is, and a title plus description `"A: B"` looks the same as a title containing `": "`. |
| M204 | `type` (`rich`, `image`, `video`, `gifv`, `article`, `link`, `auto_moderation_message`, `auto_moderation_notification`, `poll_result`, `gift`, `post_preview`, `safety_policy_notice`, `safety_system_notification`, `age_verification_system_notification`, `application_news`) | dropped | as table header (Embed Type) | A link preview cannot be told from a bot card or a system embed. |
| M205 | `url` (max 2048 chars) | dropped | as table header | The link a preview points at is lost. |
| M206 | `timestamp` | dropped | as table header | Lost. |
| M207 | `color` | dropped | as table header | Lost. |
| M208 | `footer.text` (max 2048 chars) | dropped | as table header (Embed Footer Structure) | Footer text, often a source or time, is lost. |
| M209 | `footer.icon_url` / `footer.proxy_icon_url` | dropped | as table header | Lost. |
| M210 | `image.url` / `proxy_url` / `height` / `width` / `description` / `content_type` / `flags` / `placeholder` / `content_scan_metadata` | dropped | as table header (Embed Media Structure) | Embedded images and their alt text are lost. |
| M211 | `thumbnail.*` (same media fields) | dropped | as table header | Lost. |
| M212 | `video.*` (same media fields) | dropped | as table header | Lost. |
| M213 | `provider.name` (max 256) / `provider.url` | dropped | as table header (Embed Provider Structure) | The site name of a link preview, such as "YouTube", is lost. |
| M214 | `author.name` (max 256) / `author.url` / `author.icon_url` / `author.proxy_icon_url` | dropped | as table header (Embed Author Structure) | The embed author, such as the poster of a quoted post, is lost. |
| M215 | `fields[].name` (max 256) / `fields[].value` (max 1024) / `fields[].inline`; up to 25 fields | dropped | as table header (Embed Field Structure) | All structured bot output in fields is lost, including AutoMod details (M100) and poll results (M122). |
| M216 | `reference_id` | dropped | as table header | The message an embed was generated from is lost. |
| M217 | `content_scan_version` | dropped | as table header | Lost. |
| M218 | `flags` (`1<<4` CONTAINS_EXPLICIT_MEDIA, `1<<5` CONTENT_INVENTORY_ENTRY, `1<<6` CONTAINS_GORE_CONTENT, `1<<7` CONTAINS_SELF_HARM_CONTENT) | dropped | as table header (Embed Flags) | Sensitive-media markers are lost. |
| M219 | Mention tokens inside embed text | partial | `embed_summary` does not call `readable_content` (`crates/discord-client/src/model.rs:267-273`), and `name_mentions` rewrites only `content` and `reply_preview` (`crates/discord-mcp-server/src/tools.rs:611-616`). | `<@id>`, `<@&id>` and `<#id>` inside embed titles and descriptions stay raw. |
| M220 | Embed text length | limit | No truncation (`crates/discord-client/src/model.rs:267-273`). Docs: title max 256, description max 4096, 6000 combined across all embeds of a message. | A full description of up to 4096 chars is returned per embed. |
| M221 | Embeds on a forward's outer message | dropped | `embeds` reads `body`, which is the snapshot when forwarded (`crates/discord-client/src/model.rs:210,237`). | See M43. |

### 1g. Components (type values from https://docs.discord.food/resources/components; `components` is never read, M65)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M222 | 1 ACTION_ROW | dropped | as table header | Layout is lost. |
| M223 | 2 BUTTON `label` / `emoji` / `style` / `disabled` | dropped | as table header | Button text, such as "Verify", is lost. |
| M224 | 2 BUTTON style 5 LINK `url` | dropped | as table header | URLs a bot puts only on a link button are lost. |
| M225 | 2 BUTTON style 6 PREMIUM `sku_id` | dropped | as table header | Lost. |
| M226 | 3 STRING_SELECT `placeholder` / `options[].label` / `options[].description` / `options[].emoji` / `options[].default` | dropped | as table header | Menu choices are lost. |
| M227 | 5 USER_SELECT `placeholder` / `default_values` | dropped | as table header | Lost. |
| M228 | 6 ROLE_SELECT `placeholder` / `default_values` | dropped | as table header | Lost. |
| M229 | 7 MENTIONABLE_SELECT `placeholder` / `default_values` | dropped | as table header | Lost. |
| M230 | 8 CHANNEL_SELECT `placeholder` / `default_values` | dropped | as table header | Lost. |
| M231 | 9 SECTION (`components` plus `accessory`) | dropped | as table header | V2 section text is lost. |
| M232 | 10 TEXT_DISPLAY `content` (1-4000 chars) | dropped | as table header | The main text of every Components V2 message is lost. |
| M233 | 11 THUMBNAIL `media.url` / `description` / `spoiler` | dropped | as table header | Lost. |
| M234 | 12 MEDIA_GALLERY `items[].media.url` / `items[].description` / `items[].spoiler` | dropped | as table header | V2 images and their alt text are lost. |
| M235 | 13 FILE `file.url` / `name` / `size` / `spoiler` | dropped | as table header | V2 file components are lost. |
| M236 | 14 SEPARATOR `divider` / `spacing` | dropped | as table header | Lost. |
| M237 | 16 CONTENT_INVENTORY_ENTRY | dropped | as table header | Activity-feed entries are lost. |
| M238 | 17 CONTAINER `components` / `accent_color` / `spoiler` | dropped | as table header | All nested V2 content is lost. |
| M239 | 20 CHECKPOINT_CARD | dropped | as table header | Lost. |
| M240 | Component `id` (32-bit) / `custom_id` | dropped | as table header (Anatomy of a Component) | Components cannot be addressed. |

### 1h. Poll (fields from https://docs.discord.food/resources/message#poll-object; `poll` is never read, M68)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M241 | `question.text` (max 300 chars) | dropped | as table header | A poll post reads as empty. |
| M242 | `answers[].answer_id` | dropped | as table header | Lost. |
| M243 | `answers[].poll_media.text` (max 55 chars) | dropped | as table header | The answer options are lost. |
| M244 | `answers[].poll_media.emoji` | dropped | as table header | Lost. |
| M245 | `expiry` | dropped | as table header | Callers cannot tell whether the poll is still open. |
| M246 | `allow_multiselect` | dropped | as table header | Lost. |
| M247 | `layout_type` (1 DEFAULT, 2 IMAGE_ONLY_ANSWERS) | dropped | as table header | Lost. |
| M248 | `results.is_finalized` | dropped | as table header | Lost. |
| M249 | `results.answer_counts[].id` / `count` | dropped | as table header | Vote tallies are lost. |
| M250 | `results.answer_counts[].me_voted` | dropped | as table header | The account's own vote is lost. |
| M251 | Gateway MESSAGE_POLL_VOTE_ADD / MESSAGE_POLL_VOTE_REMOVE (`user_id`, `channel_id`, `message_id`, `guild_id`, `answer_id`) | missing | The message dispatch arms are MESSAGE_CREATE, UPDATE, DELETE, DELETE_BULK and four reaction events (`crates/discord-client/src/inbox/reduce.rs:445-469`). https://docs.discord.food/topics/gateway-events | A cached body's `poll.results` never changes after it is stored. |

### 1i. Reactions (`format!("{} {count}", r["emoji"]["name"].string())`, `crates/discord-client/src/model.rs:238-244`)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M252 | `emoji.id` | dropped | as table header | Custom emoji reactions show only a name. Two custom emoji with the same name cannot be told apart. |
| M253 | `emoji.animated` | dropped | as table header | Lost. |
| M254 | `emoji.name` is `null` | limit | `.string()` returns `""` for non-strings (`crates/discord-client/src/json.rs:18-20`), so the output is `" N"`. | The reaction shows as a leading space and a count. |
| M255 | `count` | partial | Rendered as one total, defaulting to 0 (`crates/discord-client/src/model.rs:241`). | Normal and super-reaction counts are merged. |
| M256 | `count_details.normal` / `count_details.burst` | dropped | Not read in `crates/discord-client/src/model.rs:238-244`. The store keeps both up to date (`crates/discord-client/src/inbox/reduce.rs:136-138`). | The split is kept in the cache but never returned. |
| M257 | `me` / `me_burst` | dropped | Not read in `crates/discord-client/src/model.rs:238-244`. Updated in the store (`crates/discord-client/src/inbox/reduce.rs:139-141`). | Whether the account itself reacted is unknown. |
| M258 | `burst_colors` | dropped | Not read anywhere. New store entries are created without it (`crates/discord-client/src/inbox/reduce.rs:125-126`). https://docs.discord.food/resources/message (Reaction Structure) | Lost. |
| M259 | Gateway reaction `type` (0 NORMAL, 1 BURST) | partial | Super reactions are detected from `data["burst"] == true` (`crates/discord-client/src/inbox/reduce.rs:90`). The documented Message Reaction Add and Remove structures list `type`, not `burst` (https://docs.discord.food/topics/gateway-events). | If only `type` arrives, a super reaction is counted under `count_details.normal` and `me`. |
| M260 | Gateway reaction `member` / `message_author_id` / other users' `user_id` | dropped | Only `emoji`, whether `user_id == my_id`, and `burst` are read (`crates/discord-client/src/inbox/reduce.rs:87-91`). | Who reacted is not recorded. Only counts change. |
| M261 | Gateway MESSAGE_REACTION_ADD_MANY | missing | The client identifies with `CAPABILITIES = 1_734_653` (`crates/discord-client/src/gateway/mod.rs:36,298`), which has bit 13 DEBOUNCE_MESSAGE_REACTIONS set. With it, clients "will receive a single Message Reaction Add Many event instead" of several Message Reaction Add events (https://docs.discord.food/topics/gateway, Gateway Capabilities). The reducer handles only ADD, REMOVE, REMOVE_EMOJI and REMOVE_ALL (`crates/discord-client/src/inbox/reduce.rs:459-469`). | Reactions that arrive batched are never applied to cached bodies, so cached counts can be too low. |
| M262 | Reaction emoji matching in the store | limit | Two emoji match by `id` when both have one, else by `name` (`crates/discord-client/src/inbox/reduce.rs:102-106`). | Kept as written. |
| M263 | Reaction entry removed at zero | limit | An entry is removed when `count` reaches 0 (`crates/discord-client/src/inbox/reduce.rs:142-144`). A REMOVE for an emoji not in the list is ignored (`crates/discord-client/src/inbox/reduce.rs:129`). | Kept as written. |
| M264 | Reactions on uncached messages | limit | "reactions on messages the store never saw are dropped" (`crates/discord-client/src/inbox/store.rs:930-949`). | Reaction events for messages outside the cache are discarded. |
| M265 | Reactions on pinned-message results | dropped | Docs: each pin holds "The pinned message, without reactions key" (https://docs.discord.food/resources/message, Message Pin Structure). Both pin paths map `pin["message"]` (`crates/discord-client/src/api/rest.rs:164-167`, `cloudflare/src/discord.rs:211`). | `discord_list_pins` never returns reactions. |

### 1j. Stickers (Sticker Item Structure `id`, `name`, `format_type` from https://docs.discord.food/resources/sticker)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M266 | Sticker rendering format | limit | Appended to `content` as `[sticker: NAME]`, after one space when the content is not empty (`crates/discord-client/src/model.rs:258-263`). | The marker is mixed into `content`, so it cannot be told apart from a user who typed that text. |
| M267 | `sticker_items[].id` | dropped | Only `name` is read (`crates/discord-client/src/model.rs:262`). | The sticker cannot be identified. |
| M268 | `sticker_items[].format_type` (PNG, APNG, LOTTIE, GIF) | dropped | Only `name` is read (`crates/discord-client/src/model.rs:262`). | Lost. |

### 1k. Pins and search wrappers

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M269 | Search `threads` array | dropped | Present in the trace (`GET v9 /guilds/{id}/messages/search`). Only `messages` and `total_results` are read (`crates/discord-client/src/api/rest.rs:136-143`, `cloudflare/src/discord.rs:189-199`, `crates/discord-client/src/inbox/read.rs:631-648`). | Thread names for hits inside threads are lost. |
| M270 | Search `members` array | dropped | Present in the trace. Not read (same evidence as M269). | Member data that comes with search hits is lost. |
| M271 | Search `analytics_id` | dropped | Trace key `GET v9 /guilds/{id}/messages/search`. Not read (`crates/discord-client/src/api/rest.rs:136-143`). | Lost. |
| M272 | Search `doing_deep_historical_index` | dropped | Trace key. Not read (`crates/discord-client/src/api/rest.rs:136-143`, `cloudflare/src/discord.rs:189-199`). | Callers cannot tell that Discord is still indexing history, so results may be incomplete without warning. |
| M273 | Search context on `discord_search_messages` | partial | `search_hits` picks the `hit == true` entry (`crates/discord-client/src/inbox/read.rs:636-639`). The native legacy search keeps the hit and discards the context (`.map(\|(hit, _)\| ...)`, `crates/discord-client/src/api/rest.rs:137-138`). `discord_inbox_search` keeps it (`crates/discord-client/src/inbox/read.rs:516`). | The legacy search tool returns no surrounding messages. |
| M274 | Search group with several messages and no `hit` | dropped | `.position(\|m\| m["hit"] == true).or_else(\|\| (messages.len() == 1).then_some(0))?` yields `None` and the group is skipped (`crates/discord-client/src/inbox/read.rs:636-639`). | Such a group produces no result at all on the native surfaces. |
| M275 | Worker search hit selection | partial | `Message::from(hit.get(0).unwrap_or(hit))` (`cloudflare/src/discord.rs:194`), not by `hit == true`. | When Discord returns a context group, the Worker returns its first message, which may not be the match. |
| M276 | Pin `pinned_at` | dropped | Native maps only `pin["message"]` (`crates/discord-client/src/api/rest.rs:164-167`). The Worker reads `pinned_at` only as a page cursor (`cloudflare/src/discord.rs:218-221`). | When each message was pinned is not returned. |
| M277 | Native pins page size | limit | One request with `limit` 50 and no `has_more` loop (`crates/discord-client/src/api/rest.rs:157-168`). The Worker pages with `before = pinned_at` until `has_more` is false (`cloudflare/src/discord.rs:202-227`). | Native `discord_list_pins` returns at most 50 pins. |
| M278 | Thread search `first_messages` | partial | Each thread's preview is `truncate(&readable_content(m), 300)` (`crates/discord-client/src/model.rs:294-297`). | Only the text and sticker names of a forum post's first message are kept. Its attachments, embeds, author and `position` are dropped. |

### 1l. Markdown and token rendering (tokens from https://docs.discord.food/reference, Message Formatting)

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M279 | User mention `<@ID>` | partial | Replaced with `@username` only for users in that message's `mentions` (`crates/discord-client/src/model.rs:252-257`). | Uses `username`, not global name or nickname. A token whose user is not in `mentions` stays raw. |
| M280 | Legacy user mention `<@!ID>` | partial | Same replacement (`crates/discord-client/src/model.rs:256`). Docs: deprecated, "should be handled like any other user mention". | Same limits as M279. |
| M281 | Rewritten user mention loses the ID | limit | `<@ID>` becomes `@name` with no ID (`crates/discord-client/src/model.rs:254-256`). | Two users with the same username cannot be told apart in text. |
| M282 | Role mention `<@&ID>` | partial | Named `@RoleName` from the gateway's in-memory `role_names` (`crates/discord-client/src/inbox/reduce.rs:940-941`), filled from READY and GUILD_CREATE roles (`crates/discord-client/src/inbox/reduce.rs:815-819`) and GUILD_ROLE_CREATE/UPDATE (`crates/discord-client/src/inbox/reduce.rs:331-334`). Applied by the native MCP server (`crates/discord-mcp-server/src/tools.rs:604-616`). Unknown IDs stay raw (test at `crates/discord-client/src/gateway/live.rs:194-197`). | Raw until the gateway has that guild's roles. |
| M283 | Deleted role names | limit | GUILD_ROLE_DELETE removes the role from `guilds[..].roles` and `my_roles` but not from `role_names` (`crates/discord-client/src/inbox/reduce.rs:342-350`). | A deleted role's token keeps rendering as its old name. |
| M284 | Mention of the `@everyone` role (`<@&GUILD_ID>`) | limit | `format!("@{}", ...)` (`crates/discord-client/src/inbox/reduce.rs:941`). The `@everyone` role's ID is the guild ID and its name is `"@everyone"` (https://docs.discord.food/topics/permissions; example guild at https://docs.discord.food/resources/guild). | Renders as `@@everyone`. |
| M285 | Channel mention `<#ID>` | partial | Named from gateway channel state (`crates/discord-client/src/inbox/reduce.rs:943`). Guild channels are stored as `#name` (`crates/discord-client/src/inbox/reduce.rs:830-834`). | Channels in guilds the session has not loaded stay raw. |
| M286 | Channel mention of a channel in another guild (crossposts) | partial | Same resolver as M285. `mention_channels`, which carries those channels, is dropped (M15). | Stays raw. |
| M287 | Channel mention of a DM or group DM | limit | Unnamed DMs are named from recipients as `@username` entries joined by `", "`, or bare IDs for unknown users (`crates/discord-client/src/inbox/reduce.rs:830-834,857-868`). | A DM token renders as `@alice, @bob` with no `#`. |
| M288 | Channel first seen through a message | limit | When MESSAGE_CREATE arrives for an unknown guild channel its name is set to the bare channel ID, and for an unknown DM to `@{author username}` (`crates/discord-client/src/inbox/reduce.rs:875-881`). | `<#ID>` for such a channel renders as bare digits, or as the message author's name for a DM. |
| M289 | Role and channel resolution gating | limit | Runs only if some text contains `<@&` or `<#`, and waits up to 5 s for READY (`Duration::from_secs(5)`, `crates/discord-client/src/gateway/mod.rs:157-168`). | When READY takes longer than 5 s, tokens stay raw for that call. |
| M290 | Role and channel resolution on the Worker | missing | The Worker builds `Message` at `cloudflare/src/discord.rs:142,194,211,242` and threads at `cloudflare/src/discord.rs:264`. Grep finds no `resolve_mentions` in `cloudflare/src`. | On the Worker, every `<@&ID>` and `<#ID>` stays raw in content, reply previews and thread previews. |
| M291 | `Message.content` doc comment | present-violation | "Mentions are shown as @name and #channel." (`crates/discord-client/src/model.rs:180`). `readable_content` rewrites only user mentions (`crates/discord-client/src/model.rs:249-265`). Channel naming happens later, only in the native MCP server. | The schema promises `#channel` rendering that Worker results and native send and edit results never get. |
| M292 | Outputs not passed through role and channel resolution | partial | `name_mentions` covers `content` and `reply_preview` (`crates/discord-mcp-server/src/tools.rs:611-616`) and is used by read, search, pins, recent mentions, inbox history and inbox search (`crates/discord-mcp-server/src/tools.rs:245,296,313,335,530,559`). Thread previews (`crates/discord-mcp-server/src/tools.rs:358-359`) and inbox previews (`crates/discord-mcp-server/src/tools.rs:506-507`) are resolved separately. `discord_send_message` and `discord_edit_message` return the `Message` directly (`crates/discord-mcp-server/src/tools.rs:421-426,443-448`). | Embed strings, and the content of messages returned by send and edit, keep raw role and channel tokens. |
| M293 | Tokens cut by truncation | limit | Previews are truncated before role and channel resolution (`crates/discord-client/src/model.rs:228,297`, `crates/discord-client/src/inbox/read.rs:765`). `mention_name` needs a closing `>` (`crates/discord-client/src/inbox/reduce.rs:936`). | A role or channel token split by the cut stays as a raw fragment such as `<@&1234...`. User mentions are rewritten before the cut and are not affected. |
| M294 | Slash-command mention `</NAME:ID>`, `</NAME SUBCOMMAND:ID>`, `</NAME GROUP SUBCOMMAND:ID>` | dropped | `mention_name` matches only `<@&` and `<#` (`crates/discord-client/src/inbox/reduce.rs:932-935`). | Shown raw. |
| M295 | Custom emoji `<:NAME:ID>` | dropped | Not handled (`crates/discord-client/src/model.rs:250-265`). | Shown raw, with the ID. |
| M296 | Animated custom emoji `<a:NAME:ID>` | dropped | Not handled (`crates/discord-client/src/model.rs:250-265`). | Shown raw. |
| M297 | Standard emoji (Unicode or `:NAME:`) | limit | Passed through unchanged (`crates/discord-client/src/model.rs:251`). | Kept as written. |
| M298 | Timestamp `<t:UNIX>` | dropped | Not handled (`crates/discord-client/src/model.rs:250-265`). Docs: seconds, displayed in the reader's timezone and locale. | Shown as a raw Unix-seconds token. |
| M299 | Styled timestamp `<t:UNIX:STYLE>`, styles `t T d D f F s S R` (`f` default) | dropped | Not handled. | Shown raw. A relative `R` time is not converted. |
| M300 | Guild navigation `<id:customize>` | dropped | Not handled (Guild Navigation Types). | Shown raw. |
| M301 | Guild navigation `<id:browse>` | dropped | Not handled. | Shown raw. |
| M302 | Guild navigation `<id:guide>` / deprecated `<id:home>` | dropped | Not handled. | Shown raw. |
| M303 | Guild navigation `<id:linked-roles>` / `<id:linked-roles:ROLE_ID>` | dropped | Not handled. | Shown raw. |
| M304 | Email `<USERNAME@DOMAIN>` (optional `mailto:` and headers) | limit | Passed through (`crates/discord-client/src/model.rs:250-265`). | Kept raw with angle brackets. |
| M305 | Phone `<+NUMBER>` (optional `tel:` / `sms:`) | limit | Passed through. | Kept raw. |
| M306 | Spoiler `\|\|text\|\|` | limit | No markdown processing (`crates/discord-client/src/model.rs:250-265`). | The pipes are kept and the hidden text is returned in clear. |
| M307 | Other markdown (bold, italics, underline, strikethrough, headers, `-#` subtext, lists, block quotes, code blocks, masked links `[text](url)`) | limit | No markdown processing (`crates/discord-client/src/model.rs:250-265`). | Returned as raw markdown source. |
| M308 | `@everyone` / `@here` text | limit | Kept as literal text. `mention_everyone` is dropped (M10). | Text and effect can differ. |

### 1m. Truncation lengths and preview formats

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M309 | `truncate` algorithm | limit | Cuts at the `max_chars`-th Unicode scalar value (`char_indices().nth`) and appends ASCII `...` (`crates/discord-client/src/model.rs:315-320`). | Counts code points, not grapheme clusters, so it can split emoji ZWJ sequences or combining marks. The result is up to `max_chars + 3` chars. |
| M310 | `reply_preview` length | limit | 200 chars (`crates/discord-client/src/model.rs:228`). | Longer replied-to text is cut. |
| M311 | `reply_preview` format | limit | `"{username}: {text}"` (`crates/discord-client/src/model.rs:229`). | Uses the bare username, unlike `author`. |
| M312 | Thread or forum `first_message` length | limit | 300 chars (`crates/discord-client/src/model.rs:297`). | Forum post bodies over 300 chars are cut. |
| M313 | Inbox `preview` length | limit | `chars().take(120)` plus `...` when `chars().count() > 120` (`crates/discord-client/src/inbox/read.rs:765-770`), separate from `truncate`. | Inbox rows show at most 120 chars of `content`. |
| M314 | Inbox `preview` format | limit | `"{author}: {text}{ellipsis}"` where `author` is `display_name (@username)` (`crates/discord-client/src/inbox/read.rs:771`, `crates/discord-client/src/model.rs:216-219`). Only `Message.content` is used. | Previews of attachment-only, embed-only, V2 or poll messages are `author: ` with no text. Sticker names and forwarded snapshot text are the exceptions. |
| M315 | Message `content` length | limit | Not truncated (`crates/discord-client/src/model.rs:222`). | Full content is returned. |

### 1n. What the inbox store keeps and loses

| ID | Item | Status | Evidence | Effect |
|----|------|--------|----------|--------|
| M316 | Stored message body | partial | The full raw JSON body is stored in `message.body` (`crates/discord-client/src/inbox/store.rs:48-56,872-883`). Every inbox read goes through `Message::from` (`crates/discord-client/src/inbox/model.rs:307-316`, `crates/discord-client/src/inbox/read.rs:479,514,516,764`). | Every dropped field in this section exists on disk but never reaches an inbox tool output. |
| M317 | Deleted messages | dropped | MESSAGE_DELETE and MESSAGE_DELETE_BULK (`crates/discord-client/src/inbox/reduce.rs:451-458`) overwrite the body with `'{}'`, set `deleted = 1` and delete the mention row (`crates/discord-client/src/inbox/store.rs:761-778`). | The content of a deleted message is erased from the cache. Only a tombstone remains. |
| M318 | Tombstones are permanent | limit | `upsert_fetched` returns early for a deleted row (`crates/discord-client/src/inbox/store.rs:861`), and so does `patch_message` (`crates/discord-client/src/inbox/store.rs:901`). | A later fetch or edit never repopulates a deleted row. |
| M319 | Partial rows (an update seen before the create) | limit | MESSAGE_UPDATE for an unknown message stores only the patch as `partial = 1` (`crates/discord-client/src/inbox/store.rs:900-913`). Partial rows are excluded from single reads (`crates/discord-client/src/inbox/store.rs:296`), `latest` (`:307`), history (`:328`) and search (`:359`). | The message is invisible until a full body arrives. |
| M320 | MESSAGE_UPDATE merge | limit | Top-level fields of the update replace the stored ones (`body.extend(fields.clone())`, `crates/discord-client/src/inbox/store.rs:907-909`). | Nested objects in an update replace the stored ones whole. |
| M321 | Messages in large guilds | limit | "In large guilds Discord sends new message IDs this way instead of MESSAGE_CREATE": PASSIVE_UPDATE_V2 only advances `last_message_id` (`crates/discord-client/src/inbox/reduce.rs:403-419`). | No body is cached for those messages until a page is fetched. |
| M322 | Cache purge when access is lost | limit | When a scope loses view or history, `purge` deletes its `message`, `mention`, `coverage` and `cursor` rows (`crates/discord-client/src/inbox/store.rs:797-803,835-843`). | Cached content for that channel is gone. |
| M323 | Cache search matches only `$.content` | limit | `instr(lower(json_extract(g.body, '$.content')), lower(?3)) > 0` (`crates/discord-client/src/inbox/store.rs:360`). | Forwarded text (inside `message_snapshots`), embed text, attachment names, poll questions and V2 TEXT_DISPLAY text are never matched. |
| M324 | Cache search case folding | limit | SQLite `lower()` (`crates/discord-client/src/inbox/store.rs:360`). https://www.sqlite.org/lang_corefunc.html#lower | Folds ASCII only, so non-ASCII text matches case-sensitively. |
| M325 | Cache search results carry no context | limit | Cache hits are built with `context: Vec::new()` (`crates/discord-client/src/inbox/read.rs:476-482`). | Fallback cache results have no surrounding messages. |
| M326 | Search page size | limit | `SEARCH_PAGE = 25` and `MAX_SEARCH_OFFSET = 9975` (`crates/discord-client/src/inbox/model.rs:15,17`), used at `crates/discord-client/src/inbox/read.rs:413,469,519-521`. | At most 25 hits per page, and no next cursor past offset 9975. |
