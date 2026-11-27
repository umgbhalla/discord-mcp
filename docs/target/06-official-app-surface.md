## 9. Official app REST surface (trace, 2026-11-27)

Every Discord API endpoint the desktop app called while it was driven through: startup, the inbox tabs, friends, a guild channel, the member list and a profile, threads, pins, notification settings, the GIF and sticker pickers, search with filters (`has:link`, `has:image`, `from:`, `mentions:`, `pinned:true`), a forum channel and post, history scroll-back, every server settings tab, several user settings pages, discovery, the app directory, the shop and quests. Query values are not recorded. This table is for awareness only: the banner applies, and calling endpoints because the app does is forbidden by F12.

### 9.1 Endpoints with user-facing function

| Method | Path | Query keys seen | Status | SDK |
|---|---|---|---|---|
| GET | `/applications/public` | `application_ids` | 200 | no |
| GET | `/applications/{id}/public` | `with_guild` | 200 | no |
| GET | `/auth/sessions` | — | 200 | no |
| GET | `/channels/{id}/messages` | `around` `before` `limit` | 200 | yes (`api/rest.rs` `messages`, `inbox/read.rs` history) |
| GET | `/channels/{id}/messages/pins` | `limit` | 200 | yes (`api/rest.rs` `pins`, limit 50, no `before`) |
| POST | `/channels/{id}/messages/{id}/ack` | — | 200 | no, on purpose (never acks) |
| GET | `/channels/{id}/threads/search` | `archived` `limit` `offset` `sort_by` `sort_order` `tag_setting` | 200 | partial (no `tag_setting`/`tag` params) |
| GET | `/content-inventory/users/@me` | `feature` `for_game_profile` | 200 | no |
| GET | `/family-center/@me` | — | 200 | no |
| GET | `/guilds/{id}/application-command-index` | — | 200 | no |
| GET | `/guilds/{id}/audit-logs` | `limit` | 200 | no |
| GET | `/guilds/{id}/auto-moderation/rules` | — | 200 | no |
| GET | `/guilds/{id}/bans` | `limit` | 200 | no |
| GET | `/guilds/{id}/config-gates` | — | 200 | no |
| GET | `/guilds/{id}/emojis` | — | 200 | no |
| GET | `/guilds/{id}/integrations` | `include_applications` `include_role_connections_metadata` | 200 | no |
| GET | `/guilds/{id}/invites` | — | 200 | no |
| GET | `/guilds/{id}/member-verification` | `with_guild` | 404 | no |
| POST | `/guilds/{id}/members-search` | — | 200 | no |
| GET | `/guilds/{id}/messages/search` | `author_id` `has` `mentions` `offset` `pinned` `sort_by` `sort_order` | 200 | yes (adds `limit=25`, `include_nsfw=true`; omits `sort_by`/`sort_order`) |
| GET | `/guilds/{id}/new-member-welcome` | — | 204 | no |
| GET | `/guilds/{id}/profile` | — | 200 | no |
| GET | `/guilds/{id}/roles/member-counts` | — | 200 | no |
| GET | `/guilds/{id}/stickers` | — | 200 | no |
| GET | `/guilds/{id}/templates` | — | 200 | no |
| GET | `/guilds/{id}/vanity-url` | — | 403 | no |
| GET | `/guilds/{id}/webhooks` | — | 200 | no |
| GET | `/guilds/{id}/widget` | — | 200 | no |
| GET | `/oauth2/applications/{id}/assets` | — | 200 | no |
| GET | `/oauth2/tokens` | `application_ids` | 200 | no |
| GET | `/safety-hub/@me` | — | 200 | no |
| GET | `/streams/guild%3A735880886431645766%3A735880886431645770%3A398803852117278721/preview` | `"version", "1795763689516"` `"version", "1795763798983"` | 200 | no |
| GET | `/streams/guild%3A{id}%3A{id}%3A{id}/preview` | `version` | 200 | no |
| GET | `/users/@me/connections` | — | 200 | no |
| GET | `/users/@me/email-settings` | — | 200 | no |
| GET | `/users/@me/guilds/integration-application-ids` | — | 200 | no |
| GET | `/users/@me/mentions` | `everyone` `limit` `roles` | 200 | yes (`roles=true`; app also sends `everyone=true`) |
| GET | `/users/@me/mfa/webauthn/credentials` | — | 200 | no |
| GET | `/users/@me/notes/{id}` | — | 404 | no |
| GET | `/users/@me/relationships` | — | 200 | no |
| GET | `/users/@me/saved-messages` | `bookmark_ids` | 404 | no |
| PATCH | `/users/@me/settings-proto/1` | — | 200 | no |
| GET | `/users/@me/settings-proto/2` | — | 200 | no |
| GET | `/users/{id}/application-identities` | `with_profiles` | 200 | no |
| GET | `/users/{id}/profile` | `guild_id` `type` `with_mutual_friends` `with_mutual_friends_count` `with_mutual_guilds` | 200 | no |

