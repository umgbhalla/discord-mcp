pub(super) const META: &str =
    "CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value INTEGER NOT NULL)";

pub(super) const V1: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS scope (
        channel_id TEXT PRIMARY KEY,
        guild_id TEXT,
        guild_name TEXT,
        parent_id TEXT,
        kind TEXT NOT NULL,
        name TEXT NOT NULL,
        last_message_id TEXT NOT NULL,
        visible INTEGER NOT NULL,
        history INTEGER NOT NULL,
        can_send INTEGER NOT NULL,
        muted INTEGER NOT NULL,
        session INTEGER NOT NULL,
        acl_generation INTEGER NOT NULL DEFAULT 0,
        revision INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS owner (account_id TEXT NOT NULL)",
    "CREATE INDEX IF NOT EXISTS scope_activity ON scope (session, last_message_id DESC)",
    "CREATE TABLE IF NOT EXISTS read_state (
        channel_id TEXT PRIMARY KEY,
        last_acked_id TEXT NOT NULL,
        mention_count INTEGER,
        revision INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS message (
        channel_id TEXT NOT NULL,
        message_id TEXT NOT NULL,
        body TEXT NOT NULL,
        partial INTEGER NOT NULL DEFAULT 0,
        deleted INTEGER NOT NULL DEFAULT 0,
        revision INTEGER NOT NULL,
        PRIMARY KEY (channel_id, message_id)
    ) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS mention (
        channel_id TEXT NOT NULL,
        message_id TEXT NOT NULL,
        revision INTEGER NOT NULL,
        PRIMARY KEY (channel_id, message_id)
    ) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS coverage (
        channel_id TEXT NOT NULL,
        lo TEXT NOT NULL,
        hi TEXT NOT NULL,
        terminal INTEGER NOT NULL,
        PRIMARY KEY (channel_id, lo)
    ) WITHOUT ROWID",
    "CREATE TABLE IF NOT EXISTS cursor (
        id TEXT PRIMARY KEY,
        binding TEXT NOT NULL,
        channel_id TEXT,
        state TEXT NOT NULL,
        expires_at INTEGER NOT NULL
    )",
    "CREATE TABLE IF NOT EXISTS reply (
        request_id TEXT PRIMARY KEY,
        channel_id TEXT NOT NULL,
        parent_id TEXT NOT NULL,
        fingerprint TEXT NOT NULL,
        nonce TEXT NOT NULL UNIQUE,
        state TEXT NOT NULL,
        message_id TEXT,
        reason TEXT,
        updated_at INTEGER NOT NULL
    )",
];

pub(super) const V2: &[&str] = &[
    "CREATE TABLE sync_checkpoint (
        singleton INTEGER PRIMARY KEY CHECK(singleton=1), session INTEGER NOT NULL,
        sequence TEXT NOT NULL, gateway TEXT
    )",
    "CREATE TABLE preload_job (
        channel_id TEXT PRIMARY KEY, session INTEGER NOT NULL, priority INTEGER NOT NULL,
        due INTEGER NOT NULL DEFAULT 0, lease TEXT, lease_until INTEGER NOT NULL DEFAULT 0
    )",
    "CREATE INDEX preload_due ON preload_job(session, priority, due)",
    "CREATE INDEX mention_activity ON mention(message_id DESC,channel_id)",
    "CREATE INDEX latest_message ON message(channel_id,message_id DESC) WHERE deleted=0 AND partial=0",
];

pub(super) const V3: &[&str] =
    &["ALTER TABLE scope ADD COLUMN inbox_visible INTEGER NOT NULL DEFAULT 1"];

pub(super) const V4: &[&str] =
    &["ALTER TABLE scope ADD COLUMN acl_revision INTEGER NOT NULL DEFAULT 0"];

pub(super) const V5: &[&str] = &["ALTER TABLE scope ADD COLUMN mute_until TEXT"];

pub(super) const V6: &[&str] = &[
    "CREATE TABLE reducer_projection (field TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL, PRIMARY KEY(field,id)) WITHOUT ROWID",
    "CREATE TABLE writer_identity(singleton INTEGER PRIMARY KEY CHECK(singleton=1), credential_digest TEXT NOT NULL)",
];

pub(super) const V7: &[&str] = &[
    "ALTER TABLE scope ADD COLUMN pin INTEGER",
    "ALTER TABLE read_state ADD COLUMN pin INTEGER",
    "ALTER TABLE read_state ADD COLUMN flags INTEGER",
    "ALTER TABLE read_state ADD COLUMN last_viewed INTEGER",
];

pub(super) const V8: &[&str] =
    &["ALTER TABLE scope ADD COLUMN mentions_only INTEGER NOT NULL DEFAULT 0"];

