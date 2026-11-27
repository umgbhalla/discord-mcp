use super::{
    Host,
    history::{Fetched, fetch_history},
    seconds_to_ms,
};
use crate::{inbox::coverage::Interval, json::ValueExt};
use anyhow::Result;

/// Run one READY's bounded queue. Reads never run this worker. A failed
/// transport leaves its claim recoverable. A 429 consumes that request and
/// delays the remaining jobs by the server's reported duration.
pub async fn preload<H: Host>(host: &H) -> Result<()> {
    let view = host.view();
    let Some(store) = view.live_store().filter(|_| view.healthy) else {
        return Ok(());
    };
    while host.view().healthy && host.view().session == view.session {
        let Some(job) = store.claim_job(view.session, host.now_ms(), &host.random_id())? else {
            break;
        };
        let (bodies, interval, throttled, delay) = if job.channel == 0 {
            let query = vec![
                ("limit", "25".to_owned()),
                ("roles", "true".to_owned()),
                ("everyone", "true".to_owned()),
            ];
            let raw = host.fetch("/users/@me/mentions", query).await?;
            let delay = raw.retry_seconds().map(seconds_to_ms);
            let bodies = if raw.status == 200 {
                raw.body.items().cloned().collect()
            } else {
                Vec::new()
            };
            (bodies, None, raw.status == 429, delay)
        } else {
            let head = store.scope(job.channel)?.map_or(0, |s| s.last_message_id);
            host.pause().await;
            match fetch_history(host, job.channel, None, 25).await? {
                Fetched::Page { bodies, exhausted } => {
                    let ids: Vec<_> = bodies.iter().map(|b| b["id"].snowflake()).collect();
                    let through = ids.iter().copied().max().unwrap_or(head).max(head);
                    (
                        bodies,
                        Interval::from_page(&ids, through, exhausted),
                        false,
                        None,
                    )
                }
                Fetched::Inaccessible => (Vec::new(), None, false, None),
                Fetched::Upstream {
                    state,
                    retry_after_ms,
                } => (
                    Vec::new(),
                    None,
                    state == crate::inbox::model::Upstream::Throttled,
                    retry_after_ms,
                ),
            }
        };
        let current = host.view();
        if !current.healthy || current.session != job.session {
            return Ok(());
        }
        let deadline = delay.map(|d| {
            host.now_ms()
                .saturating_add(i64::try_from(d).unwrap_or(i64::MAX))
        });
        store.finish_job(&job, &bodies, interval, deadline.filter(|_| throttled))?;
        if throttled {
            anyhow::bail!("Discord preload received 429 (retry_after_ms={delay:?})");
        }
    }
    if store.next_job_due(view.session)?.is_none() {
        host.set_preloaded(view.session);
    }
    Ok(())
}
