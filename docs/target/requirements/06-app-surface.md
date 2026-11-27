# 06. Acceptance surface

The endpoints and gateway ops the official desktop client used in a driven
session, with current coverage. This is the surface the registers are measured
against: a requirement is in scope if closing it moves coverage here.

Section 1 lists endpoints with user-facing effect. Section 2 lists plumbing with
no user-visible effect and no requirement attached. Query values were not
recorded; only keys.

## 1. Endpoints with user-facing effect

| Method | Path | Query keys | Observed | Today | Requirement |
|---|---|---|---|---|---|
| GET | `/applications/public` | `application_ids` | 200 | no | callable by a tool |
| GET | `/applications/{id}/public` | `with_guild` | 200 | no | callable by a tool |
| GET | `/auth/sessions` | — | 200 | no | callable by a tool |
| GET | `/channels/{id}/messages` | `around` `before` `limit` | 200 | yes (`api/rest.rs` `messages`, `inbox/read.rs` history) | callable by a tool |
| GET | `/channels/{id}/messages/pins` | `limit` | 200 | yes (`api/rest.rs` `pins`, limit 50, no `before`) | callable by a tool |
| POST | `/channels/{id}/messages/{id}/ack` | — | 200 | no, on purpose (never acks) | callable by a tool |
| GET | `/channels/{id}/threads/search` | `archived` `limit` `offset` `sort_by` `sort_order` `tag_setting` | 200 | partial (no `tag_setting`/`tag` params) | callable by a tool |
| GET | `/content-inventory/users/@me` | `feature` `for_game_profile` | 200 | no | callable by a tool |
| GET | `/family-center/@me` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/application-command-index` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/audit-logs` | `limit` | 200 | no | callable by a tool |
| GET | `/guilds/{id}/auto-moderation/rules` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/bans` | `limit` | 200 | no | callable by a tool |
| GET | `/guilds/{id}/config-gates` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/emojis` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/integrations` | `include_applications` `include_role_connections_metadata` | 200 | no | callable by a tool |
| GET | `/guilds/{id}/invites` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/member-verification` | `with_guild` | 404 | no | callable by a tool |
| POST | `/guilds/{id}/members-search` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/messages/search` | `author_id` `has` `mentions` `offset` `pinned` `sort_by` `sort_order` | 200 | yes (adds `limit=25`, `include_nsfw=true`; omits `sort_by`/`sort_order`) | callable by a tool |
| GET | `/guilds/{id}/new-member-welcome` | — | 204 | no | callable by a tool |
| GET | `/guilds/{id}/profile` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/roles/member-counts` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/stickers` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/templates` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/vanity-url` | — | 403 | no | callable by a tool |
| GET | `/guilds/{id}/webhooks` | — | 200 | no | callable by a tool |
| GET | `/guilds/{id}/widget` | — | 200 | no | callable by a tool |
| GET | `/oauth2/applications/{id}/assets` | — | 200 | no | callable by a tool |
| GET | `/oauth2/tokens` | `application_ids` | 200 | no | callable by a tool |
| GET | `/safety-hub/@me` | — | 200 | no | callable by a tool |
| GET | `/streams/guild%3A735880886431645766%3A735880886431645770%3A398803852117278721/preview` | `"version", "1795763689516"` `"version", "1795763798983"` | 200 | no | callable by a tool |
| GET | `/streams/guild%3A{id}%3A{id}%3A{id}/preview` | `version` | 200 | no | callable by a tool |
| GET | `/users/@me/connections` | — | 200 | no | callable by a tool |
| GET | `/users/@me/email-settings` | — | 200 | no | callable by a tool |
| GET | `/users/@me/guilds/integration-application-ids` | — | 200 | no | callable by a tool |
| GET | `/users/@me/mentions` | `everyone` `limit` `roles` | 200 | yes (`roles=true`; app also sends `everyone=true`) | callable by a tool |
| GET | `/users/@me/mfa/webauthn/credentials` | — | 200 | no | callable by a tool |
| GET | `/users/@me/notes/{id}` | — | 404 | no | callable by a tool |
| GET | `/users/@me/relationships` | — | 200 | no | callable by a tool |
| GET | `/users/@me/saved-messages` | `bookmark_ids` | 404 | no | callable by a tool |
| PATCH | `/users/@me/settings-proto/1` | — | 200 | no | callable by a tool |
| GET | `/users/@me/settings-proto/2` | — | 200 | no | callable by a tool |
| GET | `/users/{id}/application-identities` | `with_profiles` | 200 | no | callable by a tool |
| GET | `/users/{id}/profile` | `guild_id` `type` `with_mutual_friends` `with_mutual_friends_count` `with_mutual_guilds` | 200 | no | callable by a tool |
## 2. Plumbing, not required

| Method | Path | Query keys | Observed | Today | Requirement |
|---|---|---|---|---|---|
| GET | `/application-directory-static/categories` | `locale` | 200 | no | not required (no user-visible effect) |
| GET | `/application-directory-static/collections` | `active_state` `cache` `locale` `platform` `surface` | 200 | no | not required (no user-visible effect) |
| GET | `/collectibles-categories/v2` | `include_bundles` `skip_num_categories` `variants_return_style` | 200 | no | not required (no user-visible effect) |
| GET | `/collectibles-collection-sequenced-offers` | — | 200 | no | not required (no user-visible effect) |
| GET | `/collectibles-shop` | `include_bundles` `include_dynamic_blocks` `skip_num_categories` `tab` `variants_return_style` | 200 | no | not required (no user-visible effect) |
| GET | `/content-inventory/users/{id}/outbox` | — | 200 | no | not required (no user-visible effect) |
| GET | `/discoverable-guilds` | `limit` `offset` | 200 | no | not required (no user-visible effect) |
| GET | `/discovery/categories` | `locale` `primary_only` | 200 | no | not required (no user-visible effect) |
| GET | `/games` | `game_ids` | 200 | no | not required (no user-visible effect) |
| GET | `/games/detectable/exclusions` | — | 304 | no | not required (no user-visible effect) |
| GET | `/guilds/{id}/discovery-metadata` | — | 200 | no | not required (no user-visible effect) |
| GET | `/guilds/{id}/entitlements` | `with_application` `with_sku` | 200 | no | not required (no user-visible effect) |
| POST | `/guilds/{id}/migrate-command-scope` | — | 200 | no | not required (no user-visible effect) |
| GET | `/guilds/{id}/powerups` | `"country_code", "IN", "include_ends_at", "true"` | 200 | no | not required (no user-visible effect) |
| GET | `/guilds/{id}/premium/subscriptions` | — | 200 | no | not required (no user-visible effect) |
| GET | `/guilds/{id}/top-games` | — | 200 | no | not required (no user-visible effect) |
| POST | `/metrics/v2` | — | 204 | no | not required (no user-visible effect) |
| GET | `/partner-sdk/storefront-config` | — | 200 | no | not required (no user-visible effect) |
| GET | `/promotions` | `locale` `platform` | 200 | no | not required (no user-visible effect) |
| GET | `/quests/@me` | — | 200 | no | not required (no user-visible effect) |
| GET | `/quests/decision` | `client_ad_session_id` `client_heartbeat_session_id` `placement` | 200 | no | not required (no user-visible effect) |
| GET | `/quests/get-decisions` | `client_ad_session_id` `client_heartbeat_session_id` `num_decisions_requested` `placement` | 200 | no | not required (no user-visible effect) |
| GET | `/scheduled-maintenances/upcoming.json` | — | 200 | no | not required (no user-visible effect) |
| POST | `/science` | — | 204 | no | not required (no user-visible effect) |
| GET | `/soundboard-sounds/catalog` | — | 200 | no | not required (no user-visible effect) |
| GET | `/sticker-packs` | `locale` | 200 | no | not required (no user-visible effect) |
| GET | `/store/published-listings/skus` | `"application_id", "{id}", "country_code", "IN", "guild_id", "{id}"` | 200 | no | not required (no user-visible effect) |
| GET | `/storefront/pricing` | `country_code` `sku_ids` | 200 | no | not required (no user-visible effect) |
| GET | `/storefront/products/skus` | `country_code` `ignore_cache` `include_google_sku_ids` `locale` `sku_ids` `with_bundled_skus` | 200 | no | not required (no user-visible effect) |
| GET | `/storefront/promotions` | `application_ids` | 200 | no | not required (no user-visible effect) |
| GET | `/storefront/recommended-items` | `application_ids` `limit` | 200 | no | not required (no user-visible effect) |
| GET | `/users/%40me/badges` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/achievements/unread-state` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/activities/statistics/applications` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/applications/{id}/entitlements` | `exclude_consumed` | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/billing/checkout-recovery` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/billing/country-code` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/billing/location-info` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/billing/payment-sources` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/billing/subscriptions` | `exclude_unpaid_statuses` `include_inactive` `limit` `subscription_type` `sync_level` `with_gift_subscription` | 200 | no | not required (no user-visible effect) |
| POST | `/users/@me/billing/user-offer` | — | 204 | no | not required (no user-visible effect) |
| GET | `/users/@me/collectibles-marketing` | `platform` | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/collectibles-purchases` | `variants_return_style` | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/consent` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/custom-themes` | — | 204 | no | not required (no user-visible effect) |
| GET | `/users/@me/entitlements` | `entitlement_type` `exclude_ended` `with_application` `with_sku` | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/harvest` | — | 204 | no | not required (no user-visible effect) |
| GET | `/users/@me/library` | `country_code` | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/referrals/eligibility` | — | 404 | no | not required (no user-visible effect) |
| GET | `/users/@me/unclaimed-games` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/video-filters/assets` | — | 403 | no | not required (no user-visible effect) |
| GET | `/users/@me/virtual-currency/balance` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/@me/widgets/suggested-games` | — | 200 | no | not required (no user-visible effect) |
| GET | `/users/{id}/badges` | — | 200 | no | not required (no user-visible effect) |
| GET | `/widget-configs/developer` | — | 200 | no | not required (no user-visible effect) |
| GET | `/widget-configs/featured` | — | 200 | no | not required (no user-visible effect) |
## 3. Gateway ops the client sent

