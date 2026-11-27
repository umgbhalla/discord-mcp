//! The Discord MCP tool router and its input and output schemas.
//!
//! [`contract`] describes the inbox tools for every surface and builds
//! without the `native` feature; the rmcp router needs it.

pub mod contract;
#[cfg(feature = "native")]
mod params;
#[cfg(feature = "native")]
mod tools;

#[cfg(feature = "native")]
pub use tools::{DiscordServer, InboxTools};
