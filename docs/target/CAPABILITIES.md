# Discord capability and verification

Find the requirement ID in the [register](requirements/README.md), apply the
narrowest matching line here, and check the row's Disposition note. This
matrix records upstream permission separately from current route wiring.
[Trace][trace] refers to one desktop user session. A 200 establishes that
the account obtained a response. A 204 establishes an empty success. A 403
or 404 alone cannot establish credential eligibility or a success shape.
No authenticated upstream requests were made for this pass. Each register
row’s Evidence cell supplies its specific route, event, or code location.
When a grouped line gives different support by scope, check that row’s route
and its credential restrictions before applying the result.

| Mark | Meaning |
|---|---|
| **S** | Supported for the credential where the cited scope, grant, intent, or feature applies. |
| **U** | Unsupported for the credential or target policy as specified in the line. |
| **?** | Unknown from the evidence. Preserve data received and require live evidence before advertising availability. |
| **—** | A local or MCP behavior with no separate upstream credential operation. |
| **F** | `fixture` acceptance. Assert the row's Effect at the actual SDK, reducer, cache, or MCP boundary. |
| **L** | `live-required` for eligibility, event delivery, host connectivity, grants, or measurement. |

**Native** is a regular user token through the native SDK. **Worker** is the
same credential class through hosted HTTP MCP and the account object. An
S for the Worker describes eligibility. Egress, session continuity, and
permissions from the chosen deployment still require live checks. Worker
MCP stays read-only. **Bot** is a normal bot token within its own guild and
DM scopes. The bot column describes upstream capability. The current
integration uses a user token. A bot adapter would need separate credential
selection, Bot authorization and the appropriate Gateway intents. Scoped
OAuth2, webhook tokens, suspended-user tokens and pre-auth flows use
different credentials.

Replay the [fixture corpus][fixtures] through the real adapter. Assert
method, path, parameters, and response. For Gateway, replay through session
handling and verify the reducer state, including after restart where the row
requires it. Assert zero outgoing acknowledgments and settings writes on
passive reads. For 429, assert one attempt and report upstream retry_after.
Live results should record host, credential class, route or event, API
version, scope, grants or intents, outcome, and whether it persisted.

## 01 Message metadata

| Family or exception | Native | Worker | Bot | Transport | Evidence | Acceptance |
|---|---|---|---|---|---|---|
| §1a M1–M75 message body and projections | S | S | S with channel access and content intent where required | REST / Gateway | [Message object][message], [Gateway extensions][gateway-messages], [model/message.rs:43][model], [trace 18–19, 34, 51][trace-reads] | F preserve structured data and unknown enum values + L delivery by credential |
| M3–M7 scope and metadata | S on documented routes | S on documented routes | S for documented Gateway fields. ? for REST guild_id and private metadata | REST / Gateway | [Gateway extensions][gateway-messages], [model/message.rs:43][model] | F distinguish REST scope and Gateway extras, and keep metadata maps separate |
| M27–M43 replies and snapshots | S. One snapshot documented | S. One snapshot documented | S for delivered data with content access | REST / Gateway | [Message references][message], [model/message.rs:43][model] | F absent vs null reply, nested reply, outer fields, multi-snapshot decoding + L multiple upstream snapshots |
| M74–M75 exact single message | U for direct Get Message. S for List Messages lookup | U direct. S for List Messages lookup | S direct | REST | [Get Message][get-message], [api/rest/messages.rs:9][rest-messages], [discord.rs:356][worker-single], [trace 18][trace-reads] | F use exact ID after lookup and handle neighbor-only or empty result + L grants |
| §1b M76–M145 type and crosspost | S for delivered types | S for delivered types | S for accessible types. ? undocumented user/system cases | REST / Gateway | [Message types][message-types], [model/message.rs:43][model] | F raw enum and renderer cases + L delivery |
| M109–M110, M119, M121, M132–M133, M139 retired types 33, 34, 43, 45, 56, 57, 63 | ? legacy history | ? legacy history | ? legacy history | REST history → local renderer | [Message types][message-types] | F preserve or render historical records. No current event issuance is established |
| M126–M127, M142 local-only types 50, 51, 66 | U on wire | U on wire | U on wire | Local renderer | [Message types][message-types] | F synthetic type when renderer receives it |
| §1c M146–M164 flags | S on delivered data | S on delivered data | S on delivered data | REST / Gateway | [Message flags][message-flags], [model/message.rs:43][model] | F parse combinations and unknown bits + L ephemeral visibility |
| §1d M165–M177 author/member | S | S | S in its scopes | REST / Gateway | [Users][users], [Gateway extensions][gateway-messages], [model/message.rs:43][model] | F author forms, webhook identity and nullable member + L credential-dependent fields |
| §1e M178–M201 attachments | S | S receive. U for uploads through MCP | S in permitted scopes. ? user clip upload | REST / Gateway | [Attachment fields][attachments], [Cloud Uploads][uploads], [model/attachment.rs:4][model-attachment] | F receive/send-only fields, signed URL, voice and clip + L media expiry/retrieval |
| §1f M202–M221 embeds | S receive | S receive | S receive with content access. ? some user-only system kinds | REST / Gateway | [Embeds][embeds], [model/embed.rs:3][model-embed] | F all kinds, title-/description-only and media-only, nested fields + L special kinds |
| §1g M222–M240 components | S receive | S receive | S receive with content access. ? system 16/20 receipt | REST / Gateway | [Components][components], [model/message.rs:43][model] | F v1/v2 nesting and IDs + L system issuance |
| §1h M241–M251 polls and votes | S | S observe | S with applicable content and poll intents | REST / Gateway | [Polls][poll], [Gateway votes][gateway-votes], [inbox/reduce/message.rs:98][reduce-message] | F compatibility layout, unknown results, vote events + L delivery |
| §1i M252–M265 reactions | S in history and Gateway | S in history and Gateway | S documented counts and standard events in scope. ? debounced batch delivery | REST / Gateway | [Reactions][reactions], [reaction events][gateway-reactions], [inbox/store/messages.rs:263][store-reaction] | F emoji identity, counting, burst flags, add/remove/batch + L live burst and debounce |
| M265 and R9, wrapper omissions | U for reaction lists in documented pin, search and preload bodies | U on those bodies | U on those bodies | REST | [Messages][message], [Pins][pins] | F represent omitted lists as unavailable. Use a separate eligible lookup when requested |
| §1j M266–M268 stickers | S | S | S | REST / Gateway | [Stickers][stickers], [model/message.rs:79][model-content] | F four formats, raw identity and display |
| §1k M269–M278 pins/search/thread wrappers | S. Search context is legacy | S. Search context is legacy | S guild search and pins. S thread search with history | REST | [Search][search], [pins][pins], [thread search][thread-search], [inbox/read/search.rs:214][hit-selection], [trace 19, 21, 34][trace-reads] | F marked hits, missing fields, pin time, next cursor and forum starters + L indexing and scope |
| §1l M279–M308 text and tokens | S when content visible | S when content visible | S when content visible | REST / Gateway → local | [Formatting][formatting], [model/message.rs:79][model-content], [gateway/live.rs:140][live] | F preserve raw text and render only with authorized context |
| §1m M309–M315 previews and truncation | — | — | — | Local projection | [model/mod.rs:19][truncate], [inbox/read/inbox.rs:206][preview] | F character/token boundaries and lengths |
| §1n M316–M326 stored projection | S | S | — | REST / Gateway → SQLite | [inbox/store/messages.rs:109][store], [inbox/read/search.rs:26][inbox-search], [runtime design][runtime] | F sparse edits, tombstones, purge, coverage, search cursors + L passive coverage and Worker measurement |

## 02 REST

