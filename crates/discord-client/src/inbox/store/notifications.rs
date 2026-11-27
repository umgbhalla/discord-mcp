//! Notification items observed during the current account session. The item
//! acknowledgement and action-set completion do not change any read marker.
use super::Store;
use crate::inbox::{
    model::NotificationItem,
    sql::{Arg, Backend, Db, count, key, opt_key},
};
use anyhow::Result;

// `n` is an incoming item or a persisted row. Check both its explicit guild
// and its channel, including for a replay after membership changes.
const ACCESS: &str = "NOT EXISTS(SELECT 1 FROM excluded_author WHERE user_id=n.other_user_id)
    AND (n.channel_id IS NULL OR EXISTS(SELECT 1 FROM scope s WHERE s.channel_id=n.channel_id
        AND s.session=?1 AND s.visible AND s.history AND (n.guild_id IS NULL OR s.guild_id=n.guild_id)))
    AND (n.guild_id IS NULL OR n.channel_id IS NOT NULL OR EXISTS(SELECT 1 FROM scope s
        WHERE s.guild_id=n.guild_id AND s.session=?1 AND s.visible AND s.history))
    AND NOT EXISTS(SELECT 1 FROM message m WHERE m.channel_id=n.channel_id AND m.message_id=n.message_id AND m.deleted)";

pub(super) fn create(
    db: &mut dyn Db,
    item: &NotificationItem,
    session: i64,
    revision: i64,
) -> Result<()> {
    let id = |text: Option<&str>| text.map(str::parse::<u64>).transpose();
    let (Ok(channel), Ok(guild), Ok(message), Ok(other)) = (
        id(item.channel_id.as_deref()),
        id(item.guild_id.as_deref()),
        id(item.message_id.as_deref()),
        id(item.other_user_id.as_deref()),
    ) else {
        return Ok(());
    };
    db.query(
        &format!("WITH n(channel_id,guild_id,message_id,other_user_id) AS (VALUES(?2,?3,?4,?5))
            INSERT INTO notification_item(id,channel_id,guild_id,message_id,other_user_id,item_enum,revision,body,acked,completed)
            SELECT ?6,n.*,?7,?8,?9,?10,?11 FROM n WHERE {ACCESS}
            ON CONFLICT(id) DO UPDATE SET channel_id=excluded.channel_id,guild_id=excluded.guild_id,
              message_id=excluded.message_id,other_user_id=excluded.other_user_id,
              item_enum=excluded.item_enum,revision=excluded.revision,body=excluded.body,
              acked=coalesce(notification_item.acked,excluded.acked),completed=excluded.completed
            WHERE notification_item.body IS NULL AND NOT notification_item.deleted"),
        &[session.into(), opt_key(channel), opt_key(guild), opt_key(message), opt_key(other),
          key(item.id.parse()?), item.item_enum.and_then(|k| i64::try_from(k).ok()).into(),
          revision.into(), serde_json::to_string(item)?.into(), item.acked.into(), item.completed.into()],
    )?;
    Ok(())
}

impl<B: Backend> Store<B> {
    pub(crate) fn notification_page(
        &self,
        session: i64,
        before: Option<u64>,
        revision: i64,
        limit: usize,
    ) -> Result<Vec<NotificationItem>> {
        self.tx(|db| {
            let rows = db.query(
                &format!("SELECT n.body,n.acked,n.completed FROM notification_item n WHERE n.body IS NOT NULL
                    AND n.deleted=0 AND n.revision<=?3 AND (?2 IS NULL OR n.id<?2)
                    AND ?1=(SELECT value FROM meta WHERE key='session') AND {ACCESS} ORDER BY id DESC LIMIT ?4"),
                &[session.into(), opt_key(before), Arg::Int(revision), count(limit)],
            )?;
            rows.iter().map(|r| {
                let mut item: NotificationItem = serde_json::from_str(r[0].text().unwrap_or_default())?;
                item.acked = r[1].opt_int().map(|v| v!=0);
                item.completed = r[2].opt_int().map(|v| v!=0);
                Ok(item)
            }).collect()
        })
    }
}
