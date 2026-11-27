//! Unread evidence retained for the newest observed messages in one channel.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Serialize)]
pub(in crate::inbox::reduce) enum Importance {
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
pub(in crate::inbox::reduce) struct Observation {
    pub(in crate::inbox::reduce) author: String,
    pub(in crate::inbox::reduce) message_type: u64,
    pub(in crate::inbox::reduce) direct: bool,
    pub(in crate::inbox::reduce) role: Option<bool>,
    pub(in crate::inbox::reduce) everyone: bool,
    pub(in crate::inbox::reduce) importance: Importance,
    pub(in crate::inbox::reduce) previous: Option<u64>,
    pub(in crate::inbox::reduce) edited: Option<i64>,
    pub(in crate::inbox::reduce) deleted: bool,
}

impl Observation {
    pub(in crate::inbox::reduce) fn ping(&self) -> bool {
        self.importance == Importance::Mention
    }

    pub(in crate::inbox::reduce) fn counted(&self) -> bool {
        matches!(self.importance, Importance::Mention | Importance::Low)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(in crate::inbox::reduce) struct Observations(
    pub(in crate::inbox::reduce) BTreeMap<u64, Observation>,
);

impl Observations {
    pub(in crate::inbox::reduce) fn insert(&mut self, id: u64, observed: Observation) {
        self.0.insert(id, observed);
        // Older messages still have their ordinary durable cache and tombstones.
        if self.0.len() > 64 {
            self.0.pop_first();
        }
    }

    pub(in crate::inbox::reduce) fn clear(&mut self) {
        self.0.clear();
    }
}
