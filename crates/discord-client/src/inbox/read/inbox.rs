use crate::inbox::model::{
    Coverage, CoverageState, DomainError, ErrorCode, Freshness, InboxItem, InboxKind, InboxQuery,
    Page, Source, page_size,
};
use crate::inbox::store::{InboxRow, ManifestKey, StoredManifest};
use crate::model::Message;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Host, as_of, expired, save_cursor};

/// An inbox row's identity in a manifest.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct RowKey {
    kind: InboxKind,
    channel: u64,
    message: Option<u64>,
    activity: u64,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    keys: Vec<RowKey>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stored: Option<StoredManifest>,
    offset: usize,
    #[serde(default)]
    feature_after: (u64, u8),
    #[serde(default)]
    notification_before: Option<u64>,
    revision: i64,
}

/// Unread channels, DMs and mentions, newest activity first, from the
/// store alone: no request reaches Discord.
pub fn inbox<H: Host>(host: &H, query: &InboxQuery) -> Result<Page<InboxItem>> {
    let view = host.view(); // N110-N122, T94-T114: inbox pages from the local store.
    let as_of = as_of(host);
    let Some(store) = view.live_store() else {
        let mut page = Page::empty(Freshness::Syncing, Coverage::unknown("inbox"), as_of);
        if let Some(reason) = &view.unavailable {
            page.error = Some(DomainError::new(
                ErrorCode::AccessUnverified,
                reason.clone(),
            ));
        }
        return Ok(page);
    };
    if !view.healthy {
        return Ok(Page::empty(
            Freshness::Stale,
            Coverage::unknown("inbox"),
            as_of,
        ));
    }
    let limit = page_size(query.limit);
    let now = crate::snowflake::from_unix_ms(host.now_ms());
    let mut binding = format!("inbox|{}", query.include_muted);
    let full_preview = query.preview_length == crate::inbox::model::PreviewLength::Full;
    if query.view != crate::inbox::model::InboxView::Activity {
        binding.push('|');
        binding.push_str(query.view.key());
    }
    if full_preview {
        binding.push_str("|full_preview");
    }
    if query.include_requests {
        binding.push_str("|requests");
    }
    if query.include_feature_states {
        binding.push_str("|features");
    }
    if query.include_notifications {
        binding.push_str("|notifications");
    }
    let mut first_rows = None;
    let mut outages = Vec::new();
    let mut required_action = None;
    let manifest = if let Some(cursor) = &query.cursor {
        let Some(state) = store.cursor(cursor, &binding, host.now_ms())? else {
            return Ok(expired("inbox", as_of));
        };
        serde_json::from_value::<Manifest>(state)?
    } else {
        let page = store.first_page(
            view.session,
            query,
            now,
            limit,
            host.now_ms().saturating_add(super::CURSOR_TTL_MS),
        )?;
        first_rows = Some(page.rows);
        outages = page.outages;
        required_action = page.required_action;
        let revision = page.revision;
        let keys = page.keys.into_iter().map(RowKey::from).collect();
        Manifest {
            keys,
            stored: page.stored,
            offset: 0,
            feature_after: (0, 0),
            notification_before: None,
            revision,
        }
    };
    let total = manifest
        .stored
        .as_ref()
        .map_or(manifest.keys.len(), |saved| saved.total);
    let end = manifest.offset.saturating_add(limit).min(total);
    let items = if let Some(rows) = first_rows {
        rows.into_iter()
            .map(|row| item(&manifest.keys[row.position], row, full_preview))
            .collect()
    } else if let Some(stored) = &manifest.stored {
        store
            .stored_inbox_page(view.session, query, now, &stored.id, manifest.offset, limit)?
            .into_iter()
            .map(|(key, row)| item(&RowKey::from(key), row, full_preview))
            .collect()
    } else {
        let keys = &manifest.keys[manifest.offset..end];
        let wanted: Vec<_> = keys
            .iter()
            .map(|k| {
                (
                    format!("{:020}", k.channel),
                    k.message.map(|m| format!("{m:020}")),
                )
            })
            .collect();
        store
            .inbox_page(view.session, &wanted, query, now)?
            .into_iter()
            .map(|row| item(&keys[row.position], row, full_preview))
            .collect()
    };
    let mut feature_read_states = if query.include_feature_states {
        store.feature_page(view.session, manifest.feature_after, limit + 1, now)?
    } else {
        Vec::new()
    };
    let more_features = feature_read_states.len() > limit;
    feature_read_states.truncate(limit);
    let feature_after = feature_read_states
        .last()
        .map_or(manifest.feature_after, |r| {
            (r.resource_id.parse().unwrap_or(0), r.read_state_type)
        });
    let mut notification_items = if query.include_notifications {
        store.notification_page(
            view.session,
            manifest.notification_before,
            manifest.revision,
            limit + 1,
        )?
    } else {
        Vec::new()
    };
    let more_notifications = notification_items.len() > limit;
    notification_items.truncate(limit);
    let notification_before = notification_items
        .last()
        .map(|item| item.id.parse())
        .transpose()?
        .or(manifest.notification_before);
    let next_cursor = if end < total || more_features || more_notifications {
        let next = Manifest {
            offset: end,
            feature_after,
            notification_before,
            keys: if manifest.stored.is_some() {
                Vec::new()
            } else {
                manifest.keys
            },
            stored: manifest.stored,
            revision: manifest.revision,
        };
        Some(save_cursor(
            host,
            store,
            &binding,
            None,
            &serde_json::to_value(next)?,
        )?)
    } else {
        None
    };
    let mut coverage = Coverage::unknown("inbox");
    coverage.state = CoverageState::Partial;
    coverage.required_action = required_action;
    coverage.unavailable_guilds = outages;
    Ok(Page {
        items,
        feature_read_states,
        notification_items,
        next_cursor,
        snapshot_id: format!("rev-{}", manifest.revision),
        as_of,
        freshness: Freshness::Current,
        source: Source::Cache,
        coverage,
        retry_after_ms: None,
        upstream: None,
        error: None,
    })
}

