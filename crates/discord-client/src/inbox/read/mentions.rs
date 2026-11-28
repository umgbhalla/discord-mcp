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
    // Bound each wake even for an account with many unread channels. The
    // scheduler re-arms from the persisted jobs remaining after this batch.
    for _ in 0..8 {
        if !view.matches(&host.view()) {
            return Ok(());
        }
        let Some(job) = store.claim_job(view.session, host.now_ms(), &host.random_id())? else {
            break;
        };
        let (bodies, interval, throttled, delay) = if let Some(target) = job.target {
            let path = format!("/channels/{}/messages", job.channel);
            let scope = store.scope(job.channel)?;
            let Some(scope) =
                scope.filter(|s| view.verified(s) && s.grants.view && s.grants.history)
            else {
                store.finish_job(&job, &[], None, None, None)?;
                continue;
            };
            let raw = host
                .fetch(
                    &path,
                    vec![("limit", "1".into()), ("around", target.to_string())],
                )
                .await?;
            if matches!(raw.status, 403 | 404) && view.matches(&host.view()) {
                store.deny_history(&scope)?;
            }
            let bodies = if raw.status == 200 {
                raw.body
                    .items()
                    .filter(|body| {
                        body["id"].snowflake() == target
                            && body["channel_id"].snowflake() == job.channel
                    })
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            (
                bodies,
                None,
                raw.status == 429,
                raw.retry_seconds().map(seconds_to_ms),
            )
        } else if job.channel == 0 {
            let mut query = vec![
                ("limit", "25".to_owned()),
                ("roles", "true".to_owned()),
                ("everyone", "true".to_owned()),
            ];
            if let Some(before) = job.before {
                query.push(("before", before.to_string()));
            }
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
            match fetch_history(host, job.channel, job.before, super::history::SHARED_PAGE).await? {
                Fetched::Page { bodies, exhausted } => {
                    let ids: Vec<_> = bodies.iter().map(|b| b["id"].snowflake()).collect();
                    let through = job.before.map_or_else(
                        || ids.iter().copied().max().unwrap_or(head).max(head),
                        |before| before.saturating_sub(1),
                    );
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
        let next = (bodies.len() == 25
            && bodies.iter().all(|body| {
                let id = body["id"].snowflake();
                id > 0
                    && job.before.is_none_or(|before| id < before)
                    && (job.channel == 0 || body["channel_id"].snowflake() == job.channel)
            }))
        .then(|| bodies.iter().map(|b| b["id"].snowflake()).min())
        .flatten();
        store.finish_job(
            &job,
            &bodies,
            interval,
            deadline.filter(|_| throttled),
            next,
        )?;
        if throttled {
            anyhow::bail!("Discord preload received 429 (retry_after_ms={delay:?})");
        }
    }
    if store.next_job_due(view.session)?.is_none() {
        host.set_preloaded(view.session);
    }
    Ok(())
}
