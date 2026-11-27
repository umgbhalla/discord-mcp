# Synthetic Discord fixtures

Every JSON file is an example Discord payload for a mocked transport. IDs,
names, timestamps, text, signatures, and session values are synthetic. Media
URLs are inert. Discord URLs in resume and link fields are protocol values
for URL validation. Feed them to an offline test transport. REST files contain
one HTTP body each. Message suites are arrays shaped as List Messages
responses. Gateway files contain one event envelope each. The close files
represent the WebSocket adapter input `{code, reason}` or `null` for a close
frame without status. WebSocket close frames are binary control frames with
no Discord JSON envelope.

Dispatch sequences are illustrative. Use consecutive sequence numbers when
combining independent fixtures. A normal startup test can send `hello`,
`ready`, `ready-supplemental`, then `message-create` and `message-update`.
The alternate CREATEs, READY variants, delete paths, reaction paths, and
relationship transitions are separate scenarios. Preserve sequences when
testing deliberate duplicates or gaps. Use the READY guild and channel
scopes when exercising access or replay. READY contains one blocked author.
Use the blocked CREATE variant to check that a direct mention from that author
does not increment the count.

For throttling, set HTTP status externally. Use 202 with either indexing body,
and 429 with the shared, user, or global rate-limit body. Run each 429
body-only and with `Retry-After` and the matching `X-RateLimit-Scope`
(`shared`, `user`, or `global`). Assert one upstream attempt and the returned
delay. Only the names ending in `-request` represent outgoing bodies.

For single-message reads with a user credential, request ID
`1985523115622400405` in channel `1985523115622400006` with the `around`
parameter on List Messages. Use the three `message-lookup-*` bodies to prove
that only an exact match succeeds, even when a response includes neighboring
messages. Use `message-single` for the bot direct fetch.

For passive read-state handling, send `message-ack` and then
`message-ack-stale-version`. The later dispatch sequence contains an older
read-state version. Verify that it cannot roll back the stored cursor or count.
Apply `message-ack-non-channel` to the matching read-state kind without changing
a channel cursor. Check that the mock transport recorded zero read-state
writes.

Files named `*-compatible` and `search-legacy-context` exercise decoder
behavior for shapes that are not promised on current Discord endpoints.
The forward compatibility file has more than the current one-snapshot
limit and an interactive component already disabled. The local message types
are client-rendering cases. The retired message types cover old history.
The poll variant exercises an enumerated layout and nullable expiry outside
current issuance.
The partial message variant exercises merge order when fields are absent.
`message-unknown-type-flag` intentionally uses future enum/bit values.