| Family or exception | Native | Worker | Bot | Transport | Evidence | Acceptance |
|---|---|---|---|---|---|---|
| Reads R1–R9 history and preload | S with view/history | S with view/history | S with view/history. Intent affects content | REST | [List Messages][list-messages], [api/rest/messages.rs:9][rest-messages], [inbox/read/history.rs:39][inbox-history], [trace 18][trace-reads] | F paging, ordering and body + L access |
| R10 preload last private messages | S | S upstream. Requires allowlisted read POST | U for personal preload | REST read POST | [Preload Messages][preload-messages], [inbox/read/mentions.rs:17][preload] | F POST body, no mutation + L eligibility |
| R11 OAuth2 DM history | U | U | U | REST | [List DM Messages][oauth-dm-messages] | F report unavailable. L with scoped OAuth2 and both users' authorization |
| R12–R13 direct Get Message | U direct. S exact List Messages lookup | U direct. S exact List Messages lookup | S | REST | [Get Message][get-message], [discord.rs:356][worker-single] | F exact match and inaccessible result + L permissions |
| R14–R47 search | S | S | S for guilds with message-content intent and history. U for user-only private search route | REST | [Search][search], [Discord bot search][official-search], [api/rest/search.rs:13][rest-search], [trace 34][trace-reads] | F filters, wrapper and errors + L indexing/grants |
| R48–R49 search tabs | S | S upstream. Requires allowlisted read POST | U for documented user-only tab routes | REST read POST | [Search by tab][search-tabs], [discord.rs:85][worker-get] | F independent tab cursors/counts + L eligibility |
| R50–R55 pins | S | S | S | REST | [Pins][pins], [api/rest/messages.rs:16][rest-pins], [discord.rs:497][worker-pins], [trace 19][trace-reads] | F pin timestamp cursor, terminal page and no ack + L endpoint and access |
| R56–R61 account mentions | S | S | U account inbox | REST | [Recent Mentions][recent-mentions], [api/rest/messages.rs:30][rest-mentions], [trace 51][trace] | F filters and pagination + L scope |
| R62–R76 thread search | S with history | S with history | S with history | REST | [Thread search][thread-search], [api/rest/channels.rs:43][rest-threads], [trace 21][trace-reads] | F tags, paging, forum starter and members + L index and grants |
| R77–R81 channel topic and active/archive threads | S for channel and permitted archives. U for application-only active variants | S/U same | S supported active/archive routes | REST | [Channels][channel], [Discord Threads][official-threads], [api/rest/channels.rs:13][rest-channels] | F route version and cursor type + L permission |
| R82–R83 list/get thread members | U | U | S, intent required where documented | REST | [Thread members][thread-members] | F credential selection/denial + L bot grants |
| R84–R90 post data, media, reactions, poll voters, interaction data, summaries and unfurl | S documented user routes. ? rollouts | S documented GET reads. Read POSTs require allowlist | S for normal reaction list/poll voters. ? other private variants | REST | [Channel post data][channel], [Messages][message], [discord.rs:85][worker-get] | F method/body and scope + L route and feature |
| R86–R87 reaction users and poll voters | S with channel access | S eligible read paths | S with channel access. Confirm burst reaction-list eligibility where used | REST | [List Reactions][reaction-users], [List Poll Answer Voters][poll-voters] | F assert array vs users wrapper, cursor and reaction type + L grants |
| R91–R94 personal private channels, message requests and DM lookup | S | S | U for user's list and requests. S direct lookup of bot's own existing DM | REST | [Private Channels][private-channels], [Get DM Channel][get-dm], [api/rest/channels.rs:24][rest-dms] | F DM/request fields and passive lookup + L access |
| R95–R99 channel/guild lists and top-read | S documented routes | S eligible reads | S channel and guild list and guild top-read. Confirm computed permissions with membership | REST | [List Guild Channels][list-guild-channels], [Guild Top Read Channels][guild-top-read], [api/rest/channels.rs:13][rest-channels] | F query and view/history grant + L parameter and route |
| R100–R102 invites, webhooks and calls | S on documented routes with grants | S on eligible read paths | S guild invite/webhook routes. U personal call/friend state. ? private variants | REST | [Invites][invites], [Webhooks][webhooks], [trace 31, 41][trace-guild] | F filtered results and no token projection + L ownership and grants |
| R103–R106 guild list/get/basic/preview | S | S | S public guild list/get/preview under grants. ? basic | REST | [Guilds][guilds], [api/rest/guilds.rs:7][rest-guilds], [discord.rs:399][worker-guilds] | F fields/paging + L exact route |
| R107–R108 application-only member list/query | U | U | S. List requires members intent | REST | [Guild member routes][guild-members], [discord.rs:563][worker-find] | F choose a user-capable route for account tools + L bot grants |
| R109–R112 guild member lookup and moderator search | S Gateway op 8 for lookup. S REST POST with MANAGE_GUILD for moderator search | S upstream. Gateway or allowed scoped POST | S op 8 with applicable intent. ? moderator POST variants | Gateway / REST read POST | [Member Search][guild-search], [op 8][request-members], [gateway/live.rs:155][request-code], [trace 33, 128][trace] | F nonce and chunk handling plus permission denial + L Worker path and grants |
| R113–R124 member/role/guild admin reads | S documented routes and grants | S read paths and grants | S official guild resources with grants. ? private member counts, profiles, bootstrap variants | REST | [Guilds][guilds], [Audit Log][audit-log], [Emoji][emoji], [Stickers][stickers], [trace 25–42][trace-guild] | F pagination and 204/403/404 + L exact variant, feature and grants |
| R125–R127 basic account and user | S | S | S for self and accessible user fields | REST | [Users][users], [api/rest/guilds.rs:7][rest-guilds], [discord.rs:348][worker-rest] | F field projection and identity match + L credential |
| R128–R140 profile and personal account state | S documented user account reads. ? saved-message compatibility and direct read-state REST | Same as Native on allowed read routes | U personal relationships, settings, notes, inbox and read state. ? lookup variants | REST / Gateway for read state | [Users][users], [Relationships][relationships], [Settings][settings], [Read State][read-state], [trace 48–59][trace-user] | F optional fields/errors and state shape + L route/feature |
| R141–R142 app and command index | S on observed routes | S on eligible paths | ? for these variants. Public application/command routes have separate contracts | REST | [Commands][commands], [Applications][applications], [trace 15–16, 24][trace] | F query and fields + L single/bulk eligibility |
| R143–R146 voice, stream preview and Stage | S on documented or observed scope | S on eligible reads | S official voice/Stage reads. ? preview/private variants | REST | [Voice][voice], [trace 46–47][trace] | F encoding/errors + L voice access |
| Writes W1–W15, W17–W30 messages and uploads | S with route grants. ? rollout extras | U by policy | S official operations. ? user activity, theme, checkpoint and clip extras | REST write | [Create Message][create-message], [Uploads][uploads], [api/rest/messages.rs:35][rest-send], [api/inbox.rs:103][inbox-reply] | F explicit writes, permission, nonce, ambiguity, one attempt on 429 + L confirmation |
| W16 rich embeds/components and W31 bulk delete | U | U | S with grants | REST write | [Create Message][create-message], [Bulk Delete][bulk-delete] | F capability selection. L if bot path is built |
| W32–W45 reactions, pins, polls, and related writes | S standard routes. ? rollout extras | U | S documented reaction, pin, crosspost and poll routes. ? burst creation grants and user extras | REST write | [Messages][message], [api/rest/messages.rs:131][rest-reactions] | F encoding/body and no analytics field for parity + L exact operation |
| W46–W55, W57–W68 channel, thread, membership and DM writes | S documented routes | U | S official channel/thread/admin and individual bot DM routes. U user group-DM/call/invite accept/guild join. ? private thread mute variants | REST write | [Channels][channel], [Guilds][guilds], [Permissions][permissions] | F credential, permissions and channel type + L grants |
| W56 typing | U scope F6 during passive work | U | S upstream. U passive scope | REST write | [Channels][channel], [F6/X157][identity] | F zero typing requests when reading |
| W69–W75, W77–W78 personal state writes | S upstream where entitled, explicit native contract only | U | U personal settings/relationships/notes/saved state. S documented current bot user edits in W74 | REST write | [Relationships][relationships], [Settings][settings], [trace 56, 140][trace] | F zero passive writes + L explicit native action if built |
| W76, W79–W81 ack and deletion | U by policy for acknowledgments | U | U user read state | REST write | [Read State][read-state], [Notifications][notification-center], [trace 20, 139][trace] | F no outgoing ack. W81 item deletion would need its own explicit native contract |
| W82–W94 interactions, voice, guild settings and webhooks | S documented user routes under grants. ? private variants | U | S public bot moderation, stage, roles, events and webhook management. U user interaction initiation and personal RSVP/stream controls. ? private variants | REST write | [Commands][commands], [Voice][voice], [Guilds][guilds], [Webhooks][webhooks] | F exact method/body and grants + L credential and outcome. Webhook execution may require a separate token |

