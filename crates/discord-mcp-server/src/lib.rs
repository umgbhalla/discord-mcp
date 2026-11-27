//! The Discord MCP tool router and its input and output schemas.
//!
//! [`contract`] describes tools for every surface and builds
//! without the `native` feature; the rmcp router needs it.

pub mod contract;
pub mod params;
pub mod reads;
#[cfg(feature = "native")]
mod tools;

#[cfg(feature = "native")]
pub use tools::{DiscordServer, InboxTools};