Shapes follow [Messages](https://docs.discord.food/resources/message),
[Components](https://docs.discord.food/resources/components),
[Cloud Uploads](https://docs.discord.food/topics/cloud-uploads),
[Channels](https://docs.discord.food/resources/channel),
[Read State](https://docs.discord.food/topics/read-state),
[Gateway Events](https://docs.discord.food/gateway/gateway-events),
[Opcode and Close Codes](https://docs.discord.food/gateway/opcodes-and-close-codes),
and [Rate Limits](https://docs.discord.food/topics/rate-limits).
See the [capability matrix](../../../../../docs/target/CAPABILITIES.md)
for credential and runtime acceptance. Row IDs identify behavior these
inputs exercise when a consumer asserts the result.

## REST

| Fixture | Register rows |
|---|---|
| [`attachment-upload-request.json`](rest/attachment-upload-request.json) | W17–W18, T83–T84 |
| [`auth-sessions.json`](rest/auth-sessions.json) | A21 |
| [`channel-post-data.json`](rest/channel-post-data.json) | R84, M278 |
| [`message-attachment-create-request.json`](rest/message-attachment-create-request.json) | M181, M192–M195, M198–M199, W18–W19 |
| [`message-attachment-upload-slots.json`](rest/message-attachment-upload-slots.json) | W17–W19, T83–T84 |
| [`message-attachments.json`](rest/message-attachments.json) | M158, M178–M200, T36 |
| [`message-components-v1.json`](rest/message-components-v1.json) | M65, M222–M230, M240 |
| [`message-components-v2.json`](rest/message-components-v2.json) | M65, M160, M231–M240 |
| [`message-embeds.json`](rest/message-embeds.json) | M202–M220 |
| [`message-flags.json`](rest/message-flags.json) | M2, M15, M145–M157, M161–M162, M164 |
| [`message-formatting.json`](rest/message-formatting.json) | M219–M220, M279–M308, M309–M315, T37–T39 |
| [`message-forward-compatible.json`](rest/message-forward-compatible.json) | M33–M43, M201, M221 |
| [`message-list.json`](rest/message-list.json) | R1–R9, T32–T39 |
| [`message-lookup-empty.json`](rest/message-lookup-empty.json) | M74–M75, R12–R13, T6–T7 |
| [`message-lookup-hit.json`](rest/message-lookup-hit.json) | M74–M75, R12–R13, T6–T7 |
| [`message-lookup-miss.json`](rest/message-lookup-miss.json) | M74–M75, R12–R13, T6–T7 |
| [`message-poll-layout-compatible.json`](rest/message-poll-layout-compatible.json) | M245, M247 |
| [`message-polls.json`](rest/message-polls.json) | M68, M241–M250 |
| [`message-reactions.json`](rest/message-reactions.json) | M252–M258 |
| [`message-references.json`](rest/message-references.json) | M15, M23–M42, M95, M145–M149, M159, M198–M199, M286 |
| [`message-single.json`](rest/message-single.json) | M61, M73–M75, R12–R13, T6–T7 |
| [`message-stickers.json`](rest/message-stickers.json) | M66–M67, M266–M268, T37 |
| [`message-types-local-compatible.json`](rest/message-types-local-compatible.json) | M126–M127, M142 |
| [`message-types-retired-compatible.json`](rest/message-types-retired-compatible.json) | M109–M110, M119, M121, M132–M133, M139 |
| [`message-types.json`](rest/message-types.json) | M1, M18–M19, M45–M54, M57–M58, M60, M62–M64, M69, M76–M108, M111–M118, M120, M122–M125, M128–M131, M134–M138, M140–M141, M143–M144, M163 |
| [`message-unknown-type-flag.json`](rest/message-unknown-type-flag.json) | M1–M2 |
| [`pins-last-page.json`](rest/pins-last-page.json) | M276, R52–R54, T58–T60 |
| [`pins-page.json`](rest/pins-page.json) | M276–M277, R50–R54, T58–T60 |
| [`poll-answer-voters.json`](rest/poll-answer-voters.json) | R87 |
| [`preload-messages-request.json`](rest/preload-messages-request.json) | R10 |
| [`preload-messages.json`](rest/preload-messages.json) | M265, R9–R10 |
| [`rate-limit-429.json`](rest/rate-limit-429.json) | T11, T13–T15, T87, T106, T110, T120 |
| [`rate-limit-global-429.json`](rest/rate-limit-global-429.json) | T13–T15, T106, T110 |
| [`rate-limit-user-429.json`](rest/rate-limit-user-429.json) | T13–T15, T106, T110 |
| [`reaction-users.json`](rest/reaction-users.json) | R86 |
| [`recent-mentions.json`](rest/recent-mentions.json) | R56–R61, N44–N45, N118, T61 |
| [`search-empty.json`](rest/search-empty.json) | R46–R47, T54, T57 |
| [`search-indexed-private.json`](rest/search-indexed-private.json) | R14, R46, T53 |
| [`search-indexed.json`](rest/search-indexed.json) | M269–M272, M275, R14–R16, R46–R47, T54–T57, T113 |
| [`search-indexing-202-zero.json`](rest/search-indexing-202-zero.json) | R44–R45, N147, T110 |
| [`search-indexing-202.json`](rest/search-indexing-202.json) | R44–R45, T13, T15, T110 |
| [`search-legacy-context.json`](rest/search-legacy-context.json) | M273–M275, M325, R17, T54–T56, T113 |
| [`search-tabs-request.json`](rest/search-tabs-request.json) | R48–R49 |
| [`search-tabs.json`](rest/search-tabs.json) | R48–R49 |
| [`thread-search.json`](rest/thread-search.json) | M278, R62–R76, T62–T65 |

## Gateway

| Fixture | Register rows |
|---|---|
| [`channel-create-group-dm.json`](gateway/channel-create-group-dm.json) | G159, N106–N108 |
| [`channel-create.json`](gateway/channel-create.json) | G158, G160, N81, N87–N92 |
| [`channel-delete.json`](gateway/channel-delete.json) | G161, N20, M322 |
| [`channel-info-bot.json`](gateway/channel-info-bot.json) | G116, G201. [Discord's bot reference](https://docs.discord.com/developers/events/gateway-events#channel-info) specifies integer seconds. |
| [`channel-info.json`](gateway/channel-info.json) | G116, G201 |
| [`channel-member-count-update.json`](gateway/channel-member-count-update.json) | G114, G203 |
| [`channel-pins-ack.json`](gateway/channel-pins-ack.json) | G206, N10, N28 |
| [`channel-pins-update.json`](gateway/channel-pins-update.json) | G205, N11, N29 |
| [`channel-recipient-add.json`](gateway/channel-recipient-add.json) | G207, N106 |
| [`channel-recipient-remove.json`](gateway/channel-recipient-remove.json) | G208, N106 |
| [`channel-statuses.json`](gateway/channel-statuses.json) | G111, G202 |
| [`channel-sync.json`](gateway/channel-sync.json) | G113, G199, N80–N82 |
| [`channel-unread-update.json`](gateway/channel-unread-update.json) | G204, N32 |
| [`channel-update-partial.json`](gateway/channel-update-partial.json) | G200 |
| [`channel-update.json`](gateway/channel-update.json) | M322, G158, G160, N80–N82, T108 |
| [`close-1000.json`](gateway/close-1000.json) | G12, G47–G48 |
| [`close-1001.json`](gateway/close-1001.json) | G12, G47 |
| [`close-4000.json`](gateway/close-4000.json) | G120, G47, A23 |
| [`close-4001.json`](gateway/close-4001.json) | G121, G47, A23 |
| [`close-4002.json`](gateway/close-4002.json) | G122, G47, A23 |
| [`close-4003.json`](gateway/close-4003.json) | G123, G47, A23 |
| [`close-4004.json`](gateway/close-4004.json) | G124, G125, A23 |
| [`close-4005.json`](gateway/close-4005.json) | G126, G47, A23 |
| [`close-4007.json`](gateway/close-4007.json) | G127, G47, A23 |
| [`close-4008.json`](gateway/close-4008.json) | G128, G47, A23 |
| [`close-4009.json`](gateway/close-4009.json) | G129, G47, A23 |
| [`close-4010.json`](gateway/close-4010.json) | G130, G47, A23 |
| [`close-4011.json`](gateway/close-4011.json) | G131, G47, A23 |
| [`close-4012.json`](gateway/close-4012.json) | G132, G47, A23 |
| [`close-4013.json`](gateway/close-4013.json) | G133, G47, A23 |
| [`close-4014.json`](gateway/close-4014.json) | G134, G47, A23 |
| [`close-4015.json`](gateway/close-4015.json) | G135, G47, A23 |
| [`close-4016.json`](gateway/close-4016.json) | G136, G47, A23 |
| [`close-empty.json`](gateway/close-empty.json) | G11 |
| [`guild-create.json`](gateway/guild-create.json) | G165–G167, N58, N82, N94 |
| [`guild-delete-left.json`](gateway/guild-delete-left.json) | G170, N20, M322 |
| [`guild-delete.json`](gateway/guild-delete.json) | G169, N94–N95, M322 |
| [`guild-feature-ack.json`](gateway/guild-feature-ack.json) | G240, N30 |
| [`guild-member-add.json`](gateway/guild-member-add.json) | G244 |
| [`guild-member-remove.json`](gateway/guild-member-remove.json) | G245, M322 |
| [`guild-member-update.json`](gateway/guild-member-update.json) | G173, N46, N82, N153 |
| [`guild-members-chunk.json`](gateway/guild-members-chunk.json) | G85–G94, G174, R109, T76 |
| [`guild-role-create.json`](gateway/guild-role-create.json) | G171, N46, N153 |
| [`guild-role-delete.json`](gateway/guild-role-delete.json) | G172, N46, N153 |
| [`guild-role-update.json`](gateway/guild-role-update.json) | G171, N46, N153 |
| [`guild-update.json`](gateway/guild-update.json) | G168, N58, N92 |
| [`heartbeat-ack.json`](gateway/heartbeat-ack.json) | G27–G28, G35 |
| [`heartbeat-request.json`](gateway/heartbeat-request.json) | G29, G34, G36, G61–G62 |
| [`hello.json`](gateway/hello.json) | G19–G24, G30–G32, A56, N139 |
| [`invalid-session-not-resumable.json`](gateway/invalid-session-not-resumable.json) | G44, G46, A56, A63 |
| [`invalid-session-resumable.json`](gateway/invalid-session-resumable.json) | G44, G46, A56, A63 |
| [`last-messages.json`](gateway/last-messages.json) | G109, G281 |
| [`message-ack-incomplete.json`](gateway/message-ack-incomplete.json) | G156–G157, N21–N27 |
| [`message-ack-non-channel.json`](gateway/message-ack-non-channel.json) | G157, N22 |
| [`message-ack-stale-version.json`](gateway/message-ack-stale-version.json) | G156–G157, N21, N24, N27 |
| [`message-ack.json`](gateway/message-ack.json) | G156–G157, N21–N27 |
| [`message-create-blocked.json`](gateway/message-create-blocked.json) | G141, N40 |
| [`message-create-dm.json`](gateway/message-create-dm.json) | G140–G141, N40–N42, N107 |
| [`message-create-ephemeral.json`](gateway/message-create-ephemeral.json) | M152, M189, G142, N43 |
| [`message-create-group-dm.json`](gateway/message-create-group-dm.json) | G140, N41, N106 |
| [`message-create-loading.json`](gateway/message-create-loading.json) | M152–M153, G142 |
| [`message-create-own-poll-result.json`](gateway/message-create-own-poll-result.json) | M122, G144, N53 |
| [`message-create-own.json`](gateway/message-create-own.json) | G144, N53 |
| [`message-create.json`](gateway/message-create.json) | M4–M7, M11–M13, M174–M176, G138–G139, N44, N55, N115 |
| [`message-delete-bulk.json`](gateway/message-delete-bulk.json) | M317–M318, G150, N52 |
| [`message-delete.json`](gateway/message-delete.json) | M317–M318, G148–G149, N52 |
| [`message-poll-vote-add.json`](gateway/message-poll-vote-add.json) | M251, G276 |
| [`message-poll-vote-remove.json`](gateway/message-poll-vote-remove.json) | M251, G277 |
| [`message-reaction-add-many.json`](gateway/message-reaction-add-many.json) | M261, G278, G436 |
| [`message-reaction-add-normal.json`](gateway/message-reaction-add-normal.json) | M259–M260, M262, M264, G151–G154 |
| [`message-reaction-add.json`](gateway/message-reaction-add.json) | M259–M260, M262, M264, G151–G154 |
| [`message-reaction-remove-all.json`](gateway/message-reaction-remove-all.json) | G155, M263 |
| [`message-reaction-remove-emoji.json`](gateway/message-reaction-remove-emoji.json) | G155, M262–M263 |
| [`message-reaction-remove.json`](gateway/message-reaction-remove.json) | M259, M262–M264, G151–G152, G154 |
| [`message-update-partial-compatible.json`](gateway/message-update-partial-compatible.json) | M44, M319–M320, G145–G147 |
| [`message-update.json`](gateway/message-update.json) | M73, M320, G145–G147, N51 |
| [`passive-update-v1.json`](gateway/passive-update-v1.json) | G313, N33 |
| [`passive-update-v2.json`](gateway/passive-update-v2.json) | G175, G437, N34–N38, M321 |
| [`rate-limited.json`](gateway/rate-limited.json) | G58, G182 |
| [`reaction-notification-sent.json`](gateway/reaction-notification-sent.json) | G279 |
| [`ready-bot.json`](gateway/ready-bot.json) | G80–G81, G356, G361, G371–G377, G389, G402 |
| [`ready-legacy.json`](gateway/ready-legacy.json) | G356, G358–G375, G386, N1–N19, N94, N107–N108 |
| [`ready-partial.json`](gateway/ready-partial.json) | G359–G362, G366, G370, G426–G427, G434, N16–N19 |
| [`ready-supplemental.json`](gateway/ready-supplemental.json) | G181, G417–G424, G429, N97 |
| [`ready.json`](gateway/ready.json) | G137, G356–G377, G379–G388, G391–G408, G414–G416, G426–G429, G431, G433–G434, N1–N19, N49–N50, N56–N65, N94, N102, T68–T71 |
| [`recent-mention-delete.json`](gateway/recent-mention-delete.json) | G280, W76 |
| [`reconnect.json`](gateway/reconnect.json) | G43, G46, A56, A63 |
| [`relationship-add-blocked.json`](gateway/relationship-add-blocked.json) | G178, N40, N102 |
| [`relationship-add-friend.json`](gateway/relationship-add-friend.json) | G178, N103, N105 |
| [`relationship-add.json`](gateway/relationship-add.json) | G178, N103–N105 |
| [`relationship-remove.json`](gateway/relationship-remove.json) | G179, N102–N105 |
| [`relationship-update.json`](gateway/relationship-update.json) | G294, N101 |
| [`resumed.json`](gateway/resumed.json) | G37–G42, G45, G54 |
| [`thread-create.json`](gateway/thread-create.json) | G162–G163, N54, N84–N87 |
| [`thread-delete.json`](gateway/thread-delete.json) | G161, M322, N20 |
| [`thread-list-sync.json`](gateway/thread-list-sync.json) | G164, N84–N87 |
| [`thread-member-update.json`](gateway/thread-member-update.json) | G177, G214, N75–N76 |
| [`thread-members-update.json`](gateway/thread-members-update.json) | G215, N84–N85, M322 |
| [`thread-update.json`](gateway/thread-update.json) | G162, N84–N87 |
| [`unknown-event.json`](gateway/unknown-event.json) | G117, G119, T96 |
| [`user-guild-settings-update.json`](gateway/user-guild-settings-update.json) | G176, N47, N56–N74, N77–N79 |
| [`user-non-channel-ack.json`](gateway/user-non-channel-ack.json) | G336, N31 |