### 9.2 Commerce, telemetry, discovery and client-plumbing endpoints (never call: F7, F12)

| Method | Path | Query keys seen | Status | SDK |
|---|---|---|---|---|
| GET | `/application-directory-static/categories` | `locale` | 200 | no |
| GET | `/application-directory-static/collections` | `active_state` `cache` `locale` `platform` `surface` | 200 | no |
| GET | `/collectibles-categories/v2` | `include_bundles` `skip_num_categories` `variants_return_style` | 200 | no |
| GET | `/collectibles-collection-sequenced-offers` | — | 200 | no |
| GET | `/collectibles-shop` | `include_bundles` `include_dynamic_blocks` `skip_num_categories` `tab` `variants_return_style` | 200 | no |
| GET | `/content-inventory/users/{id}/outbox` | — | 200 | no |
| GET | `/discoverable-guilds` | `limit` `offset` | 200 | no |
| GET | `/discovery/categories` | `locale` `primary_only` | 200 | no |
| GET | `/games` | `game_ids` | 200 | no |
| GET | `/games/detectable/exclusions` | — | 304 | no |
| GET | `/guilds/{id}/discovery-metadata` | — | 200 | no |
| GET | `/guilds/{id}/entitlements` | `with_application` `with_sku` | 200 | no |
| POST | `/guilds/{id}/migrate-command-scope` | — | 200 | no |
| GET | `/guilds/{id}/powerups` | `"country_code", "IN", "include_ends_at", "true"` | 200 | no |
| GET | `/guilds/{id}/premium/subscriptions` | — | 200 | no |
| GET | `/guilds/{id}/top-games` | — | 200 | no |
| POST | `/metrics/v2` | — | 204 | no |
| GET | `/partner-sdk/storefront-config` | — | 200 | no |
| GET | `/promotions` | `locale` `platform` | 200 | no |
| GET | `/quests/@me` | — | 200 | no |
| GET | `/quests/decision` | `client_ad_session_id` `client_heartbeat_session_id` `placement` | 200 | no |
| GET | `/quests/get-decisions` | `client_ad_session_id` `client_heartbeat_session_id` `num_decisions_requested` `placement` | 200 | no |
| GET | `/scheduled-maintenances/upcoming.json` | — | 200 | no |
| POST | `/science` | — | 204 | no |
| GET | `/soundboard-sounds/catalog` | — | 200 | no |
| GET | `/sticker-packs` | `locale` | 200 | no |
| GET | `/store/published-listings/skus` | `"application_id", "{id}", "country_code", "IN", "guild_id", "{id}"` | 200 | no |
| GET | `/storefront/pricing` | `country_code` `sku_ids` | 200 | no |
| GET | `/storefront/products/skus` | `country_code` `ignore_cache` `include_google_sku_ids` `locale` `sku_ids` `with_bundled_skus` | 200 | no |
| GET | `/storefront/promotions` | `application_ids` | 200 | no |
| GET | `/storefront/recommended-items` | `application_ids` `limit` | 200 | no |
| GET | `/users/%40me/badges` | — | 200 | no |
| GET | `/users/@me/achievements/unread-state` | — | 200 | no |
| GET | `/users/@me/activities/statistics/applications` | — | 200 | no |
| GET | `/users/@me/applications/{id}/entitlements` | `exclude_consumed` | 200 | no |
| GET | `/users/@me/billing/checkout-recovery` | — | 200 | no |
| GET | `/users/@me/billing/country-code` | — | 200 | no |
| GET | `/users/@me/billing/location-info` | — | 200 | no |
| GET | `/users/@me/billing/payment-sources` | — | 200 | no |
| GET | `/users/@me/billing/subscriptions` | `exclude_unpaid_statuses` `include_inactive` `limit` `subscription_type` `sync_level` `with_gift_subscription` | 200 | no |
| POST | `/users/@me/billing/user-offer` | — | 204 | no |
| GET | `/users/@me/collectibles-marketing` | `platform` | 200 | no |
| GET | `/users/@me/collectibles-purchases` | `variants_return_style` | 200 | no |
| GET | `/users/@me/consent` | — | 200 | no |
| GET | `/users/@me/custom-themes` | — | 204 | no |
| GET | `/users/@me/entitlements` | `entitlement_type` `exclude_ended` `with_application` `with_sku` | 200 | no |
| GET | `/users/@me/harvest` | — | 204 | no |
| GET | `/users/@me/library` | `country_code` | 200 | no |
| GET | `/users/@me/referrals/eligibility` | — | 404 | no |
| GET | `/users/@me/unclaimed-games` | — | 200 | no |
| GET | `/users/@me/video-filters/assets` | — | 403 | no |
| GET | `/users/@me/virtual-currency/balance` | — | 200 | no |
| GET | `/users/@me/widgets/suggested-games` | — | 200 | no |
| GET | `/users/{id}/badges` | — | 200 | no |
| GET | `/widget-configs/developer` | — | 200 | no |
| GET | `/widget-configs/featured` | — | 200 | no |

