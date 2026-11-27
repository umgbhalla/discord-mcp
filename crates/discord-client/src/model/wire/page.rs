use super::{
    identity::{MessageMember, PartialChannel},
    message::MessageData,
    schema::Field,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

wire_object!(PinPageData {
    items: Vec<PinData>,
    has_more: bool,
});

wire_object!(PinData {
    pinned_at: String,
    message: Box<MessageData>,
});

wire_object!(SearchData {
    total_results: u64,
    messages: Vec<SearchGroup>,
    threads: Vec<PartialChannel>,
    members: Vec<MessageMember>,
    analytics_id: String,
    doing_deep_historical_index: bool,
    documents_indexed: u64,
    retry_after: f64,
});

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum SearchGroup {
    Grouped(Vec<MessageData>),
    Flat(Box<MessageData>),
    Raw(Value),
}

impl SearchGroup {
    pub(in crate::model) fn split_hit(
        &self,
    ) -> Option<(&MessageData, &[MessageData], &[MessageData])> {
        match self {
            Self::Flat(message) => Some((message, &[], &[])),
            Self::Grouped(messages) => {
                let index = messages
                    .iter()
                    .position(|message| message.hit.value() == Some(&true))
                    .or_else(|| {
                        (messages.len() == 1 && messages[0].hit.is_missing()).then_some(0)
                    })?;
                let (before, after) = messages.split_at(index);
                let (hit, after) = after.split_first()?;
                Some((hit, before, after))
            }
            Self::Raw(_) => None,
        }
    }
}
