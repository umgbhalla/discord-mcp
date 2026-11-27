//! Discord-shaped message data shared by REST, the Gateway and cached reads.

#[macro_use]
mod schema;

mod component;
mod enums;
mod identity;
mod media;
mod message;
mod page;

pub use component::{Component, ComponentType};
pub use enums::{MessageFlags, MessageType, ReferenceType};
pub use identity::MessageUser;
pub use media::Embed;
pub use message::MessageData;
pub use page::{PinData, PinPageData, SearchData};

#[cfg(test)]
pub use schema::Field;