The app uses `encoding=etf` and receives frames as a zstd stream. The 1,200 binary frames it received were not decoded, so incoming events are not itemized here; see section 4.
Op names follow https://docs.discord.food/topics/opcodes-and-status-codes#gateway-opcodes.
| Op | Count | Payload keys | Today | Requirement |
|---|---|---|---|---|
| 2 IDENTIFY | 15 (one per reload) | token, capabilities, properties, presence, compress, client_state, qos_token | sends IDENTIFY (see X6) | see `03-gateway.md` |
| 4 VOICE_STATE_UPDATE | 15 | guild_id, channel_id, self_mute, self_deaf, self_video, flags | no | see `03-gateway.md` |
| 8 REQUEST_GUILD_MEMBERS | 16 | guild_id, query, limit, user_ids, presences, nonce | yes, `discord_find_user` (`gateway/live.rs`) | see `03-gateway.md` |
| 31 REQUEST_SOUNDBOARD_SOUNDS | 2 | guild_ids | no | see `03-gateway.md` |
| 37 GUILD_SUBSCRIPTIONS_BULK | 21 | subscriptions: {guild_id: activities, threads, typing} | no | see `03-gateway.md` |
| 40 QOS_HEARTBEAT | 42 | seq, qos | yes (see 00 X7) | see `03-gateway.md` |
| 41 UPDATE_TIME_SPENT_SESSION_ID | 15 | initialization_timestamp, session_id, client_launch_id | yes (see 00 X8) | see `03-gateway.md` |
| 43 REQUEST_CHANNEL_INFO | 8 | guild_id, fields | no | see `03-gateway.md` |
| (21 frames whose ETF shape the recorder could not decode) | 21 | — | — | see `03-gateway.md` |
## 4. Side effects caused while only viewing

| Effect | Evidence |
|---|---|
| Marked channels read | `POST /channels/{id}/messages/{id}/ack` ×3 (v2) and ×1 (v1) |
| Rewrote user settings | `PATCH /users/@me/settings-proto/1` ×3, body key `settings` |
| Telemetry | `POST /science` ×173 and ×46; `POST /metrics/v2` ×3 |