## 03 Gateway

| Family or exception | Native | Worker | Bot | Transport | Evidence | Acceptance |
|---|---|---|---|---|---|---|
| §4.1 G1–G60 connect, encoding, heartbeat, resume and reconnect | S JSON and documented lifecycle. ? legacy payload compression by host/version | S JSON lifecycle upstream. ? compressed paths through Worker | S JSON and documented lifecycle | Gateway | [Gateway lifecycle][gateway], [Discord Gateway][official-gateway], [gateway/mod.rs:309][connect], [inbox.rs:436][worker-gateway], [trace 122][trace-ops] | F HELLO, missed heartbeat, close, reconnect, both op 9 values and committed sequence + L negotiated transport, Resume and Worker restart |
| G3–G6, ETF and stream compression | S documented upstream. Native implements JSON with zlib-stream, zlib-payload, or no compression | ? supported Worker decode paths | S documented | Gateway / WebSocket | [Gateway compression][gateway], [gateway/compression.rs:14][compression-code], [trace 122][trace-ops] | F split frames, decoded data and bad stream + L negotiated mode |
| G7, G25–G26 browser offer, QoS/activity | U for client imitation, F2/F6/F11 | U same | U in target for imitation. Op 1 is available | Gateway | [Identity audit][identity], [trace 131–132][trace-ops] | F no expansion, functional heartbeat stays independent |
| G55–G57 refreshed credential | S if delivered, current native saves refresh | ? refresh delivery. Verify ownership and persistence before adoption | U for user refresh | Gateway → secret provider | [READY][ready], [credentials.rs:163][credential-refresh], [inbox.rs:335][worker-dispatch-read] | F fence old credential jobs and keep secrets private + L refresh |
| §4.2 G61–G116 send and Identify | S normal lifecycle, supported read requests and explicitly selected writes. U identity imitation | S documented subscription/read requests. U side-effecting actions through hosted MCP | S official heartbeat, Identify/Resume, member, soundboard, channel info, voice and presence where applicable. ? unlisted private ops | Gateway | [Send events][gateway-events], [Discord send events][official-events], [gateway/mod.rs:412][identify-code], [trace 126–133][trace-ops] | F request shape and grant gates + L effects and delivery |
| G64–G68 copied Identify and presence signals | U identity parity. Truthful required properties allowed | U copied identity. Truthful required properties allowed | S truthful Identify properties. U copied bits | Gateway | [Identify][identify], [F3/F6/F11][identity] | F ordinary handshake and no copied identity expansion |
| G70–G78 functional user state versions | S documented client-state protocol where independently needed | S upstream. ? which paths can recover against DO state | U user client-state variant | Gateway | [Identify][identify], [READY][ready] | F partial READY, versioning and verified replacement + L eligibility and recovery |
| G79–G81 threshold, sharding and intents | S user threshold. U bot-only shard/intent contract | S user threshold. U bot-only shard/intent contract | S documented bot threshold/shard/intents | Gateway | [Identify][identify], [Discord intents][official-gateway] | F distinct credential shapes + L actual event coverage |
| G82–G84, G95, G97–G102, G115, presence/voice/call/stream actions | S documented explicit user operations. U simulated presence. ? deprecated/private routes | U for writes or imitation. ? private read-only call events | S documented voice and presence. ? user call/stream/lobby ops | Gateway | [Gateway operations][opcodes], [Discord send events][official-events], [trace 127][trace-ops] | F ensure reads never join, move, ring or change activity + L explicitly authorized actions only |
| G85–G94 member query | S for bounded account query | S upstream. ? active Worker implementation | S with intent and query restrictions | Gateway | [Request Guild Members][request-members], [gateway/live.rs:155][request-code], [trace 128][trace-ops] | F validate limits, correlate nonce/chunks, expire requests + L eligible guild/user |
| G96, G103, G105–G106, G109–G114, G116 read and subscription requests | S where documented. ? deprecated variants | S upstream. ? active Worker paths and coverage | S op 31 and 43. ? private subscription, forum unread and resync ops | Gateway | [Gateway operations][opcodes], [Discord send events][official-events], [trace 129–130, 133][trace-ops] | F payloads, correlation and bounded sessions + L event visibility including large guilds |
| G116, G201 channel info | S documented user request and response | S upstream. Confirm Worker request and receipt | S documented bot request and response | Gateway | [User Channel Info][channel-info], [Discord Channel Info][official-channel-info], [trace 133][trace-ops] | F correlate guild and requested fields. Exercise ISO8601 and integer seconds from the two references. L establish the actual wire shape for each credential and version |
| G104, G107–G108 remote command and deprecated RTC speed test | S documented user commands. U when implied by a read | U on passive MCP. ? legacy support | ? | Gateway | [Gateway operations][opcodes] | F zero unrelated writes on passive reads. L only if separately scoped |
| §4.3 G117–G136 receive opcodes and closes | S applicable close codes. U bot-only shard/intent validation | S same user codes | S documented bot codes. U user-only session ceiling | Gateway / WebSocket | [Close codes][opcodes], [Discord Gateway][official-gateway], [gateway/protocol.rs:202][close-code], [trace 122–134][trace-ops] | F unknown event, terminal auth and retry/resume decisions + L correct recovery for each host |
| §4.4 G137–G181 handled dispatches | S on allowed account scopes, subscriptions and delivery variants | S eligible. ? on-demand completeness | S official guild/message events by intent. U user-only read state/settings/relationship and Supplemental. ? passive variants | Gateway | [Gateway events][gateway-events], [Discord Gateway events][official-events], [inbox/reduce/mod.rs:165][reducer], [trace 122][trace-ops] | F event effects, lost access, reconnect, dedupe and field omission + L visibility and ordering |
| G156–G157, G176–G181 account read state/settings and READY_SUPPLEMENTAL | S when delivered. Supplemental, initial guild and some changes have prerequisites | S when delivered. L Worker coverage | U for personal state and supplemental user data | Gateway receive | [Message Ack][gateway-ack], [READY Supplemental][supplemental], [inbox/reduce/read_state.rs:23][reduce-account] | F incoming event effects with no outgoing ACK + L event delivery |
| §4.5 G182–G355 currently unhandled dispatches | S documented user events subject to features. ? exact legacy/deprecated/experiment delivery | S upstream, ? scope of host coverage | S events in Discord bot catalog with applicable intents. U private account events. ? other undocumented bot delivery | Gateway | [Gateway events, per-event sections][gateway-events], [Discord bot event catalog][official-events], [inbox/reduce/mod.rs:195][reduce-unknown], [trace 122][trace-ops] | F decoder and projection where event shape is defined + L exact event for credential/intent/feature |
| G190–G193, G214–G215, G231–G233, G238–G239, G244–G245, G249–G251, G256–G261, G263–G267, G274–G277, G291, G317–G319, G328–G329, G349–G351, G355 standard bot event families | S where documented and scope applies. Bot-specific INTERACTION_CREATE is U for regular user | S only for user-credential variants, same limits | S standard bot delivery when installed with required intents/grants | Gateway | [user event details][gateway-events], [official bot events][official-events], [Discord intents][official-gateway] | F concrete event projection + L event and host delivery |
| G173, G244–G245 member lifecycle | S for self ADD. S for UPDATE/REMOVE within documented account subscriptions or actions | Same upstream delivery limits. Confirm subscription coverage | S with GUILD_MEMBERS intent, except documented self delivery | Gateway receive | [Member Add][member-add], [Member Update][member-update], [Member Remove][member-remove] | F apply a self role/timeout change and a subscribed member removal without leaking scopes. L delivery per subscription and intent |
| G194 mention raid detection | S documented guild event under its scope | S upstream. Confirm delivery from the selected host | ? absent from the official bot event catalog | Gateway receive | [Mention Raid Detection][mention-raid], [Discord bot event catalog][official-events] | F event payload + L eligible delivery |
| G184 and G200, OAuth2-only event variants | U | U | U | Gateway | [Gateway events][gateway-events] | F model if consumed. L requires scoped OAuth2 outside these classes |
| G185–G188, G206–G208, G222–G223, G240, G268–G272, G279–G280, G282–G290, G294–G296, G314–G316, G334–G348 personal account events | S documented user events under scope. ? unavailable products/rollouts | S same eligibility. ? host delivery | U personal-state variants. S public bot interaction response flow through its own contract | Gateway | [Gateway events][gateway-events], [Relationships][relationships], [Read State][read-state] | F passive input where applicable + L concrete event |
| G278 debounced reaction batches | S if delivered under documented user capability | S if delivered. No parity bit expansion | ?. Standard events have separate official contracts | Gateway | [Reaction events][gateway-reactions], [identity audit][identity] | F received batches. L delivery with existing settings |
| G341–G342 settings updates | S receive | S receive | U personal settings | Gateway | [Settings events][gateway-events], [trace 140][trace-side-effects] | F decode notification. Passive operation writes no settings |
| §4.6 G356–G416 READY | S core and documented user data. Some fields conditional | S upstream, L account binding and coverage | S core user/session, application/shard and unavailable guilds. U private account fields | Gateway | [READY][ready], [Discord READY][official-events], [inbox/reduce/ready.rs:12][reduce-ready], [trace 122][trace-ops] | F native and Worker startup, credential fence, flat/versioned/deduped shapes + L actual fields |
| G390, G409–G413 OAuth2-only READY fields | U | U | U | Gateway | [READY footnotes][ready] | F optional absence. L with explicitly scoped OAuth2 only. Lobbies add their documented capability prerequisite |
| G375, G393–G396, G404–G406, G414 credentials, client analytics and experiments | S for eligible incoming documented fields. U telemetry/copying | S for eligible incoming fields. U telemetry/copying | U user-only fields. ? static client session field | Gateway receive | [READY][ready], [Identity audit][identity] | F skip or protect private fields. L refresh only if part of credential lifecycle |
| §4.7 G417–G424 supplemental payload | S with documented prerequisites and as delivered | S upstream. ? resumed/host delivery | U user Supplemental | Gateway | [READY Supplemental][supplemental], [inbox/reduce/mod.rs:195][reduce-unknown] | F match guild positional arrays, lazy DMs and unavailable guilds + L eligibility |
| §4.8 G425–G443 bits/effects | U copying and tuning F11. S documented inbound consequences as observed | U same copying. S incoming data when delivered | U user capability bitfield | Gateway | [Gateway capabilities][gateway], [Identity audit][identity], [trace 126][trace-ops] | F parse incoming versions/shapes without numeric client parity. L actual documented event delivery. ? effects of undocumented bits |

