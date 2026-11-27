//! Unread evidence retained for the newest observed messages in one channel.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
pub(super) enum Importance {
    #[default]
    None,
    Low,
    Mention,
    Unknown,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent Discord mention indicators and a deletion marker"
)]
pub(super) struct Observation {
    pub(super) author: String,
    pub(super) message_type: u64,
    pub(super) direct: bool,
    pub(super) role: Option<bool>,
    pub(super) everyone: bool,
    pub(super) importance: Importance,
    pub(super) previous: Option<u64>,
    pub(super) edited: Option<i64>,
    pub(super) deleted: bool,
}

impl Observation {
    pub(super) fn ping(&self) -> bool {
        self.importance == Importance::Mention
    }

    pub(super) fn counted(&self) -> bool {
        matches!(self.importance, Importance::Mention | Importance::Low)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Observations(pub(super) BTreeMap<u64, Observation>);

impl Observations {
    pub(super) fn insert(&mut self, id: u64, observed: Observation) {
        self.0.insert(id, observed);
        // Older messages still have their ordinary durable cache and tombstones.
        if self.0.len() > 64 {
            self.0.pop_first();
        }
    }

    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}
