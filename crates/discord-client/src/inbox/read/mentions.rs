use crate::inbox::coverage;
use crate::inbox::coverage::Interval;
use crate::json::ValueExt;
use anyhow::Result;
use serde_json::Value;
use std::collections::BTreeMap;

use super::{Host, fence_for};

use super::history::{Fetched, fetch_history};

/// Channels whose newest page is fetched ahead of a request.
const PRELOAD_CHANNELS: usize = 8; // N132

/// After READY: recent mentions, then the newest page of unread DMs and
/// channels with mentions, one request at a time.
pub async fn preload<H: Host>(host: &H) -> Result<()> {
    let view = host.view();
    let Some(store) = view.live_store().filter(|_| view.healthy) else {
        return Ok(());
    };
    let query = vec![
        ("limit", "25".to_owned()),
        ("roles", "true".to_owned()),
        ("everyone", "true".to_owned()),
    ];
    let raw = host.fetch("/users/@me/mentions", query).await?;
    if raw.status == 200 {
        let mut by_channel: BTreeMap<u64, Vec<Value>> = BTreeMap::new();
        for message in raw.body.items() {
            by_channel
                .entry(message["channel_id"].snowflake())
                .or_default()
                .push(message.clone());
        }
        for (channel_id, bodies) in by_channel {
            if let Some(fence) = fence_for(store, &view, channel_id)? {
                store.merge_page(channel_id, fence, &bodies, None, true)?;
            }
        }
        host.set_preloaded(view.session);
    }
    for channel_id in store.preload_targets(view.session, PRELOAD_CHANNELS)? {
        let Some(fence) = fence_for(store, &view, channel_id)? else {
            continue;
        };
        let head = store.scope(channel_id)?.map_or(0, |s| s.last_message_id);
        if coverage::below(&store.coverage(channel_id)?, head.saturating_add(1)).is_some() {
            continue;
        }
        host.pause().await;
        if let Fetched::Page { bodies, exhausted } =
            fetch_history(host, channel_id, None, 25).await?
        {
            let ids: Vec<u64> = bodies.iter().map(|b| b["id"].snowflake()).collect();
            let through = ids.iter().copied().max().unwrap_or(head).max(head);
            let interval = Interval::from_page(&ids, through, exhausted);
            store.merge_page(channel_id, fence, &bodies, interval, false)?;
        }
    }
    Ok(())
}
