//! What tools return on every surface: Discord objects cut down to the fields a model needs,
//! with mentions, replies and forwards made readable. Register: docs/target/requirements/01-message-metadata.md (M1-M326).

mod attachment;
mod channel;
mod embed;
mod guild;
mod message;
mod reaction;
mod sticker;
mod user;
mod wire;

pub(crate) use channel::channel_kind;
pub use channel::{Channel, Dm, Thread, sidebar_order};
pub use guild::Guild;
pub use message::{Message, SearchResult};
pub use user::User;

fn truncate(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => format!("{}...", &text[..cut]), // M29, M309, M313: char-based cut, not grapheme-safe.
        None => text.to_owned(),
    }
}