### 9.3 Gateway opcodes the app sent (decoded from ETF, keys only)

The app uses `encoding=etf` and receives frames as a zstd stream. The 1,200 binary frames it received were not decoded, so incoming events are not itemized here; see section 4.

Op names follow https://docs.discord.food/topics/opcodes-and-status-codes#gateway-opcodes.

| Op | Count | Payload keys | SDK |
|---|---|---|---|
| 2 IDENTIFY | 15 (one per reload) | token, capabilities, properties, presence, compress, client_state, qos_token | sends IDENTIFY (see X6) |
| 4 VOICE_STATE_UPDATE | 15 | guild_id, channel_id, self_mute, self_deaf, self_video, flags | no |
| 8 REQUEST_GUILD_MEMBERS | 16 | guild_id, query, limit, user_ids, presences, nonce | yes, `discord_find_user` (`gateway/live.rs`) |
| 31 REQUEST_SOUNDBOARD_SOUNDS | 2 | guild_ids | no |
| 37 GUILD_SUBSCRIPTIONS_BULK | 21 | subscriptions: {guild_id: activities, threads, typing} | no |
| 40 QOS_HEARTBEAT | 42 | seq, qos | yes (X7, violation) |
| 41 UPDATE_TIME_SPENT_SESSION_ID | 15 | initialization_timestamp, session_id, client_launch_id | yes (X8, violation) |
| 43 REQUEST_CHANNEL_INFO | 8 | guild_id, fields | no |
| (21 frames whose ETF shape the recorder could not decode) | 21 | — | — |

### 9.4 Side effects the app caused while only being viewed

| Effect | Evidence |
|---|---|
| Marked channels read | `POST /channels/{id}/messages/{id}/ack` ×3 (v2) and ×1 (v1) |
| Rewrote user settings | `PATCH /users/@me/settings-proto/1` ×3, body key `settings` |
| Telemetry | `POST /science` ×173 and ×46; `POST /metrics/v2` ×3 |