## 04 Unread and notification state

| Family or exception | Native | Worker | Bot | Transport | Evidence | Acceptance |
|---|---|---|---|---|---|---|
| §5.1 N1–N20 read state and unknowns | S Gateway account state. ? read-state REST | S same, no write | U account read state. S independent bot history | Gateway → local | [Read State][read-state], [READY][ready], [inbox/reduce/ready.rs:12][reduce-ready] | F absent, partial, versioned and non-channel counts + L bootstrap scope |
| §5.2 N21–N39 ACK, unread and passive guild updates | S observe events, U sending acknowledgments | S observe, U sending | U account ACK/unread variants. S official channel pins update. ? passive account dispatches | Gateway receive only | [Gateway Ack][gateway-ack], [Read State][read-state], [inbox/reduce/read_state.rs:30][reduce-ack], [trace 20, 130, 139][trace-side-effects] | F verify read-state version and kind, apply incoming changes and assert zero outgoing ACK requests + L large-guild coverage |
| §5.3 N40–N55 mention counting | S account projection | S account projection | U personal mention automations. S own accessible message events | Gateway → local | [Read State Automations][read-automations], [inbox/reduce/message.rs:98][reduce-message] | F blocked/ignored, self, DM, ephemeral, mention removal, role suppression, own forum/thread and poll result. Local updates only |
| §5.4 N56–N79 mutes and notification policies | S | S | U user notification path. S ordinary guild defaults and applicable member fields | Gateway / REST → local | [User Guild Settings][settings], [inbox/reduce/read_state.rs:23][reduce-account], [trace 56–57, 140][trace-side-effects] | F expiry, parent/thread inheritance, flags, unknown setting and version + L available upstream settings |
| §5.5 N80–N97 access and channel types | S granted scope | S granted scope | S guild scope with bot grants. U user READY Supplemental and personal settings | REST / Gateway → local | [Permissions][permissions], [Threads][official-threads], [perms.rs:74][perms], [inbox/read/mod.rs:74][access] | F revocation fences across history/search/in-flight reads, archives and voice CONNECT + L deployed access |
| §5.6 N98–N109 account DMs, requests, relationships | S documented state and observed inventory | S user state | U account requests and relationships. S independent bot DMs | Gateway / REST | [Private channels][private-channels], [Relationships][relationships], [trace 22, 54][trace] | F access and ignored/blocked transitions + L exact request and inventory visibility |
| §5.7 N110–N122 semantics and ordering | S | S | U account inbox projections | Local REST/Gateway projection | [inbox/read/inbox.rs:48][inbox-read], [inbox/read/mentions.rs:17][preload], [unread.rs:103][worker-unread] | F null vs zero, stable ordering, preloads do not imply complete coverage or mutate state |
| §5.8 N123–N153 limits and platform defaults | S native limits | S Worker limits. U reply/write constants as a remote feature | — | Local/MCP, REST/Gateway dependencies | [inbox/model.rs:20][page-size], [inbox/read/mentions.rs:17][preload], [runtime design][runtime] | F boundaries, migration, retry_after, no ACK and no duplicate alarm work + L first-ready, idle restart and warm timings |

## 05 Tools, authentication and platform