pub(super) const V9: &[&str] = &[
    "CREATE TABLE feature_read_state(resource_id TEXT NOT NULL,kind INTEGER NOT NULL,session INTEGER NOT NULL,body TEXT NOT NULL,PRIMARY KEY(resource_id,kind)) WITHOUT ROWID",
    "CREATE INDEX feature_page ON feature_read_state(session,resource_id,kind)",
];

pub(super) const V10: &[&str] = &["ALTER TABLE sync_checkpoint ADD COLUMN last_sync_ms INTEGER"];

pub(super) const V11: &[&str] = &["ALTER TABLE scope ADD COLUMN metadata TEXT"];

pub(super) const V12: &[&str] = &[
    "CREATE TABLE mention_roles(guild_id TEXT PRIMARY KEY,roles TEXT NOT NULL)",
    "CREATE TABLE excluded_author(user_id TEXT PRIMARY KEY)",
    "CREATE TABLE dismissed_mention(message_id TEXT PRIMARY KEY)",
];

pub(super) const V13: &[&str] = &[
    "CREATE TABLE guild_outage(guild_id TEXT PRIMARY KEY, session INTEGER NOT NULL, body TEXT NOT NULL) WITHOUT ROWID",
];

pub(super) const V14: &[&str] = &[
    "CREATE TABLE inbox_manifest(id TEXT PRIMARY KEY, expires_at INTEGER NOT NULL, total INTEGER NOT NULL) WITHOUT ROWID",
    "CREATE INDEX inbox_manifest_expiry ON inbox_manifest(expires_at)",
    "CREATE TABLE inbox_manifest_item(manifest TEXT NOT NULL,position INTEGER NOT NULL,channel_id TEXT NOT NULL,
        message_id TEXT,activity TEXT NOT NULL,kind TEXT NOT NULL,PRIMARY KEY(manifest,position)) WITHOUT ROWID",
    "CREATE INDEX scope_mute_expiry ON scope(session,mute_until) WHERE muted=1",
];

pub(super) const V15: &[&str] = &["ALTER TABLE scope ADD COLUMN send_after_ms INTEGER"];

pub(super) const V16: &[&str] = &["ALTER TABLE scope ADD COLUMN denied_session INTEGER"];

pub(super) const V17: &[&str] = &["ALTER TABLE preload_job ADD COLUMN before_id TEXT"];

pub(super) const V18: &[&str] = &[
    "CREATE TABLE account_notice(singleton INTEGER PRIMARY KEY CHECK(singleton=1), session INTEGER NOT NULL, required_action TEXT NOT NULL)",
];

pub(super) const V19: &[&str] = &[
    "CREATE TABLE message_repair(message_id TEXT PRIMARY KEY,channel_id TEXT NOT NULL,session INTEGER NOT NULL,changed INTEGER NOT NULL,
      lease TEXT,lease_until INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID",
    "CREATE INDEX repair_due ON message_repair(session,lease_until,changed)",
    "CREATE INDEX repair_scope ON message_repair(channel_id)",
];

pub(super) const V20: &[&str] = &[
    "CREATE TABLE latest_reaction_notice(channel_id TEXT PRIMARY KEY, message_id TEXT NOT NULL, reactor_id TEXT NOT NULL, body TEXT NOT NULL)",
];

pub(super) const V21: &[&str] = &[
    "CREATE TABLE notification_item(id TEXT PRIMARY KEY, channel_id TEXT, guild_id TEXT, message_id TEXT, other_user_id TEXT,
        item_enum INTEGER, revision INTEGER NOT NULL, body TEXT, acked INTEGER, completed INTEGER, deleted INTEGER NOT NULL DEFAULT 0)",
    "CREATE INDEX notification_channel ON notification_item(channel_id,message_id)",
    "CREATE INDEX notification_guild ON notification_item(guild_id)",
    "CREATE INDEX notification_type ON notification_item(item_enum)",
];

pub(super) const V22: &[&str] = &[
    "CREATE TABLE bookmark(channel_id TEXT NOT NULL, message_id TEXT NOT NULL, activity TEXT NOT NULL,
        save_data TEXT NOT NULL, PRIMARY KEY(channel_id,message_id))",
    "CREATE INDEX bookmark_order ON bookmark(activity DESC,channel_id,message_id)",
];

/// A persisted halt (HOSTS.md Q8): an alarm or restart must not retry it.
/// Cleared with the other credential state when the credential digest changes.
pub(super) const V23: &[&str] = &[
    "CREATE TABLE halt(singleton INTEGER PRIMARY KEY CHECK(singleton=1), kind TEXT NOT NULL,
        retry_at INTEGER NOT NULL, reason TEXT NOT NULL)",
];
