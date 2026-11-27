//! Discord REST operations, including the inbox operations that call
//! Discord. Native only; the response models are in [`crate::model`].

mod inbox;
pub mod rest;

pub use self::rest::Query;