| Family or exception | Native | Worker | Bot | Transport | Evidence | Acceptance |
|---|---|---|---|---|---|---|
| T1–T22 inventory, schemas, parameters, errors, login | S native discovery/auth | S read tools. U login/disconnect/write routes | — for MCP protocol. U user QR | stdio / HTTP, REST/Gateway login | [contract.rs:46][tool-contract], [protocol.rs:31][worker-protocol], [Rate Limits][rate-limits], [Remote Auth][remote-auth] | F tools/list and calls, error/status/429 handling and elicitation + L QR if changed |
| T23–T60 guild/channel/DM/history/search/pins tools | S user routes per 02 | S eligible reads per 02 | S matching eligible upstream reads. No bot MCP adapter | MCP → REST, local and Gateway context | [api/rest/guilds.rs:7][rest-guilds], [discord.rs:348][worker-rest], [trace 18–19, 34][trace-reads] | F validated filters, preserved shape, real pagination and one attempt on 429 + L upstream grants |
| T61–T78 mentions, threads, unread and users | S user reads. Op 8 or permitted user search | S eligible account reads. U existing GET member query with user credential | S standard bot member and thread operations. U personal mentions/unreads | MCP → REST/Gateway | [Guild member routes][guild-members], [gateway/live.rs:155][request-code], [discord.rs:563][worker-find], [trace 21, 51, 128][trace] | F matching, chunked responses and READY. L Worker user lookup and large-guild coverage |
| T79–T93 explicit writes and disconnect | S explicit supported native actions | U by policy | S applicable upstream writes per 02. U no bot MCP route in current adapters | MCP → REST/Gateway management | [api/rest/messages.rs:35][rest-send], [Create Message][create-message], [Bulk Delete][bulk-delete] | F validation, idempotency or ambiguity, no duplicate send/retry on 429 + L explicit operation |
| T94–T114 inbox, history, search | S opt-in | S opt-in | U account projection | MCP → local cache/REST/Gateway | [inbox/read/inbox.rs:48][inbox-read], [inbox/read/history.rs:39][inbox-history], [inbox/read/search.rs:26][inbox-search], [inbox.rs:436][worker-gateway] | F scope, coverage, cursors and parity + L restart, cache and backfill timings |
| T115–T116, T118–T120 native explicit reply | S with view/send/history | U | S upstream reply where eligible. U no bot MCP route | MCP → REST write | [api/inbox.rs:103][inbox-reply], [Create Message][create-message] | F journal, request conflicts, permission and ambiguous vs confirmed outcome + L exact authorized reply |
| T117, T121–T125 Worker cache, preload and contracts | S where shared, — Worker-only protocol/cache | S read-only | — | HTTP MCP / REST / Gateway | [lib.rs:92][worker-entry], [contract.rs:86][remote-contract], [inbox/read/mentions.rs:17][preload], [trace 18, 51][trace] | F cache/invalidation, schema and protocol parity + L deployed warm latency |
| A1–A14 auth entry, QR/token/other flows | S known QR and explicit token verify. S documented alternate flows upstream. ? SSO | U hosted login. S verify provisioned token | U user login. S separate bot provisioning | Remote Auth Gateway / REST / local | [Auth][auth], [Remote Auth][remote-auth], [transport/mod.rs:313][validate-token] | F fake session and credential lifecycle + L known/rejected auth state. Identity exclusions apply |
| A15–A27 credential selection, rotation, 401, logout/list | S user-managed native secrets and session routes | S managed secret/read-only session query. U remote logout. ? externally refreshed token persistence | S separate provisioning/rejection. U account session list/refresh/logout | REST / Gateway / local secrets | [Auth sessions][auth-sessions], [credentials.rs:89][credentials], [trace 17][trace] | F credential precedence, 401, generation fencing, redaction + L actual session capability |
| A28–A37 storage, CLI and env | S native | S Worker-specific storage and flags. — CLI | — | Local / DO SQLite | [inbox/native_db.rs:24][native-db], [runtime design][runtime] | F migrations, isolation, CLI behavior and flags |
| A38–A52 MCP routing, versions and HTTP auth | S stdio | S HTTP | — | MCP (no Discord operation) | [protocol.rs:114][worker-dispatch], [modern.rs:44][modern], [lib.rs:92][worker-entry] | F negotiated protocol, methods, headers, auth and output schemas |
| A53–A59 hosted secrets, binding, Gateway and alarms | — hosted. S native lifecycle equivalent | S configured user credentials. ? deployed session recovery and routing | U current account runner. S separate documented bot Gateway | HTTP / REST / Gateway / DO | [inbox.rs:436][worker-gateway], [runtime design][runtime], [Gateway][gateway] | F secret/account mismatch, alarm/eviction/restart + L deployed check and latency |
| A60–A62 identity layer | U F1–F7/F11 | U F11 | U client imitation. S official authentication/protocol only | REST / Gateway | [Identity audit][identity], [trace 126, 131–132][trace-ops] | F preserve functional auth and liveness without expanding identity parity |
| A63 reconnect | S | S equivalent supervisor | S documented lifecycle | Gateway | [Discord Gateway][official-gateway], [gateway/mod.rs:309][connect] | F lifecycle and committed-cursor replay + L host restart |

## 06 Desktop trace cross-check

A **Gap** below means the trace contains a user-facing route with no exact
requirement row. The nearest row, if listed, does not establish coverage.
These are register gaps for the orchestrator to assign. This table gives the
available credential evidence for those routes. All use REST GET. Fixture
acceptance covers the response shape and explicit scope. Live acceptance
covers the actual credential, route and host.

