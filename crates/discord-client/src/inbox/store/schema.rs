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
