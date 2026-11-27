use std::fmt::Write;

use crate::json::ValueExt;
use serde_json::Value;

pub(super) fn append_names(text: &mut String, stickers: &Value) {
    for sticker in stickers.items() {
        if !text.is_empty() {
            text.push(' '); // M266-M268: sticker rendered as [sticker: NAME].
        }
        let _ = write!(text, "[sticker: {}]", sticker["name"].string());
    }
}