| Trace line | Native | Worker | Bot | Evidence | Acceptance |
|---|---|---|---|---|---|
| 16 | S | S upstream | ? | [Get Partial Application][partial-app] | F single-app query and with_guild + L host and bot eligibility |
| 23 | S | S upstream | U personal family context | [Family Center Overview][family] | F linked-account response and access denial + L user scope |
| 26 | S with MANAGE_GUILD | S upstream with MANAGE_GUILD | S with MANAGE_GUILD | [User AutoMod Rules][automod], [Discord Auto Moderation][official-automod] | F rule list and permission denial + L credential and grants |
| 28 | S observed desktop | ? | ? | [Trace 28](requirements/06-app-surface.md#L28) | L response and credential contract |
| 36 | S observed desktop | ? | ? | [Trace 36](requirements/06-app-surface.md#L36), [Guilds][guilds] for distinct guild-object profile metadata | L direct route and response schema |
| 39 | S with MANAGE_GUILD | S upstream with MANAGE_GUILD | S with MANAGE_GUILD | [List Guild Templates][guild-templates] | F list and permission denial + L credential and grants |
| 43 | S | S upstream | ? for this route | [List OAuth2 Application Assets][app-assets] | F scope and asset list + L unsupported credential handling |
| 44 | S | S upstream | U personal authorization inventory | [Get OAuth2 Authorizations][authorizations] | F application_ids and authorization metadata + L account scope |
| 45 | S regular user | S upstream | U personal standing | [Get User Safety Hub][safety-hub] | F regular user response and restricted credential handling + L account scope |
| 49 | S | S upstream | U personal email settings | [Get Email Settings][email-settings] | F response fields and sensitive-data handling + L account scope |
| 52 | S | S upstream | U personal MFA inventory | [List WebAuthn Authenticators][webauthn-list] | F metadata projection and access denial + L account scope |
| 58 | S observed desktop | ? | ? | [Trace 58](requirements/06-app-surface.md#L58) | L direct route, privileges and response schema |

The scope in [trace §2][trace-plumbing] excludes desktop bootstrap traffic
with no caller-visible effect. Apply [F12][identity-scope] to that traffic,
and F7 to telemetry or quests. An independent register requirement can still
call for a supported read of the same resource.

| Trace line | Method and route | Row or disposition |
|---|---|---|
| [15](requirements/06-app-surface.md#L15) | GET `/applications/public` | R142 |
| [16](requirements/06-app-surface.md#L16) | GET `/applications/{id}/public` | Gap. R142 covers the batch route only. The single-app query has a separate contract. |
| [17](requirements/06-app-surface.md#L17) | GET `/auth/sessions` | A21 session list. Invalidation uses a separate write. |
| [18](requirements/06-app-surface.md#L18) | GET `/channels/{id}/messages` | R1–R9, T32–T36 |
| [19](requirements/06-app-surface.md#L19) | GET `/channels/{id}/messages/pins` | R50–R54, M276–M277, T58–T60 |
| [20](requirements/06-app-surface.md#L20) | POST `/channels/{id}/messages/{id}/ack` | W79, N39. Excluded outgoing acknowledgment. Retain receive-only G156–G157. |
| [21](requirements/06-app-surface.md#L21) | GET `/channels/{id}/threads/search` | R62–R76, T62–T65 |
| [22](requirements/06-app-surface.md#L22) | GET `/content-inventory/users/@me` | R136, N109 |
| [23](requirements/06-app-surface.md#L23) | GET `/family-center/@me` | Gap. Family Center account read. |
| [24](requirements/06-app-surface.md#L24) | GET `/guilds/{id}/application-command-index` | R141 |
| [25](requirements/06-app-surface.md#L25) | GET `/guilds/{id}/audit-logs` | R116 |
| [26](requirements/06-app-surface.md#L26) | GET `/guilds/{id}/auto-moderation/rules` | Gap. G190–G193 cover events and do not implement the rules list. |
| [27](requirements/06-app-surface.md#L27) | GET `/guilds/{id}/bans` | R115 |
| [28](requirements/06-app-surface.md#L28) | GET `/guilds/{id}/config-gates` | Gap. Config-gates read. Scope and response contract still need evidence. |
| [29](requirements/06-app-surface.md#L29) | GET `/guilds/{id}/emojis` | R117 |
| [30](requirements/06-app-surface.md#L30) | GET `/guilds/{id}/integrations` | R123 |
| [31](requirements/06-app-surface.md#L31) | GET `/guilds/{id}/invites` | R100 |
| [32](requirements/06-app-surface.md#L32) | GET `/guilds/{id}/member-verification` | R121. Observed 404. Fixture must retain absent/denied behavior. |
| [33](requirements/06-app-surface.md#L33) | POST `/guilds/{id}/members-search` | R111 |
| [34](requirements/06-app-surface.md#L34) | GET `/guilds/{id}/messages/search` | R14–R47, T40–T57 |
| [35](requirements/06-app-surface.md#L35) | GET `/guilds/{id}/new-member-welcome` | R121. Observed 204. Allow empty success. |
| [36](requirements/06-app-surface.md#L36) | GET `/guilds/{id}/profile` | Gap. R106 covers other guild resources. |
| [37](requirements/06-app-surface.md#L37) | GET `/guilds/{id}/roles/member-counts` | R114 |
| [38](requirements/06-app-surface.md#L38) | GET `/guilds/{id}/stickers` | R118 |
| [39](requirements/06-app-surface.md#L39) | GET `/guilds/{id}/templates` | Gap. List Guild Templates. |
| [40](requirements/06-app-surface.md#L40) | GET `/guilds/{id}/vanity-url` | R122. Observed 403. Test with the documented permission and separately test denial. |
| [41](requirements/06-app-surface.md#L41) | GET `/guilds/{id}/webhooks` | R101 |
| [42](requirements/06-app-surface.md#L42) | GET `/guilds/{id}/widget` | R122 |
| [43](requirements/06-app-surface.md#L43) | GET `/oauth2/applications/{id}/assets` | Gap. OAuth2 application assets are distinct from R142. |
| [44](requirements/06-app-surface.md#L44) | GET `/oauth2/tokens` | Gap. OAuth2 authorization list. G287–G289 cover related events. |
| [45](requirements/06-app-surface.md#L45) | GET `/safety-hub/@me` | Gap. Safety Hub account read. Distinguish regular and suspended-user credential contexts. |
| [46](requirements/06-app-surface.md#L46) | GET `/streams/{encoded_stream_key}/preview` (concrete trace example) | R145. Same route as line 47. Concrete trace identifiers omitted. |
| [47](requirements/06-app-surface.md#L47) | GET `/streams/guild%3A{id}%3A{id}%3A{id}/preview` | R145 |
| [48](requirements/06-app-surface.md#L48) | GET `/users/@me/connections` | R133 |
| [49](requirements/06-app-surface.md#L49) | GET `/users/@me/email-settings` | Gap. Email settings are distinct from R138–R139. |
| [50](requirements/06-app-surface.md#L50) | GET `/users/@me/guilds/integration-application-ids` | R123 |
| [51](requirements/06-app-surface.md#L51) | GET `/users/@me/mentions` | R56–R61, T61 |
| [52](requirements/06-app-surface.md#L52) | GET `/users/@me/mfa/webauthn/credentials` | Gap. A10 covers login verification, not WebAuthn credential inventory. |
| [53](requirements/06-app-surface.md#L53) | GET `/users/@me/notes/{id}` | R132. Observed 404. No note present is distinct from unsupported. |
| [54](requirements/06-app-surface.md#L54) | GET `/users/@me/relationships` | R130, N101–N105 |
| [55](requirements/06-app-surface.md#L55) | GET `/users/@me/saved-messages` | R135. Observed 404. Query and exact feature availability need live evidence. |
| [56](requirements/06-app-surface.md#L56) | PATCH `/users/@me/settings-proto/1` | W77. Settings rewrite excluded from passive reads. No hosted write. |
| [57](requirements/06-app-surface.md#L57) | GET `/users/@me/settings-proto/2` | R138 |
| [58](requirements/06-app-surface.md#L58) | GET `/users/{id}/application-identities` | Gap. Application identity list. G332–G333 cover changes only. |
| [59](requirements/06-app-surface.md#L59) | GET `/users/{id}/profile` | R128 |
| [64](requirements/06-app-surface.md#L64) | GET `/application-directory-static/categories` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [65](requirements/06-app-surface.md#L65) | GET `/application-directory-static/collections` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [66](requirements/06-app-surface.md#L66) | GET `/collectibles-categories/v2` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [67](requirements/06-app-surface.md#L67) | GET `/collectibles-collection-sequenced-offers` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [68](requirements/06-app-surface.md#L68) | GET `/collectibles-shop` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [69](requirements/06-app-surface.md#L69) | GET `/content-inventory/users/{id}/outbox` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [70](requirements/06-app-surface.md#L70) | GET `/discoverable-guilds` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [71](requirements/06-app-surface.md#L71) | GET `/discovery/categories` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [72](requirements/06-app-surface.md#L72) | GET `/games` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [73](requirements/06-app-surface.md#L73) | GET `/games/detectable/exclusions` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [74](requirements/06-app-surface.md#L74) | GET `/guilds/{id}/discovery-metadata` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [75](requirements/06-app-surface.md#L75) | GET `/guilds/{id}/entitlements` | F12 for desktop bootstrap. G217–G219 cover independently scoped change events. |
| [76](requirements/06-app-surface.md#L76) | POST `/guilds/{id}/migrate-command-scope` | F12 desktop command migration. Exclude the write from passive reads. |
| [77](requirements/06-app-surface.md#L77) | GET `/guilds/{id}/powerups` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [78](requirements/06-app-surface.md#L78) | GET `/guilds/{id}/premium/subscriptions` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [79](requirements/06-app-surface.md#L79) | GET `/guilds/{id}/top-games` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [80](requirements/06-app-surface.md#L80) | POST `/metrics/v2` | F7 telemetry excluded. |
| [81](requirements/06-app-surface.md#L81) | GET `/partner-sdk/storefront-config` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [82](requirements/06-app-surface.md#L82) | GET `/promotions` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [83](requirements/06-app-surface.md#L83) | GET `/quests/@me` | F7. Desktop quest traffic. |
| [84](requirements/06-app-surface.md#L84) | GET `/quests/decision` | F7 quest and telemetry-related traffic excluded. |
| [85](requirements/06-app-surface.md#L85) | GET `/quests/get-decisions` | F7 quest and telemetry-related traffic excluded. |
| [86](requirements/06-app-surface.md#L86) | GET `/scheduled-maintenances/upcoming.json` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [87](requirements/06-app-surface.md#L87) | POST `/science` | F7 telemetry excluded. |
| [88](requirements/06-app-surface.md#L88) | GET `/soundboard-sounds/catalog` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [89](requirements/06-app-surface.md#L89) | GET `/sticker-packs` | R118 covers explicit reads. F12 excludes copying the bootstrap call. |
| [90](requirements/06-app-surface.md#L90) | GET `/store/published-listings/skus` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [91](requirements/06-app-surface.md#L91) | GET `/storefront/pricing` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [92](requirements/06-app-surface.md#L92) | GET `/storefront/products/skus` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [93](requirements/06-app-surface.md#L93) | GET `/storefront/promotions` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [94](requirements/06-app-surface.md#L94) | GET `/storefront/recommended-items` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [95](requirements/06-app-surface.md#L95) | GET `/users/%40me/badges` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [96](requirements/06-app-surface.md#L96) | GET `/users/@me/achievements/unread-state` | F12. Desktop achievements bootstrap. N1–N8 cover the registered account read-state kinds. |
| [97](requirements/06-app-surface.md#L97) | GET `/users/@me/activities/statistics/applications` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [98](requirements/06-app-surface.md#L98) | GET `/users/@me/applications/{id}/entitlements` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [99](requirements/06-app-surface.md#L99) | GET `/users/@me/billing/checkout-recovery` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [100](requirements/06-app-surface.md#L100) | GET `/users/@me/billing/country-code` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [101](requirements/06-app-surface.md#L101) | GET `/users/@me/billing/location-info` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [102](requirements/06-app-surface.md#L102) | GET `/users/@me/billing/payment-sources` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [103](requirements/06-app-surface.md#L103) | GET `/users/@me/billing/subscriptions` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [104](requirements/06-app-surface.md#L104) | POST `/users/@me/billing/user-offer` | F12 desktop billing action. Exclude the write from passive reads. |
| [105](requirements/06-app-surface.md#L105) | GET `/users/@me/collectibles-marketing` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [106](requirements/06-app-surface.md#L106) | GET `/users/@me/collectibles-purchases` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [107](requirements/06-app-surface.md#L107) | GET `/users/@me/consent` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [108](requirements/06-app-surface.md#L108) | GET `/users/@me/custom-themes` | F12. Desktop custom-theme bootstrap. |
| [109](requirements/06-app-surface.md#L109) | GET `/users/@me/entitlements` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [110](requirements/06-app-surface.md#L110) | GET `/users/@me/harvest` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [111](requirements/06-app-surface.md#L111) | GET `/users/@me/library` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [112](requirements/06-app-surface.md#L112) | GET `/users/@me/referrals/eligibility` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [113](requirements/06-app-surface.md#L113) | GET `/users/@me/unclaimed-games` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [114](requirements/06-app-surface.md#L114) | GET `/users/@me/video-filters/assets` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [115](requirements/06-app-surface.md#L115) | GET `/users/@me/virtual-currency/balance` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [116](requirements/06-app-surface.md#L116) | GET `/users/@me/widgets/suggested-games` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [117](requirements/06-app-surface.md#L117) | GET `/users/{id}/badges` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [118](requirements/06-app-surface.md#L118) | GET `/widget-configs/developer` | F12. Desktop bootstrap with no required MCP effect in trace §2. |
| [119](requirements/06-app-surface.md#L119) | GET `/widget-configs/featured` | F12. Desktop bootstrap with no required MCP effect in trace §2. |

| Trace line | Gateway operation or side effect | Row or disposition |
|---|---|---|
| [126](requirements/06-app-surface.md#L126) | 2 IDENTIFY | G63–G81. Functional authentication/encoding in scope. Copied client properties, capability bits, presence signals, and QoS token excluded under F3/F6/F11. |
| [127](requirements/06-app-surface.md#L127) | 4 VOICE_STATE_UPDATE | G83, G349. Explicit voice action only. Excluded from passive reads. |
| [128](requirements/06-app-surface.md#L128) | 8 REQUEST_GUILD_MEMBERS | G85–G94, G174, R109 and T76. |
| [129](requirements/06-app-surface.md#L129) | 31 REQUEST_SOUNDBOARD_SOUNDS | G106 and G262. |
| [130](requirements/06-app-surface.md#L130) | 37 GUILD_SUBSCRIPTIONS_BULK | G112 and N37–N38. Subscription for coverage only. This does not authorize writes. |
| [131](requirements/06-app-surface.md#L131) | 40 QOS_HEARTBEAT | G25. QoS identity/activity signaling excluded under F6/F11. Use functional heartbeat coverage. |
| [132](requirements/06-app-surface.md#L132) | 41 UPDATE_TIME_SPENT_SESSION_ID | G26. F11 activity telemetry excluded. |
| [133](requirements/06-app-surface.md#L133) | 43 REQUEST_CHANNEL_INFO | G116 and G201. |
| [134](requirements/06-app-surface.md#L134) | (21 frames whose ETF shape the recorder could not decode) | Undecodable outgoing traffic. G117–G119 cover unknown incoming inputs. Defer any outgoing requirement pending an identified opcode and effect. |
| [139](requirements/06-app-surface.md#L139) | Marked channels read | W79 and N39. Exclude v1 and v2 outbound ACK. G156–G157 cover the incoming event. |
| [140](requirements/06-app-surface.md#L140) | Rewrote user settings | W77. Exclude implicit preference writes. G341–G342 cover received updates. |
| [141](requirements/06-app-surface.md#L141) | Telemetry | F7 telemetry excluded. |

Incoming ETF dispatches in [trace line 122][trace-ops] remain unclassified.
They cannot establish delivery of any individual READY field or Gateway event.

[fixtures]: ../../crates/discord-client/tests/fixtures/discord/README.md
[runtime]: RUNTIME.md
[identity-scope]: README.md#identity-layer-outside-the-target
[identity]: 00-identity-layer.md
[trace]: requirements/06-app-surface.md
[trace-reads]: requirements/06-app-surface.md#L18
[trace-plumbing]: requirements/06-app-surface.md#L60
[trace-guild]: requirements/06-app-surface.md#L25
[trace-user]: requirements/06-app-surface.md#L48
[trace-ops]: requirements/06-app-surface.md#L122
[trace-side-effects]: requirements/06-app-surface.md#L139
[message]: https://docs.discord.food/resources/message
[message-types]: https://docs.discord.food/resources/message#message-type
[message-flags]: https://docs.discord.food/resources/message#message-flags
[preload-messages]: https://docs.discord.food/resources/message#preload-messages
[oauth-dm-messages]: https://docs.discord.food/resources/message#list-dm-messages
[list-messages]: https://docs.discord.food/resources/message#list-messages
[get-message]: https://docs.discord.food/resources/message#get-message
[create-message]: https://docs.discord.food/resources/message#create-message
[attachments]: https://docs.discord.food/resources/message#attachment-object
[uploads]: https://docs.discord.food/topics/cloud-uploads
[bulk-delete]: https://docs.discord.food/resources/message#bulk-delete-messages
[embeds]: https://docs.discord.food/resources/message#embed-object
[components]: https://docs.discord.food/resources/components
[poll]: https://docs.discord.food/resources/message#poll-object
[reaction-users]: https://docs.discord.food/resources/message#list-reactions
[poll-voters]: https://docs.discord.food/resources/message#list-poll-answer-voters
[reactions]: https://docs.discord.food/resources/message#reaction-object
[search]: https://docs.discord.food/resources/message#search-guild-messages
[search-tabs]: https://docs.discord.food/resources/message#search-guild-messages-by-tab
[pins]: https://docs.discord.food/resources/message#list-message-pins
[formatting]: https://docs.discord.food/reference#message-formatting
[stickers]: https://docs.discord.food/resources/sticker
[emoji]: https://docs.discord.food/resources/emoji
[thread-search]: https://docs.discord.food/resources/channel#search-threads
[thread-members]: https://docs.discord.food/resources/channel#list-thread-members
[get-dm]: https://docs.discord.food/resources/channel#get-dm-channel
[list-guild-channels]: https://docs.discord.food/resources/channel#list-guild-channels
[guild-top-read]: https://docs.discord.food/resources/channel#list-guild-top-read-channels
[private-channels]: https://docs.discord.food/resources/channel#list-private-channels
[channel]: https://docs.discord.food/resources/channel
[guilds]: https://docs.discord.food/resources/guild
[guild-members]: https://docs.discord.food/resources/guild#list-guild-members
[guild-search]: https://docs.discord.food/resources/guild#search-guild-members
[audit-log]: https://docs.discord.food/resources/audit-log
[invites]: https://docs.discord.food/resources/invite
[webhooks]: https://docs.discord.food/resources/webhook
[applications]: https://docs.discord.food/resources/application#list-partial-applications
[commands]: https://docs.discord.food/interactions/application-commands
[voice]: https://docs.discord.food/resources/voice
[users]: https://docs.discord.food/resources/user#user-object
[recent-mentions]: https://docs.discord.food/resources/user#list-recent-mentions
[relationships]: https://docs.discord.food/resources/relationships
[settings]: https://docs.discord.food/resources/user-settings#user-guild-settings-object
[notification-center]: https://docs.discord.food/resources/notification-center
[read-state]: https://docs.discord.food/topics/read-state
[read-automations]: https://docs.discord.food/topics/read-state#automations
[permissions]: https://docs.discord.food/topics/permissions
[rate-limits]: https://docs.discord.food/topics/rate-limits
[gateway]: https://docs.discord.food/gateway/using-gateway
[opcodes]: https://docs.discord.food/gateway/opcodes-and-close-codes#gateway
[gateway-events]: https://docs.discord.food/gateway/gateway-events
[gateway-messages]: https://docs.discord.food/gateway/gateway-events#messages
[channel-info]: https://docs.discord.food/gateway/gateway-events#channel-info
[gateway-ack]: https://docs.discord.food/gateway/gateway-events#message-ack
[gateway-votes]: https://docs.discord.food/gateway/gateway-events#message-poll-vote-add
[gateway-reactions]: https://docs.discord.food/gateway/gateway-events#message-reaction-add
[member-add]: https://docs.discord.food/gateway/gateway-events#guild-member-add
[member-update]: https://docs.discord.food/gateway/gateway-events#guild-member-update
[member-remove]: https://docs.discord.food/gateway/gateway-events#guild-member-remove
[mention-raid]: https://docs.discord.food/gateway/gateway-events#auto-moderation-mention-raid-detection
[request-members]: https://docs.discord.food/gateway/gateway-events#request-guild-members
[identify]: https://docs.discord.food/gateway/gateway-events#identify
[ready]: https://docs.discord.food/gateway/gateway-events#ready
[supplemental]: https://docs.discord.food/gateway/gateway-events#ready-supplemental
[auth]: https://docs.discord.food/authentication
[auth-sessions]: https://docs.discord.food/authentication#get-auth-sessions
[remote-auth]: https://docs.discord.food/remote-authentication/desktop
[official-gateway]: https://docs.discord.com/developers/events/gateway
[official-events]: https://docs.discord.com/developers/events/gateway-events
[official-channel-info]: https://docs.discord.com/developers/events/gateway-events#channel-info
[official-search]: https://docs.discord.com/developers/resources/message#search-guild-messages
[official-threads]: https://docs.discord.com/developers/topics/threads
[model]: ../../crates/discord-client/src/model/message.rs#L43
[model-content]: ../../crates/discord-client/src/model/message.rs#L79
[model-attachment]: ../../crates/discord-client/src/model/attachment.rs#L4
[model-embed]: ../../crates/discord-client/src/model/embed.rs#L3
[truncate]: ../../crates/discord-client/src/model/mod.rs#L19
[store]: ../../crates/discord-client/src/inbox/store/messages.rs#L109
[store-reaction]: ../../crates/discord-client/src/inbox/store/messages.rs#L263
[page-size]: ../../crates/discord-client/src/inbox/model.rs#L20
[inbox-read]: ../../crates/discord-client/src/inbox/read/inbox.rs#L48
[inbox-history]: ../../crates/discord-client/src/inbox/read/history.rs#L39
[inbox-search]: ../../crates/discord-client/src/inbox/read/search.rs#L26
[inbox-reply]: ../../crates/discord-client/src/api/inbox.rs#L103
[preload]: ../../crates/discord-client/src/inbox/read/mentions.rs#L17
[hit-selection]: ../../crates/discord-client/src/inbox/read/search.rs#L214
[access]: ../../crates/discord-client/src/inbox/read/mod.rs#L74
[preview]: ../../crates/discord-client/src/inbox/read/inbox.rs#L206
[perms]: ../../crates/discord-client/src/inbox/perms.rs#L74
[reducer]: ../../crates/discord-client/src/inbox/reduce/mod.rs#L165
[reduce-account]: ../../crates/discord-client/src/inbox/reduce/read_state.rs#L23
[reduce-message]: ../../crates/discord-client/src/inbox/reduce/message.rs#L98
[reduce-ack]: ../../crates/discord-client/src/inbox/reduce/read_state.rs#L30
[reduce-unknown]: ../../crates/discord-client/src/inbox/reduce/mod.rs#L195
[reduce-ready]: ../../crates/discord-client/src/inbox/reduce/ready.rs#L12
[native-db]: ../../crates/discord-client/src/inbox/native_db.rs#L24
[rest-guilds]: ../../crates/discord-client/src/api/rest/guilds.rs#L7
[rest-channels]: ../../crates/discord-client/src/api/rest/channels.rs#L13
[rest-dms]: ../../crates/discord-client/src/api/rest/channels.rs#L24
[rest-messages]: ../../crates/discord-client/src/api/rest/messages.rs#L9
[rest-search]: ../../crates/discord-client/src/api/rest/search.rs#L13
[rest-pins]: ../../crates/discord-client/src/api/rest/messages.rs#L16
[rest-mentions]: ../../crates/discord-client/src/api/rest/messages.rs#L30
[rest-threads]: ../../crates/discord-client/src/api/rest/channels.rs#L43
[rest-send]: ../../crates/discord-client/src/api/rest/messages.rs#L35
[rest-users]: ../../crates/discord-client/src/api/rest/users.rs#L7
[rest-reactions]: ../../crates/discord-client/src/api/rest/messages.rs#L131
[live]: ../../crates/discord-client/src/gateway/live.rs#L140
[request-code]: ../../crates/discord-client/src/gateway/live.rs#L155
[compression-code]: ../../crates/discord-client/src/gateway/compression.rs#L14
[connect]: ../../crates/discord-client/src/gateway/mod.rs#L309
[identify-code]: ../../crates/discord-client/src/gateway/mod.rs#L412
[close-code]: ../../crates/discord-client/src/gateway/protocol.rs#L202
[credentials]: ../../crates/discord-client/src/credentials.rs#L89
[credential-refresh]: ../../crates/discord-client/src/credentials.rs#L163
[validate-token]: ../../crates/discord-client/src/transport/mod.rs#L313
[tool-contract]: ../../crates/discord-mcp-server/src/contract.rs#L46
[remote-contract]: ../../crates/discord-mcp-server/src/contract.rs#L86
[worker-single]: ../../cloudflare/src/discord.rs#L356
[worker-rest]: ../../cloudflare/src/discord.rs#L348
[worker-get]: ../../cloudflare/src/discord.rs#L85
[worker-guilds]: ../../cloudflare/src/discord.rs#L399
[worker-pins]: ../../cloudflare/src/discord.rs#L497
[worker-find]: ../../cloudflare/src/discord.rs#L563
[worker-gateway]: ../../cloudflare/src/inbox.rs#L436
[worker-dispatch-read]: ../../cloudflare/src/inbox.rs#L335
[worker-unread]: ../../cloudflare/src/unread.rs#L103
[worker-entry]: ../../cloudflare/src/lib.rs#L92
[worker-protocol]: ../../cloudflare/src/protocol.rs#L31
[worker-dispatch]: ../../cloudflare/src/protocol.rs#L114
[modern]: ../../cloudflare/src/modern.rs#L44
[partial-app]: https://docs.discord.food/resources/application#get-partial-application
[family]: https://docs.discord.food/resources/family-center#get-family-center-overview
[automod]: https://docs.discord.food/resources/auto-moderation#list-guild-automod-rules
[official-automod]: https://docs.discord.com/developers/resources/auto-moderation
[guild-templates]: https://docs.discord.food/resources/guild-template#list-guild-templates
[app-assets]: https://docs.discord.food/resources/application#list-oauth2-application-assets
[authorizations]: https://docs.discord.food/topics/oauth2#get-oauth2-authorizations
[safety-hub]: https://docs.discord.food/resources/safety-hub#get-user-safety-hub
[email-settings]: https://docs.discord.food/resources/user-settings#get-email-settings
[webauthn-list]: https://docs.discord.food/resources/user#list-webauthn-authenticators
