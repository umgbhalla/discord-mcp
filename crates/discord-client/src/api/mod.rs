//! Discord REST operations. The typed read endpoints are portable over the
//! platform `Http` port; the inbox operations and writes are native only. The
//! response models are in [`crate::model`].

#[cfg(feature = "native")]
mod inbox;
pub mod rest;

pub use self::rest::Query;
