# Message metadata: every field, type, flag, embed, component, poll, sticker and rendered token a caller receives.

Scope: the message object, the gateway message extras and the message-formatting tokens, compared with what a tool caller receives. Almost every path goes through `impl From<&Value> for Message` in `crates/discord-client/src/model.rs`.

**Reading a row.** *Discord does* is the documented behaviour. *Today* is the
state in this repository. *What a caller loses* is the observable gap.
*Evidence* is where it lives in the code.

**Acceptance.** A row is met when its loss no longer reproduces. A family is
closed when its stated criterion holds and every row in it is met.

**Counts.** Of the 326 requirements across 14 families, 171 are met and 155 are open.

Status values: `met` (acceptance criterion satisfied), `missing` (absent), `partial` (present, incomplete), `limit`
(present, capped or reformatted), `dropped` (returned by Discord, discarded
here), `present-mismatch` (present, does not match Discord's documented shape).

## 1a. Top-level message fields

**Closes when** — Every top-level field in this table is returned with its documented type and value; `Message::from` filters nothing.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| M1 | `type` (message type integer) | met | Callers cannot tell a normal message from any system message. Per-value effects are in table 1b. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:44`. | — |
| M2 | `flags` (message flags bitfield) | met | Every flag bit is lost. Per-bit effects are in table 1c. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:45`. | — |
| M3 | `guild_id` on REST history and search hits | partial | `guild_id` is omitted (`skip_serializing_if`, `crates/discord-client/src/model.rs:175-176`) on REST history and search output for guild channels, and on inbox rows stored from those pages, so guild and DM messages look the same there. | Read from the body (`crates/discord-client/src/model.rs:215`). The trace response keys for `GET v9 /channels/{id}/messages` and for each hit of `GET v9 /guilds/{id}/messages/search` contain no `guild_id` (trace `app-api.json`). The field is documented as a gateway extra (https://docs.discord.food/topics/gateway-events, Message Object Extra Fields). | History and search callers must provide verified guild context when the response omits it. |
| M4 | `channel_type` (gateway extra) | dropped | The kind of channel a live message came from is not exposed. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:19`. | Refuted on verification: gateway channel_type is stored, but a later REST history page overwrites the whole row with the REST body: upsert_fetched does body.clone() when edit times match and the row predates the fetch (inbox/store/messages.rs:350, via history.rs:154). channel_type is gateway-only, so it is lost |
| M5 | `member` (gateway extra: the author's partial guild member) | dropped | The author's guild nickname, roles, guild avatar and timeout state are lost (table 1d). | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:22`. | Refuted on verification: author member is gateway-only. REST backfill replaces the stored gateway body instead of filling gaps (inbox/store/messages.rs:338-353), so inbox history loses member/nick after any uncovered history read |
| M6 | `metadata` (gateway extra, map of up to 25 keys, 1024 chars per key and value) | dropped | Custom message metadata is lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:47`. | Refuted on verification: metadata is a gateway extra kept in details (wire/message.rs:47), but merge_page->upsert_fetched replaces the stored gateway body with the REST body (inbox/store/messages.rs:350), which drops it |
| M7 | `moderation_metadata` (map of up to 5 keys, 2000 chars per key and value) | met | Moderation metadata is lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:48`. | — |
| M8 | `lobby_id` | met | Lobby messages lose the lobby reference. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:20`. | — |
| M9 | `tts` | met | Text-to-speech messages cannot be told apart. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:26`. | — |
| M10 | `mention_everyone` | met | Callers see literal `@everyone` or `@here` text but cannot tell whether it actually pinged, for example when the author lacked MENTION_EVERYONE. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:27`. | — |
| M11 | `mentions` (array of partial users) | met | There is no structured list of mentioned user IDs, and the rewritten text no longer carries the ID. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:28`. | — |
| M12 | `mentions[].member` (gateway: each mention's guild member) | dropped | Nicknames of mentioned users are lost. | Mention objects at `crates/discord-client/src/model/wire/message.rs:28`. Name precedence at `crates/discord-client/src/model/render/identity.rs:19`. | Refuted on verification: identity.rs:19 uses mentions[].member.nick, but mentions[].member is gateway-only and is lost when a REST page replaces the stored gateway body (inbox/store/messages.rs:350) |
| M13 | `mentions[].global_name` | met | A mention shows the account name, not the display name used for `author` (`crates/discord-client/src/model.rs:216-219`). | Mention objects at `crates/discord-client/src/model/wire/message.rs:28`. Name precedence at `crates/discord-client/src/model/render/identity.rs:19`. | — |
| M14 | `mention_roles` (array of role IDs) | met | There is no structured list of mentioned role IDs. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:29`. | — |
| M15 | `mention_channels` (partial channels; only on crossposted messages) | met | Channel mentions in crossposts point at channels in another guild and stay unnamed (see M286). | Crosspost channel objects at `crates/discord-client/src/model/wire/message.rs:30`. Renderer at `crates/discord-client/src/model/render/tokens.rs:133`. | — |
| M16 | `nonce` | met | Not exposed. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:42`. | — |
| M17 | `webhook_id` | met | Webhook posts look like posts from a user named after the webhook. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:39`. | — |
| M18 | `application_id` | met | The app behind an interaction response or OAuth2 message is unknown. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:40`. | — |
| M19 | `application` (integration application of a rich presence activity) | met | The activity app's name and icon are lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:41`. | — |
| M20 | `activity.type` | met | Join, spectate, listen and watch invites are not identified as invites. | Activity fields at `crates/discord-client/src/model/wire/message.rs:90`. | — |
| M21 | `activity.party_id` | met | The activity party is lost. | Activity fields at `crates/discord-client/src/model/wire/message.rs:90`. | — |
| M22 | `activity.name_override` / `activity.icon_override` | met | The overridden invite name and image are lost. | Activity fields at `crates/discord-client/src/model/wire/message.rs:90`. | — |
| M23 | `message_reference.message_id` | met | For forwards the source message ID is discarded. For other reference kinds it is labelled a reply (M82, M97, M122, M145). | `crates/discord-client/src/model/message.rs:277` (`metadata_references_and_unknowns_round_trip`) | — |
| M24 | `message_reference.channel_id` | met | A reply to, forward of, crosspost of or thread-start from a message in another channel cannot be located. | Reference fields at `crates/discord-client/src/model/wire/message.rs:73`. | — |
| M25 | `message_reference.guild_id` | met | The source guild of a forward or crosspost is unknown. | Reference fields at `crates/discord-client/src/model/wire/message.rs:73`. | — |
| M26 | `message_reference.type` | met | A FORWARD (1) reference whose snapshot is missing or not an object is shown as a reply to `message_id` with empty content. | `crates/discord-client/src/model/message.rs:277` (`metadata_references_and_unknowns_round_trip`) | — |
| M27 | `referenced_message` present but `null` | met | A reply to a deleted message cannot be told apart from a reply whose target was not fetched. Both show `reply_to` with no `reply_preview`. | `crates/discord-client/src/model/message.rs:277` (`metadata_references_and_unknowns_round_trip`) | — |
| M28 | `referenced_message.author` | met | The replied-to author is named in a different format from `author`. The display name, nickname and author ID are missing. | Reference bodies at `crates/discord-client/src/model/wire/message.rs:50`. Shared author and preview at `crates/discord-client/src/model/render/mod.rs:150`. | — |
| M29 | `referenced_message.content` | met | Replied-to text over 200 Unicode scalar values is cut (see 1m). | `crates/discord-client/src/model/message.rs:438` (`inbox_and_reply_previews_include_edits_and_full_text_when_requested`) | — |
| M30 | `referenced_message.message_snapshots` (reply to a forward) | met | A reply to a forwarded message gets the preview `username: ` with no text. | `crates/discord-client/src/model/message.rs:375` (`fixture_tokens_and_non_text_previews`) | — |
| M31 | `referenced_message.attachments` / `embeds` / `components` / `poll` | met | A reply to an image-only, embed-only or Components V2 message shows an empty preview. | Reply projection uses `crates/discord-client/src/model/render/mod.rs:94` for attachment, embed, component and poll fallback. | — |
| M32 | `referenced_message.edited_timestamp` / `timestamp` / `id` | met | When the replied-to message was sent or edited is lost. | Reference bodies at `crates/discord-client/src/model/wire/message.rs:50`. Shared author and preview at `crates/discord-client/src/model/render/mod.rs:150`. | — |
| M33 | `message_snapshots[1..]` | met | Any further snapshots would be lost. | Typed snapshot vector at `crates/discord-client/src/model/wire/message.rs:51`. Full snapshot object at `crates/discord-client/src/model/wire/message.rs:69`. | Decoder compatibility only. Discord documents one snapshot. Multiple upstream snapshots require live evidence. |
| M34 | `message_snapshots[0].message.timestamp` | met | The original send time of forwarded content is lost. Only the forward time is shown. | Typed snapshot vector at `crates/discord-client/src/model/wire/message.rs:51`. Full snapshot object at `crates/discord-client/src/model/wire/message.rs:69`. | — |
| M35 | `message_snapshots[0].message.edited_timestamp` | met | Whether the original was edited is lost. | Typed snapshot vector at `crates/discord-client/src/model/wire/message.rs:51`. Full snapshot object at `crates/discord-client/src/model/wire/message.rs:69`. | — |
| M36 | `message_snapshots[0].message.type` | met | The type of the forwarded message is lost. | Typed snapshot vector at `crates/discord-client/src/model/wire/message.rs:51`. Full snapshot object at `crates/discord-client/src/model/wire/message.rs:69`. | — |
| M37 | `message_snapshots[0].message.flags` | met | Forwarded voice messages and forwarded Components V2 messages cannot be identified. | Typed snapshot vector at `crates/discord-client/src/model/wire/message.rs:51`. Full snapshot object at `crates/discord-client/src/model/wire/message.rs:69`. | — |
| M38 | `message_snapshots[0].message.components` | dropped | Forwarded Components V2 text is lost and the forward reads as empty. | `crates/discord-client/src/model/message.rs:375` (`fixture_tokens_and_non_text_previews`) | Refuted on verification: cited fixture_tokens_and_non_text_previews (message.rs:420) tests a non-forward V2 message and a reply-to-forward with plain content; no forward whose snapshot carries V2 components is constructed, and message-components-v2.json has no message_snapshots |
| M39 | `message_snapshots[0].message.resolved` | met | Lost on forwards. | Typed snapshot vector at `crates/discord-client/src/model/wire/message.rs:51`. Full snapshot object at `crates/discord-client/src/model/wire/message.rs:69`. | — |
| M40 | `message_snapshots[0].message.soundboard_sounds` | met | Lost on forwards. | Typed snapshot vector at `crates/discord-client/src/model/wire/message.rs:51`. Full snapshot object at `crates/discord-client/src/model/wire/message.rs:69`. | — |
| M41 | `message_snapshots[0].message.mention_roles` | met | No structured role list for forwards. | Typed snapshot vector at `crates/discord-client/src/model/wire/message.rs:51`. Full snapshot object at `crates/discord-client/src/model/wire/message.rs:69`. | — |
| M42 | Outer `content` of a forward | met | Any text on the outer forward message is lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:23`. | — |
| M43 | Outer `attachments` and `embeds` of a forward | met | Any attachments and embeds on the outer forward message are lost. | Outer attachment and embed arrays at `crates/discord-client/src/model/wire/message.rs:31`, serialized under `details` at `crates/discord-client/src/model/message.rs:49`. | — |
| M44 | `pinned` | partial | When it was pinned is lost (M276). | `v["pinned"] == true` on the outer message (`crates/discord-client/src/model.rs:232`). | Pin timestamps are modeled. Pin list callers must pass the full pin item to the projection. |
| M45 | `call.participants` | met | CALL (type 3) messages lose who took part. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:99`. | — |
| M46 | `call.ended_timestamp` | met | Whether the call ended, and its duration, are lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:100`. | — |
| M47 | `interaction` (deprecated partial message interaction: `id`, `type`, `name`, `user`) | met | The command name and invoking user on older payloads are lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:53`. | — |
| M48 | `interaction_metadata.id` / `type` | met | The interaction kind is lost. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M49 | `interaction_metadata.user` | met | The user who ran a command is lost. The author shown is the bot. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M50 | `interaction_metadata.name` | met | The command name, including subcommands, is lost. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M51 | `interaction_metadata.command_type` | met | Slash, user-context and message-context commands cannot be told apart. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M52 | `interaction_metadata.ephemerality_reason` | met | Lost. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M53 | `interaction_metadata.authorizing_integration_owners` | met | User-installed versus guild-installed context is lost. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M54 | `interaction_metadata.original_response_message_id` | met | The link from a follow-up to the original response is lost. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M55 | `interaction_metadata.interacted_message_id` | met | The message whose component was pressed is unknown. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M56 | `interaction_metadata.triggering_interaction_metadata` | met | The command that opened a modal is unknown. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M57 | `interaction_metadata.target_user` | met | The target of a user-context command is lost. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M58 | `interaction_metadata.target_message_id` | met | The target of a message-context command is lost. | Interaction command, user, context and source fields at `crates/discord-client/src/model/wire/message.rs:112`. | — |
| M59 | `resolved` (users, members, roles and channels referenced by the message) | met | Names that select menus and V2 text rely on are lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:55`. | — |
| M60 | `thread` (the thread started from this message) | met | A thread's starter message does not reveal the thread's ID, name or message count. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:56`. | — |
| M61 | `position` (a message's index inside a thread) | met | A message's order inside a thread cannot be read directly. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:57`. | — |
| M62 | `role_subscription_data` (`role_subscription_listing_id`, `tier_name`, `total_months_subscribed`, `is_renewal`) | met | ROLE_SUBSCRIPTION_PURCHASE (type 25) notices are empty. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:58`. | — |
| M63 | `purchase_notification` (`type`, `guild_product_purchase.listing_id`, `guild_product_purchase.product_name`) | met | PURCHASE_NOTIFICATION (type 44) notices are empty. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:59`. | — |
| M64 | `gift_info` (`emoji`, `sound.id`) | met | CUSTOM_GIFT (type 41) details are lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:60`. | — |
| M65 | `components` | met | All components are lost (table 1g). | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:34`. | — |
| M66 | `sticker_items` | met | See table 1j. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:36`. | — |
| M67 | `stickers` (full sticker objects) | met | Messages that carry only `stickers` show no sticker. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:37`. | — |
| M68 | `poll` | met | All poll data is lost (table 1h). | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:35`. | — |
| M69 | `changelog_id` | met | CHANGELOG (type 47) messages lose their changelog reference. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:61`. | — |
| M70 | `soundboard_sounds` | met | Soundboard sounds on a message are lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:62`. | — |
| M71 | `potions` (`used_by`, `type`, `emoji`, `created_at`) | met | Confetti potions are lost. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:63`. | — |
| M72 | `shared_client_theme` (`colors` 1-5 items, `gradient_angle` 0-360, `base_mix` 0-100, `base_theme`) | met | A shared theme renders as empty content. | Structured response at `crates/discord-client/src/model/message.rs:49`. Wire field at `crates/discord-client/src/model/wire/message.rs:64`. | — |
| M73 | `edited_timestamp` | met | Kept, but not reflected in `reply_preview` or inbox `preview`. | `crates/discord-client/src/model/message.rs:438` (`inbox_and_reply_previews_include_edits_and_full_text_when_requested`) | — |
| M74 | Worker `discord_get_message` output | present-mismatch | On the Worker, this one tool returns every field in this section unflattened and with no mention naming, while every other message tool returns the 15-field `Message`. | Returns the raw Discord JSON with no `Message::from` (`cloudflare/src/discord.rs:23-28`), under output schema `{"type":"object"}` (`cloudflare/src/protocol.rs:39-43`). | Direct Get Message is application-only. User lookup uses List Messages with exact ID verification. |
| M75 | Native single-message read | missing | The native surface has no tool that returns a full message body. | The native tool list has no `discord_get_message` (`async fn discord_*` entries in `crates/discord-mcp-server/src/tools.rs:102-596`). | Direct Get Message is application-only. User lookup uses List Messages with exact ID verification. |

## 1b. Message `type` values (none exposed; `type` is never read in `crates/discord-client/src/model.rs:204-247`; values and rendered text from https://docs.discord.food/resources/message#message-type)

**Closes when** — Every type value is distinguishable in output, and types 6, 21, 46 and crossposts are not rendered as replies.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| M76 | 0 DEFAULT | met | Cannot be told from system types that carry `content`. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M77 | 1 RECIPIENT_ADD | met | An empty message from the adder. Who was added is lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M78 | 2 RECIPIENT_REMOVE | met | An empty message. Who left or was removed is lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M79 | 3 CALL | dropped | An empty message. Missed versus ended call and duration are lost. | as table header. `call` is dropped (M45, M46). | — |
| M80 | 4 CHANNEL_NAME_CHANGE | met | `content` is the bare new name. An empty `content` (custom name removed) reads as an empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M81 | 5 CHANNEL_ICON_CHANGE | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M82 | 6 CHANNEL_PINNED_MESSAGE | met | Shown as an empty reply to the pinned message, not as a pin notice. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M83 | 7 USER_JOIN | met | An empty message from the joining user. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M84 | 8 PREMIUM_GUILD_SUBSCRIPTION | met | `content` is a bare number or empty, with no boost context. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M85 | 9 PREMIUM_GUILD_SUBSCRIPTION_TIER_1 | met | Same as M84. The "Level 1" part is lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M86 | 10 PREMIUM_GUILD_SUBSCRIPTION_TIER_2 | met | Same as M84, for Level 2. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M87 | 11 PREMIUM_GUILD_SUBSCRIPTION_TIER_3 | met | Same as M84, for Level 3. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M88 | 12 CHANNEL_FOLLOW_ADD | met | `content` is the bare followed-channel name. The followed channel's ID and guild are lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M89 | 13 GUILD_STREAM | met | Not identifiable as a stream notice. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M90 | 14 GUILD_DISCOVERY_DISQUALIFIED | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M91 | 15 GUILD_DISCOVERY_REQUALIFIED | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M92 | 16 GUILD_DISCOVERY_GRACE_PERIOD_INITIAL_WARNING | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M93 | 17 GUILD_DISCOVERY_GRACE_PERIOD_FINAL_WARNING | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M94 | 18 THREAD_CREATED | met | `content` is the bare thread name with no "started a thread" context and no thread ID. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M95 | 19 REPLY | met | Cannot be told from types 6, 21, 46 and crossposts, which also set `reply_to`. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M96 | 20 CHAT_INPUT_COMMAND | met | Shown as a plain bot message. The command and invoker are lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M97 | 21 THREAD_STARTER_MESSAGE | met | Shown as an empty reply whose preview is truncated to 200 chars (`crates/discord-client/src/model.rs:228`), not as the thread's opening post. The parent channel of the referenced message is dropped (M24). | Thread opener uses the referenced body at `crates/discord-client/src/model/render/mod.rs:70`. Emits a thread opening post. | — |
| M98 | 22 GUILD_INVITE_REMINDER | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M99 | 23 CONTEXT_MENU_COMMAND | met | Shown as a bot reply. The command name and invoker are lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M100 | 24 AUTO_MODERATION_ACTION | met | The rule name, channel, keyword and other AutoMod `fields` are lost (M215). | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M101 | 25 ROLE_SUBSCRIPTION_PURCHASE | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M102 | 26 INTERACTION_PREMIUM_UPSELL | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M103 | 27 STAGE_START | met | `content` is the bare topic with no "started" context. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M104 | 28 STAGE_END | met | `content` is the bare topic with no "ended" context. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M105 | 29 STAGE_SPEAKER | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M106 | 30 STAGE_RAISE_HAND | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M107 | 31 STAGE_TOPIC | met | `content` is the bare new topic. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M108 | 32 GUILD_APPLICATION_PREMIUM_SUBSCRIPTION | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M109 | 33 PRIVATE_CHANNEL_INTEGRATION_ADDED | met | An empty message. Which app was added is lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Retired type 33 in current Discord documentation. Use legacy fixtures to verify rendering. |
| M110 | 34 PRIVATE_CHANNEL_INTEGRATION_REMOVED | met | An empty message. Which app was removed is lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Retired type 34 in current Discord documentation. Use legacy fixtures to verify rendering. |
| M111 | 35 PREMIUM_REFERRAL | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M112 | 36 GUILD_INCIDENT_ALERT_MODE_ENABLED | met | `content` is a bare timestamp. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M113 | 37 GUILD_INCIDENT_ALERT_MODE_DISABLED | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M114 | 38 GUILD_INCIDENT_REPORT_RAID | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M115 | 39 GUILD_INCIDENT_REPORT_FALSE_ALARM | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M116 | 40 GUILD_DEADCHAT_REVIVE_PROMPT | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M117 | 41 CUSTOM_GIFT | met | The gift link and details are lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M118 | 42 GUILD_GAMING_STATS_PROMPT | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M119 | 43 POLL | met | A poll post reads as empty. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Retired type 43 in current Discord documentation. Test its legacy rendering and the current poll field on ordinary messages. |
| M120 | 44 PURCHASE_NOTIFICATION | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M121 | 45 VOICE_HANGOUT_INVITE | met | Only the embed title and description, if any, remain. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Retired type 45 in current Discord documentation. Use legacy fixtures to verify rendering. |
| M122 | 46 POLL_RESULT | met | Shown as an empty reply to the poll message (`reply_to` set by `crates/discord-client/src/model.rs:224-226`). The winner and totals are lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M123 | 47 CHANGELOG | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M124 | 48 NITRO_NOTIFICATION | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M125 | 49 CHANNEL_LINKED_TO_LOBBY | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M126 | 50 GIFTING_PROMPT | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Local-only desktop type. Renderer fixture only. |
| M127 | 51 IN_GAME_MESSAGE_NUX | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Local-only desktop type. Renderer fixture only. |
| M128 | 52 GUILD_JOIN_REQUEST_ACCEPT_NOTIFICATION | met | `content` is a bare guild name. That the request was approved is lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M129 | 53 GUILD_JOIN_REQUEST_REJECT_NOTIFICATION | met | Same as M128, for a rejection. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M130 | 54 GUILD_JOIN_REQUEST_WITHDRAWN_NOTIFICATION | met | Same as M128, for a withdrawal. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M131 | 55 HD_STREAMING_UPGRADED | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M132 | 56 CHAT_WALLPAPER_SET | dropped | An empty message. The wallpaper name is lost. | as table header | Retired type 56 in current Discord documentation. Use legacy fixtures to verify rendering. |
| M133 | 57 CHAT_WALLPAPER_REMOVE | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Retired type 57 in current Discord documentation. Use legacy fixtures to verify rendering. |
| M134 | 58 REPORT_TO_MOD_DELETED_MESSAGE | met | An empty message. The moderator action is lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M135 | 59 REPORT_TO_MOD_TIMEOUT_USER | met | An empty message. Who was timed out is lost. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M136 | 60 REPORT_TO_MOD_KICK_USER | met | Same as M135, for a kick. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M137 | 61 REPORT_TO_MOD_BAN_USER | met | Same as M135, for a ban. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M138 | 62 REPORT_TO_MOD_CLOSED_REPORT | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M139 | 63 EMOJI_ADDED | met | `content` is shown with no "added a new emoji" context. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Retired type 63 in current Discord documentation. Use legacy fixtures to verify rendering. |
| M140 | 64 PREMIUM_GROUP_INVITE | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M141 | 65 VOICE_SESSION | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M142 | 66 GUILD_BOOST_UPSELL | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | Local-only desktop type. Renderer fixture only. |
| M143 | 67 FRIEND_REQUEST_ACCEPTED | met | An empty message. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M144 | 68 MEDIA_MENTION_MESSAGE | met | Not identifiable. | `crates/discord-client/src/model/message.rs:312` (`all_documented_message_types_keep_their_number_and_notice`). Source fields remain in `details`. | — |
| M145 | Crossposted message (IS_CROSSPOST) | met | A crosspost is shown as a reply to a message ID in another guild, with no preview and no way to locate it (M24, M25). | Crosspost bypasses reply projection at `crates/discord-client/src/model/render/mod.rs:37`. The source is retained in `details.message_reference`. | — |

## 1c. Message `flags` bits (none exposed; `flags` is never read, M2; bits from https://docs.discord.food/resources/message#message-flags)

**Closes when** — Every flag bit in this table is exposed on the message.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| M146 | `1<<0` CROSSPOSTED | met | Whether an announcement was published to followers is lost. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M147 | `1<<1` IS_CROSSPOST | met | A crosspost is not marked as coming from another guild (M145). | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M148 | `1<<2` SUPPRESS_EMBEDS | met | Embeds the author hid are not marked. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M149 | `1<<3` SOURCE_MESSAGE_DELETED | met | A crosspost whose source was deleted is not marked. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M150 | `1<<4` URGENT | met | Urgent system messages are not marked. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M151 | `1<<5` HAS_THREAD | met | Callers cannot tell that a thread hangs off a message. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M152 | `1<<6` EPHEMERAL | met | "Only you can see this" messages are not marked. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M153 | `1<<7` LOADING | met | A "bot is thinking" placeholder reads as an empty message. | Loading flag and readable placeholder at `crates/discord-client/src/model/render/mod.rs:65`. |
| M154 | `1<<8` FAILED_TO_MENTION_SOME_ROLES_IN_THREAD | met | Lost. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M155 | `1<<9` GUILD_FEED_HIDDEN | met | Lost. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M156 | `1<<10` SHOULD_SHOW_LINK_NOT_DISCORD_WARNING | met | The link-not-Discord warning is not passed on. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M157 | `1<<12` SUPPRESS_NOTIFICATIONS (`@silent`) | met | Silent messages look the same as notifying ones. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M158 | `1<<13` IS_VOICE_MESSAGE | met | A voice message appears as a bare attachment URL. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M159 | `1<<14` HAS_SNAPSHOT | met | See M26. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M160 | `1<<15` IS_COMPONENTS_V2 | met | V2 messages read as empty, and their inbox previews are `author: ` with no text (`crates/discord-client/src/inbox/read.rs:763-772`). | V2 component text and non-text preview at `crates/discord-client/src/model/render/mod.rs:48`. Compact inbox uses `crates/discord-client/src/model/message.rs:67`. |
| M161 | `1<<16` SENT_BY_SOCIAL_LAYER_INTEGRATION | met | Messages relayed from a game or app are not marked. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M162 | `1<<17` HIDDEN_SUSPENDED_USER | met | Messages hidden because the author is suspended are returned unmarked. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M163 | `1<<18` IS_FIRST_BOOSTER | met | Lost. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |
| M164 | `1<<19` IS_GUILD_OFFICIAL | met | Official guild messages are not marked. | `crates/discord-client/src/model/message.rs:337` (`message_flags_keep_every_known_and_unknown_bit`) |

## 1d. Author and member

**Closes when** — Author and member are structured: bot and system flags, guild nick, roles, guild avatar, join date, timeout state.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| M165 | `author` rendering format | met | One flattened string. The username has to be parsed back out of it. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M166 | `author.bot` | met | Bot and app messages look the same as human ones. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M167 | `author.system` | met | Official system messages are not marked. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M168 | `author.discriminator` | met | Legacy `name#1234` tags of bots and webhooks are lost. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M169 | `author.avatar` | met | Lost. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M170 | `author.banner` / `banner_color` / `accent_color` | met | Lost. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M171 | `author.public_flags` / `author.flags` | met | Staff, verified-bot and other badges are lost. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M172 | `author.primary_guild` / `author.clan` | met | The author's server tag is lost. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M173 | `author.avatar_decoration_data` / `collectibles` / `display_name_styles` | met | Lost. | Author is a structured `MessageUser` at `crates/discord-client/src/model/wire/identity.rs:9`. |
| M174 | `member.nick` (author's guild nickname) | met | The author is named by global name, not by the name shown in that guild. | Guild nickname takes precedence in the display author at `crates/discord-client/src/model/render/identity.rs:3`. |
| M175 | `member.roles` | met | The author's roles, and whether they are a moderator, are unknown. | Partial guild member fields at `crates/discord-client/src/model/wire/identity.rs:43`. |
| M176 | `member.avatar` / `joined_at` / `communication_disabled_until` | met | The guild avatar, join date and timeout state are lost. | Partial guild member fields at `crates/discord-client/src/model/wire/identity.rs:43`. |
| M177 | Webhook author identity | met | A webhook named like a user cannot be told apart from that user except by `author_id`. | Webhook ID and structured author at `crates/discord-client/src/model/wire/message.rs:39`. |

## 1e. Attachments (only `url` is kept: `body["attachments"].items().map(|a| a["url"].string())`, `crates/discord-client/src/model.rs:233-236`; fields from https://docs.discord.food/resources/message#attachment-object)

**Closes when** — An attachment carries id, filename, content type, size, dimensions, flags and clip or voice metadata; the URL is one field among them.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| M178 | `id` | dropped | Attachments cannot be referenced by ID. | as table header | — |
| M179 | `filename` (1-1024 chars) | dropped | The name is only recoverable from the URL path. | as table header | — |
| M180 | `title` | dropped | A title that differs from the file name, such as a clip title, is lost. | as table header | — |
| M181 | `uploaded_filename` | dropped | Lost. | as table header | Send-only attachment field. Verify request construction. |
| M182 | `description` (alt text, max 1024 chars) | dropped | Image alt text is lost. | as table header | — |
| M183 | `content_type` | dropped | Whether a file is an image, video, audio or other must be guessed from the URL. | as table header | — |
| M184 | `size` | dropped | File size is lost. | as table header | — |
| M185 | `proxy_url` | dropped | Only the CDN URL is given. | as table header. Grep finds no `proxy_url`. | — |
| M186 | `height` / `width` | dropped | Image and video dimensions are lost. | as table header | — |
| M187 | `placeholder` / `placeholder_version` | dropped | Lost. | as table header | — |
| M188 | `content_scan_version` | dropped | Lost. | as table header | — |
| M189 | `ephemeral` | dropped | Attachments that are removed after a set time are not marked. | as table header | — |
| M190 | `duration_secs` (voice messages) | dropped | Voice-message length is lost. | as table header | Voice-specific field. Assess on a single audio attachment with no other content. |
| M191 | `waveform` (voice messages) | dropped | Lost. | as table header | Voice-specific field. Assess on a single audio attachment with no other content. |
| M192 | `flags` `1<<0` IS_CLIP / `is_clip` | dropped | Stream clips are not marked. | as table header (Attachment Flags) | — |
| M193 | `flags` `1<<1` IS_THUMBNAIL / `is_thumbnail` | dropped | Lost. | as table header | — |
| M194 | `flags` `1<<2` IS_REMIX / `is_remix` | dropped | Remixed images are not marked. | as table header | — |
| M195 | `flags` `1<<3` IS_SPOILER / `is_spoiler` (and the `SPOILER_` filename prefix) | dropped | Spoilered images are returned as plain URLs with no marker. | as table header | — |
| M196 | `flags` `1<<4` CONTAINS_EXPLICIT_MEDIA / `1<<6` CONTAINS_GORE_CONTENT / `1<<7` CONTAINS_SELF_HARM_CONTENT | dropped | Media Discord has flagged as sensitive is returned with no marker. | as table header | — |
| M197 | `flags` `1<<5` IS_ANIMATED | dropped | Animated images are not marked. | as table header | — |
| M198 | `clip_created_at` / `clip_participant_ids` / `clip_participants` (max 100) | dropped | Clip metadata is lost. | as table header | — |
| M199 | `application_id` / `application` (clip app) | dropped | The game a clip was taken in is lost. | as table header | — |
| M200 | Signed URL expiry | limit | URLs returned from older inbox rows may have expired. | Docs: attachment CDN URLs are "signed URLs with a preset expiry time" (https://docs.discord.food/reference, Signed Attachment URLs). The URL is returned as stored (`crates/discord-client/src/model.rs:235`), the store keeps bodies with no expiry (`crates/discord-client/src/inbox/store.rs:872-883`), and grep finds no attachment URL refresh call. | — |
| M201 | Attachments on a forward's outer message | dropped | See M43. | `attachments` reads `body`, which is the snapshot when forwarded (`crates/discord-client/src/model.rs:210,233`). | — |

## 1f. Embeds (`embed_summary` keeps `title` and `description` joined by `": "`, and returns `None` when both are absent: `crates/discord-client/src/model.rs:267-273`; fields from https://docs.discord.food/resources/message#embed-object)

**Closes when** — An embed keeps type, url, provider, author, footer, media, fields and flags; no text collapses to `title: description`.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| M202 | Embed with no `title` and no `description` | dropped | Image-only, gifv, video-only, fields-only and `poll_result` embeds vanish from `embeds` entirely. | `(!parts.is_empty()).then(...)` (`crates/discord-client/src/model.rs:272`). |
| M203 | Title-only or description-only embed | limit | The output does not say which part it is, and a title plus description `"A: B"` looks the same as a title containing `": "`. | The two parts are filtered with `Value::as_str` and joined by `": "` (`crates/discord-client/src/model.rs:268-272`). |
| M204 | `type` (`rich`, `image`, `video`, `gifv`, `article`, `link`, `auto_moderation_message`, `auto_moderation_notification`, `poll_result`, `gift`, `post_preview`, `safety_policy_notice`, `safety_system_notification`, `age_verification_system_notification`, `application_news`) | dropped | A link preview cannot be told from a bot card or a system embed. | as table header (Embed Type) |
| M205 | `url` (max 2048 chars) | dropped | The link a preview points at is lost. | as table header |
| M206 | `timestamp` | dropped | Lost. | as table header |
| M207 | `color` | dropped | Lost. | as table header |
| M208 | `footer.text` (max 2048 chars) | dropped | Footer text, often a source or time, is lost. | as table header (Embed Footer Structure) |
| M209 | `footer.icon_url` / `footer.proxy_icon_url` | dropped | Lost. | as table header |
| M210 | `image.url` / `proxy_url` / `height` / `width` / `description` / `content_type` / `flags` / `placeholder` / `content_scan_metadata` | dropped | Embedded images and their alt text are lost. | as table header (Embed Media Structure) |
| M211 | `thumbnail.*` (same media fields) | dropped | Lost. | as table header |
| M212 | `video.*` (same media fields) | dropped | Lost. | as table header |
| M213 | `provider.name` (max 256) / `provider.url` | dropped | The site name of a link preview, such as "YouTube", is lost. | as table header (Embed Provider Structure) |
| M214 | `author.name` (max 256) / `author.url` / `author.icon_url` / `author.proxy_icon_url` | dropped | The embed author, such as the poster of a quoted post, is lost. | as table header (Embed Author Structure) |
| M215 | `fields[].name` (max 256) / `fields[].value` (max 1024) / `fields[].inline`; up to 25 fields | dropped | All structured bot output in fields is lost, including AutoMod details (M100) and poll results (M122). | as table header (Embed Field Structure) |
| M216 | `reference_id` | dropped | The message an embed was generated from is lost. | as table header |
| M217 | `content_scan_version` | dropped | Lost. | as table header |
| M218 | `flags` (`1<<4` CONTAINS_EXPLICIT_MEDIA, `1<<5` CONTENT_INVENTORY_ENTRY, `1<<6` CONTAINS_GORE_CONTENT, `1<<7` CONTAINS_SELF_HARM_CONTENT) | dropped | Sensitive-media markers are lost. | as table header (Embed Flags) |
| M219 | Mention tokens inside embed text | partial | `<@id>`, `<@&id>` and `<#id>` inside embed titles and descriptions stay raw. | `embed_summary` does not call `readable_content` (`crates/discord-client/src/model.rs:267-273`), and `name_mentions` rewrites only `content` and `reply_preview` (`crates/discord-mcp-server/src/tools.rs:611-616`). |
| M220 | Embed text length | limit | A full description of up to 4096 chars is returned per embed. | No truncation (`crates/discord-client/src/model.rs:267-273`). Docs: title max 256, description max 4096, 6000 combined across all embeds of a message. |
| M221 | Embeds on a forward's outer message | dropped | See M43. | `embeds` reads `body`, which is the snapshot when forwarded (`crates/discord-client/src/model.rs:210,237`). |

## 1g. Components (type values from https://docs.discord.food/resources/components; `components` is never read, M65)

**Closes when** — Every component type is readable, V2 included, and each component is addressable by id or custom_id.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| M222 | 1 ACTION_ROW | dropped | Layout is lost. | as table header |
| M223 | 2 BUTTON `label` / `emoji` / `style` / `disabled` | dropped | Button text, such as "Verify", is lost. | as table header |
| M224 | 2 BUTTON style 5 LINK `url` | dropped | URLs a bot puts only on a link button are lost. | as table header |
| M225 | 2 BUTTON style 6 PREMIUM `sku_id` | dropped | Lost. | as table header |
| M226 | 3 STRING_SELECT `placeholder` / `options[].label` / `options[].description` / `options[].emoji` / `options[].default` | dropped | Menu choices are lost. | as table header |
| M227 | 5 USER_SELECT `placeholder` / `default_values` | dropped | Lost. | as table header |
| M228 | 6 ROLE_SELECT `placeholder` / `default_values` | dropped | Lost. | as table header |
| M229 | 7 MENTIONABLE_SELECT `placeholder` / `default_values` | dropped | Lost. | as table header |
| M230 | 8 CHANNEL_SELECT `placeholder` / `default_values` | dropped | Lost. | as table header |
| M231 | 9 SECTION (`components` plus `accessory`) | dropped | V2 section text is lost. | as table header |
| M232 | 10 TEXT_DISPLAY `content` (1-4000 chars) | dropped | The main text of every Components V2 message is lost. | as table header |
| M233 | 11 THUMBNAIL `media.url` / `description` / `spoiler` | dropped | Lost. | as table header |
| M234 | 12 MEDIA_GALLERY `items[].media.url` / `items[].description` / `items[].spoiler` | dropped | V2 images and their alt text are lost. | as table header |
| M235 | 13 FILE `file.url` / `name` / `size` / `spoiler` | dropped | V2 file components are lost. | as table header |
| M236 | 14 SEPARATOR `divider` / `spacing` | dropped | Lost. | as table header |
| M237 | 16 CONTENT_INVENTORY_ENTRY | dropped | Activity-feed entries are lost. | as table header |
| M238 | 17 CONTAINER `components` / `accent_color` / `spoiler` | dropped | All nested V2 content is lost. | as table header |
| M239 | 20 CHECKPOINT_CARD | dropped | Lost. | as table header |
| M240 | Component `id` (32-bit) / `custom_id` | dropped | Components cannot be addressed. | as table header (Anatomy of a Component) |

## 1h. Poll (fields from https://docs.discord.food/resources/message#poll-object; `poll` is never read, M68)

**Closes when** — A poll exposes question, answers, expiry, multiselect, layout and results, and results update on vote events.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| M241 | `question.text` (max 300 chars) | dropped | A poll post reads as empty. | as table header |
| M242 | `answers[].answer_id` | dropped | Lost. | as table header |
| M243 | `answers[].poll_media.text` (max 55 chars) | dropped | The answer options are lost. | as table header |
| M244 | `answers[].poll_media.emoji` | dropped | Lost. | as table header |
| M245 | `expiry` | dropped | Callers cannot tell whether the poll is still open. | as table header |
| M246 | `allow_multiselect` | dropped | Lost. | as table header |
| M247 | `layout_type` (1 DEFAULT, 2 IMAGE_ONLY_ANSWERS) | dropped | Lost. | as table header |
| M248 | `results.is_finalized` | dropped | Lost. | as table header |
| M249 | `results.answer_counts[].id` / `count` | dropped | Vote tallies are lost. | as table header |
| M250 | `results.answer_counts[].me_voted` | dropped | The account's own vote is lost. | as table header |
| M251 | Gateway MESSAGE_POLL_VOTE_ADD / MESSAGE_POLL_VOTE_REMOVE (`user_id`, `channel_id`, `message_id`, `guild_id`, `answer_id`) | missing | A cached body's `poll.results` never changes after it is stored. | The message dispatch arms are MESSAGE_CREATE, UPDATE, DELETE, DELETE_BULK and four reaction events (`crates/discord-client/src/inbox/reduce.rs:445-469`). https://docs.discord.food/topics/gateway-events |

## 1i. Reactions (`format!("{} {count}", r["emoji"]["name"].string())`, `crates/discord-client/src/model.rs:238-244`)

**Closes when** — A reaction exposes emoji id and animated flag, normal and burst counts, and the account's own state.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| M252 | `emoji.id` | dropped | Custom emoji reactions show only a name. Two custom emoji with the same name cannot be told apart. | as table header | — |
| M253 | `emoji.animated` | dropped | Lost. | as table header | — |
| M254 | `emoji.name` is `null` | limit | The reaction shows as a leading space and a count. | `.string()` returns `""` for non-strings (`crates/discord-client/src/json.rs:18-20`), so the output is `" N"`. | — |
| M255 | `count` | partial | Normal and super-reaction counts are merged. | Rendered as one total, defaulting to 0 (`crates/discord-client/src/model.rs:241`). | — |
| M256 | `count_details.normal` / `count_details.burst` | dropped | The split is kept in the cache but never returned. | Not read in `crates/discord-client/src/model.rs:238-244`. The store keeps both up to date (`crates/discord-client/src/inbox/reduce.rs:136-138`). | — |
| M257 | `me` / `me_burst` | dropped | Whether the account itself reacted is unknown. | Not read in `crates/discord-client/src/model.rs:238-244`. Updated in the store (`crates/discord-client/src/inbox/reduce.rs:139-141`). | — |
| M258 | `burst_colors` | dropped | Lost. | Not read anywhere. New store entries are created without it (`crates/discord-client/src/inbox/reduce.rs:125-126`). https://docs.discord.food/resources/message (Reaction Structure) | — |
| M259 | Gateway reaction `type` (0 NORMAL, 1 BURST) | partial | If only `type` arrives, a super reaction is counted under `count_details.normal` and `me`. | Super reactions are detected from `data["burst"] == true` (`crates/discord-client/src/inbox/reduce.rs:90`). The documented Message Reaction Add and Remove structures list `type`, not `burst` (https://docs.discord.food/topics/gateway-events). | — |
| M260 | Gateway reaction `member` / `message_author_id` / other users' `user_id` | dropped | Who reacted is not recorded. Only counts change. | Only `emoji`, whether `user_id == my_id`, and `burst` are read (`crates/discord-client/src/inbox/reduce.rs:87-91`). | — |
| M261 | Gateway MESSAGE_REACTION_ADD_MANY | missing | Reactions that arrive batched are never applied to cached bodies, so cached counts can be too low. | The client identifies with `CAPABILITIES = 1_734_653` (`crates/discord-client/src/gateway/mod.rs:36,298`), which has bit 13 DEBOUNCE_MESSAGE_REACTIONS set. With it, clients "will receive a single Message Reaction Add Many event instead" of several Message Reaction Add events (https://docs.discord.food/topics/gateway, Gateway Capabilities). The reducer handles only ADD, REMOVE, REMOVE_EMOJI and REMOVE_ALL (`crates/discord-client/src/inbox/reduce.rs:459-469`). | — |
| M262 | Reaction emoji matching in the store | limit | Kept as written. | Two emoji match by `id` when both have one, else by `name` (`crates/discord-client/src/inbox/reduce.rs:102-106`). | — |
| M263 | Reaction entry removed at zero | limit | Kept as written. | An entry is removed when `count` reaches 0 (`crates/discord-client/src/inbox/reduce.rs:142-144`). A REMOVE for an emoji not in the list is ignored (`crates/discord-client/src/inbox/reduce.rs:129`). | — |
| M264 | Reactions on uncached messages | limit | Reaction events for messages outside the cache are discarded. | "reactions on messages the store never saw are dropped" (`crates/discord-client/src/inbox/store.rs:930-949`). | — |
| M265 | Reactions on pinned-message results | dropped | `discord_list_pins` never returns reactions. | Docs: each pin holds "The pinned message, without reactions key" (https://docs.discord.food/resources/message, Message Pin Structure). Both pin paths map `pin["message"]` (`crates/discord-client/src/api/rest.rs:164-167`, `cloudflare/src/discord.rs:211`). | Pin wire items omit reactions. Preserve unknown state or hydrate separately via eligible history. |

## 1j. Stickers (Sticker Item Structure `id`, `name`, `format_type` from https://docs.discord.food/resources/sticker)

**Closes when** — A sticker is structured (id, name, format_type) and is not a text marker inside content.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| M266 | Sticker rendering format | limit | The marker is mixed into `content`, so it cannot be told apart from a user who typed that text. | Appended to `content` as `[sticker: NAME]`, after one space when the content is not empty (`crates/discord-client/src/model.rs:258-263`). |
| M267 | `sticker_items[].id` | dropped | The sticker cannot be identified. | Only `name` is read (`crates/discord-client/src/model.rs:262`). |
| M268 | `sticker_items[].format_type` (PNG, APNG, LOTTIE, GIF) | dropped | Lost. | Only `name` is read (`crates/discord-client/src/model.rs:262`). |

## 1k. Pins and search wrappers

**Closes when** — Search and pin responses expose threads, members, analytics, indexing state and pin timestamps, and select hits by `hit`.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| M269 | Search `threads` array | dropped | Thread names for hits inside threads are lost. | Present in the trace (`GET v9 /guilds/{id}/messages/search`). Only `messages` and `total_results` are read (`crates/discord-client/src/api/rest.rs:136-143`, `cloudflare/src/discord.rs:189-199`, `crates/discord-client/src/inbox/read.rs:631-648`). | — |
| M270 | Search `members` array | dropped | Member data that comes with search hits is lost. | Present in the trace. Not read (same evidence as M269). | — |
| M271 | Search `analytics_id` | dropped | Lost. | Trace key `GET v9 /guilds/{id}/messages/search`. Not read (`crates/discord-client/src/api/rest.rs:136-143`). | F7 excludes emitting search analytics. The returned field can be ignored or retained as inert metadata. |
| M272 | Search `doing_deep_historical_index` | dropped | Callers cannot tell that Discord is still indexing history, so results may be incomplete without warning. | Trace key. Not read (`crates/discord-client/src/api/rest.rs:136-143`, `cloudflare/src/discord.rs:189-199`). | — |
| M273 | Search context on `discord_search_messages` | partial | The legacy search tool returns no surrounding messages. | `search_hits` picks the `hit == true` entry (`crates/discord-client/src/inbox/read.rs:636-639`). The native legacy search keeps the hit and discards the context (`.map(\|(hit, _)\| ...)`, `crates/discord-client/src/api/rest.rs:137-138`). `discord_inbox_search` keeps it (`crates/discord-client/src/inbox/read.rs:516`). | Current search documentation omits surrounding context. Preserve legacy groups where received. |
| M274 | Search group with several messages and no `hit` | dropped | Such a group produces no result at all on the native surfaces. | `.position(\|m\| m["hit"] == true).or_else(\|\| (messages.len() == 1).then_some(0))?` yields `None` and the group is skipped (`crates/discord-client/src/inbox/read.rs:636-639`). | Fixture covers robust parsing. Current search docs do not promise multi-message context groups. |
| M275 | Worker search hit selection | partial | When Discord returns a context group, the Worker returns its first message, which may not be the match. | `Message::from(hit.get(0).unwrap_or(hit))` (`cloudflare/src/discord.rs:194`), not by `hit == true`. | — |
| M276 | Pin `pinned_at` | dropped | When each message was pinned is not returned. | Native maps only `pin["message"]` (`crates/discord-client/src/api/rest.rs:164-167`). The Worker reads `pinned_at` only as a page cursor (`cloudflare/src/discord.rs:218-221`). | — |
| M277 | Native pins page size | limit | Native `discord_list_pins` returns at most 50 pins. | One request with `limit` 50 and no `has_more` loop (`crates/discord-client/src/api/rest.rs:157-168`). The Worker pages with `before = pinned_at` until `has_more` is false (`cloudflare/src/discord.rs:202-227`). | — |
| M278 | Thread search `first_messages` | partial | Only the text and sticker names of a forum post's first message are kept. Its attachments, embeds, author and `position` are dropped. | Each thread's preview is `truncate(&readable_content(m), 300)` (`crates/discord-client/src/model.rs:294-297`). | — |

## 1l. Markdown and token rendering (tokens from https://docs.discord.food/reference, Message Formatting)

**Closes when** — Every token class renders to readable text, output is distinguishable from user-typed text, and Worker and native agree.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| M279 | User mention `<@ID>` | partial | Uses `username`, not global name or nickname. A token whose user is not in `mentions` stays raw. | Replaced with `@username` only for users in that message's `mentions` (`crates/discord-client/src/model.rs:252-257`). |
| M280 | Legacy user mention `<@!ID>` | partial | Same limits as M279. | Same replacement (`crates/discord-client/src/model.rs:256`). Docs: deprecated, "should be handled like any other user mention". |
| M281 | Rewritten user mention loses the ID | limit | Two users with the same username cannot be told apart in text. | `<@ID>` becomes `@name` with no ID (`crates/discord-client/src/model.rs:254-256`). |
| M282 | Role mention `<@&ID>` | partial | Raw until the gateway has that guild's roles. | Named `@RoleName` from the gateway's in-memory `role_names` (`crates/discord-client/src/inbox/reduce.rs:940-941`), filled from READY and GUILD_CREATE roles (`crates/discord-client/src/inbox/reduce.rs:815-819`) and GUILD_ROLE_CREATE/UPDATE (`crates/discord-client/src/inbox/reduce.rs:331-334`). Applied by the native MCP server (`crates/discord-mcp-server/src/tools.rs:604-616`). Unknown IDs stay raw (test at `crates/discord-client/src/gateway/live.rs:194-197`). |
| M283 | Deleted role names | limit | A deleted role's token keeps rendering as its old name. | GUILD_ROLE_DELETE removes the role from `guilds[..].roles` and `my_roles` but not from `role_names` (`crates/discord-client/src/inbox/reduce.rs:342-350`). |
| M284 | Mention of the `@everyone` role (`<@&GUILD_ID>`) | limit | Renders as `@@everyone`. | `format!("@{}", ...)` (`crates/discord-client/src/inbox/reduce.rs:941`). The `@everyone` role's ID is the guild ID and its name is `"@everyone"` (https://docs.discord.food/topics/permissions; example guild at https://docs.discord.food/resources/guild). |
| M285 | Channel mention `<#ID>` | partial | Channels in guilds the session has not loaded stay raw. | Named from gateway channel state (`crates/discord-client/src/inbox/reduce.rs:943`). Guild channels are stored as `#name` (`crates/discord-client/src/inbox/reduce.rs:830-834`). |
| M286 | Channel mention of a channel in another guild (crossposts) | partial | Stays raw. | Same resolver as M285. `mention_channels`, which carries those channels, is dropped (M15). |
| M287 | Channel mention of a DM or group DM | limit | A DM token renders as `@alice, @bob` with no `#`. | Unnamed DMs are named from recipients as `@username` entries joined by `", "`, or bare IDs for unknown users (`crates/discord-client/src/inbox/reduce.rs:830-834,857-868`). |
| M288 | Channel first seen through a message | limit | `<#ID>` for such a channel renders as bare digits, or as the message author's name for a DM. | When MESSAGE_CREATE arrives for an unknown guild channel its name is set to the bare channel ID, and for an unknown DM to `@{author username}` (`crates/discord-client/src/inbox/reduce.rs:875-881`). |
| M289 | Role and channel resolution gating | limit | When READY takes longer than 5 s, tokens stay raw for that call. | Runs only if some text contains `<@&` or `<#`, and waits up to 5 s for READY (`Duration::from_secs(5)`, `crates/discord-client/src/gateway/mod.rs:157-168`). |
| M290 | Role and channel resolution on the Worker | missing | On the Worker, every `<@&ID>` and `<#ID>` stays raw in content, reply previews and thread previews. | The Worker builds `Message` at `cloudflare/src/discord.rs:142,194,211,242` and threads at `cloudflare/src/discord.rs:264`. Grep finds no `resolve_mentions` in `cloudflare/src`. |
| M291 | `Message.content` doc comment | present-mismatch | The schema promises `#channel` rendering that Worker results and native send and edit results never get. | "Mentions are shown as @name and #channel." (`crates/discord-client/src/model.rs:180`). `readable_content` rewrites only user mentions (`crates/discord-client/src/model.rs:249-265`). Channel naming happens later, only in the native MCP server. |
| M292 | Outputs not passed through role and channel resolution | partial | Embed strings, and the content of messages returned by send and edit, keep raw role and channel tokens. | `name_mentions` covers `content` and `reply_preview` (`crates/discord-mcp-server/src/tools.rs:611-616`) and is used by read, search, pins, recent mentions, inbox history and inbox search (`crates/discord-mcp-server/src/tools.rs:245,296,313,335,530,559`). Thread previews (`crates/discord-mcp-server/src/tools.rs:358-359`) and inbox previews (`crates/discord-mcp-server/src/tools.rs:506-507`) are resolved separately. `discord_send_message` and `discord_edit_message` return the `Message` directly (`crates/discord-mcp-server/src/tools.rs:421-426,443-448`). |
| M293 | Tokens cut by truncation | limit | A role or channel token split by the cut stays as a raw fragment such as `<@&1234...`. User mentions are rewritten before the cut and are not affected. | Previews are truncated before role and channel resolution (`crates/discord-client/src/model.rs:228,297`, `crates/discord-client/src/inbox/read.rs:765`). `mention_name` needs a closing `>` (`crates/discord-client/src/inbox/reduce.rs:936`). |
| M294 | Slash-command mention `</NAME:ID>`, `</NAME SUBCOMMAND:ID>`, `</NAME GROUP SUBCOMMAND:ID>` | dropped | Shown raw. | `mention_name` matches only `<@&` and `<#` (`crates/discord-client/src/inbox/reduce.rs:932-935`). |
| M295 | Custom emoji `<:NAME:ID>` | dropped | Shown raw, with the ID. | Not handled (`crates/discord-client/src/model.rs:250-265`). |
| M296 | Animated custom emoji `<a:NAME:ID>` | dropped | Shown raw. | Not handled (`crates/discord-client/src/model.rs:250-265`). |
| M297 | Standard emoji (Unicode or `:NAME:`) | limit | Kept as written. | Passed through unchanged (`crates/discord-client/src/model.rs:251`). |
| M298 | Timestamp `<t:UNIX>` | dropped | Shown as a raw Unix-seconds token. | Not handled (`crates/discord-client/src/model.rs:250-265`). Docs: seconds, displayed in the reader's timezone and locale. |
| M299 | Styled timestamp `<t:UNIX:STYLE>`, styles `t T d D f F s S R` (`f` default) | dropped | Shown raw. A relative `R` time is not converted. | Not handled. |
| M300 | Guild navigation `<id:customize>` | dropped | Shown raw. | Not handled (Guild Navigation Types). |
| M301 | Guild navigation `<id:browse>` | dropped | Shown raw. | Not handled. |
| M302 | Guild navigation `<id:guide>` / deprecated `<id:home>` | dropped | Shown raw. | Not handled. |
| M303 | Guild navigation `<id:linked-roles>` / `<id:linked-roles:ROLE_ID>` | dropped | Shown raw. | Not handled. |
| M304 | Email `<USERNAME@DOMAIN>` (optional `mailto:` and headers) | limit | Kept raw with angle brackets. | Passed through (`crates/discord-client/src/model.rs:250-265`). |
| M305 | Phone `<+NUMBER>` (optional `tel:` / `sms:`) | limit | Kept raw. | Passed through. |
| M306 | Spoiler `\|\|text\|\|` | limit | The pipes are kept and the hidden text is returned in clear. | No markdown processing (`crates/discord-client/src/model.rs:250-265`). |
| M307 | Other markdown (bold, italics, underline, strikethrough, headers, `-#` subtext, lists, block quotes, code blocks, masked links `[text](url)`) | limit | Returned as raw markdown source. | No markdown processing (`crates/discord-client/src/model.rs:250-265`). |
| M308 | `@everyone` / `@here` text | limit | Text and effect can differ. | Kept as literal text. `mention_everyone` is dropped (M10). |

## 1m. Truncation lengths and preview formats

**Closes when** — Truncation is grapheme-safe and uniform per surface, and every preview renders non-text messages.

| Req | Discord does | Today | What a caller loses | Evidence |
|---|---|---|---|---|
| M309 | `truncate` algorithm | limit | Counts code points, not grapheme clusters, so it can split emoji ZWJ sequences or combining marks. The result is up to `max_chars + 3` chars. | Cuts at the `max_chars`-th Unicode scalar value (`char_indices().nth`) and appends ASCII `...` (`crates/discord-client/src/model.rs:315-320`). |
| M310 | `reply_preview` length | limit | Longer replied-to text is cut. | 200 chars (`crates/discord-client/src/model.rs:228`). |
| M311 | `reply_preview` format | limit | Uses the bare username, unlike `author`. | `"{username}: {text}"` (`crates/discord-client/src/model.rs:229`). |
| M312 | Thread or forum `first_message` length | limit | Forum post bodies over 300 chars are cut. | 300 chars (`crates/discord-client/src/model.rs:297`). |
| M313 | Inbox `preview` length | limit | Inbox rows show at most 120 chars of `content`. | `chars().take(120)` plus `...` when `chars().count() > 120` (`crates/discord-client/src/inbox/read.rs:765-770`), separate from `truncate`. |
| M314 | Inbox `preview` format | limit | Previews of attachment-only, embed-only, V2 or poll messages are `author: ` with no text. Sticker names and forwarded snapshot text are the exceptions. | `"{author}: {text}{ellipsis}"` where `author` is `display_name (@username)` (`crates/discord-client/src/inbox/read.rs:771`, `crates/discord-client/src/model.rs:216-219`). Only `Message.content` is used. |
| M315 | Message `content` length | limit | Full content is returned. | Not truncated (`crates/discord-client/src/model.rs:222`). |

## 1n. What the inbox store keeps and loses

**Closes when** — The cache returns what it stored or states what it discarded, and search covers snapshots, embeds, attachments, polls and V2 text.

| Req | Discord does | Today | What a caller loses | Evidence | Disposition |
|---|---|---|---|---|---|
| M316 | Stored message body | partial | Every dropped field in this section exists on disk but never reaches an inbox tool output. | The full raw JSON body is stored in `message.body` (`crates/discord-client/src/inbox/store.rs:48-56,872-883`). Every inbox read goes through `Message::from` (`crates/discord-client/src/inbox/model.rs:307-316`, `crates/discord-client/src/inbox/read.rs:479,514,516,764`). | — |
| M317 | Deleted messages | dropped | The content of a deleted message is erased from the cache. Only a tombstone remains. | MESSAGE_DELETE and MESSAGE_DELETE_BULK (`crates/discord-client/src/inbox/reduce.rs:451-458`) overwrite the body with `'{}'`, set `deleted = 1` and delete the mention row (`crates/discord-client/src/inbox/store.rs:761-778`). | — |
| M318 | Tombstones are permanent | limit | A later fetch or edit never repopulates a deleted row. | `upsert_fetched` returns early for a deleted row (`crates/discord-client/src/inbox/store.rs:861`), and so does `patch_message` (`crates/discord-client/src/inbox/store.rs:901`). | — |
| M319 | Partial rows (an update seen before the create) | limit | The message is invisible until a full body arrives. | MESSAGE_UPDATE for an unknown message stores only the patch as `partial = 1` (`crates/discord-client/src/inbox/store.rs:900-913`). Partial rows are excluded from single reads (`crates/discord-client/src/inbox/store.rs:296`), `latest` (`:307`), history (`:328`) and search (`:359`). | — |
| M320 | MESSAGE_UPDATE merge | limit | Nested objects in an update replace the stored ones whole. | Top-level fields of the update replace the stored ones (`body.extend(fields.clone())`, `crates/discord-client/src/inbox/store.rs:907-909`). | — |
| M321 | Messages in large guilds | limit | No body is cached for those messages until a page is fetched. | "In large guilds Discord sends new message IDs this way instead of MESSAGE_CREATE": PASSIVE_UPDATE_V2 only advances `last_message_id` (`crates/discord-client/src/inbox/reduce.rs:403-419`). | — |
| M322 | Cache purge when access is lost | limit | Cached content for that channel is gone. | When a scope loses view or history, `purge` deletes its `message`, `mention`, `coverage` and `cursor` rows (`crates/discord-client/src/inbox/store.rs:797-803,835-843`). | — |
| M323 | Cache search matches only `$.content` | limit | Forwarded text (inside `message_snapshots`), embed text, attachment names, poll questions and V2 TEXT_DISPLAY text are never matched. | `instr(lower(json_extract(g.body, '$.content')), lower(?3)) > 0` (`crates/discord-client/src/inbox/store.rs:360`). | — |
| M324 | Cache search case folding | limit | Folds ASCII only, so non-ASCII text matches case-sensitively. | SQLite `lower()` (`crates/discord-client/src/inbox/store.rs:360`). https://www.sqlite.org/lang_corefunc.html#lower | — |
| M325 | Cache search results carry no context | limit | Fallback cache results have no surrounding messages. | Cache hits are built with `context: Vec::new()` (`crates/discord-client/src/inbox/read.rs:476-482`). | Current upstream search does not promise context. Local context requires history access and coverage. |
| M326 | Search page size | limit | At most 25 hits per page, and no next cursor past offset 9975. | `SEARCH_PAGE = 25` and `MAX_SEARCH_OFFSET = 9975` (`crates/discord-client/src/inbox/model.rs:15,17`), used at `crates/discord-client/src/inbox/read.rs:413,469,519-521`. | — |