impl From<ManifestKey> for RowKey {
    fn from(row: ManifestKey) -> Self {
        Self {
            kind: match row.kind.as_str() {
                "mention" => InboxKind::Mention,
                "saved_message" => InboxKind::SavedMessage,
                "dm" => InboxKind::Dm,
                "group_dm" => InboxKind::GroupDm,
                "message_request" => InboxKind::MessageRequest,
                "spam_request" => InboxKind::SpamRequest,
                _ => InboxKind::Channel,
            },
            channel: row.channel,
            message: row.message,
            activity: row.activity,
        }
    }
}

fn item(key: &RowKey, row: InboxRow, full_preview: bool) -> InboxItem {
    let scope = row.scope;
    InboxItem {
        kind: key.kind,
        save_data: row.save_data,
        channel_metadata: row.metadata,
        channel_id: key.channel.to_string(),
        message_id: key.message.map(|m| m.to_string()),
        guild_id: scope.guild_id.map(|g| g.to_string()),
        guild_name: scope.guild_name,
        name: scope.name,
        activity_id: key.activity.to_string(),
        latest_message_id: (scope.last_message_id > 0).then(|| scope.last_message_id.to_string()),
        last_read_message_id: row.read.last_acked_id.map(|id| id.to_string()),
        unread: if row.pins_unread {
            Some(true)
        } else {
            row.read.last_acked_id.map(|id| scope.last_message_id > id)
        },
        pins_unread: row.pins_unread,
        read_state_flags: row.flags,
        last_viewed: row.last_viewed,
        mention_count: row.read.mention_count,
        muted: scope.muted,
        preview: row.body.as_ref().map(|b| preview(b, full_preview)),
        origin: Source::Cache,
    }
}

fn preview(body: &Value, full: bool) -> String {
    Message::from(body).author_line((!full).then_some(120))
}
