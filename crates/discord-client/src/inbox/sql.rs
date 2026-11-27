//! The SQL surface the inbox store needs, so the same store runs on native
//! SQLite and on Durable Object SQLite. Snowflakes are stored as 20-digit
//! decimal text: they exceed the 2^53 integers JavaScript bindings carry
//! exactly, and fixed width keeps text order equal to numeric order.

use anyhow::Result;

/// A bound parameter or a result column.
#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Int(i64),
    Text(String),
    Null,
}

impl Arg {
    pub fn int(&self) -> i64 {
        match self {
            Self::Int(i) => *i,
            Self::Text(t) => t.parse().unwrap_or(0),
            Self::Null => 0,
        }
    }

    pub fn opt_int(&self) -> Option<i64> {
        (*self != Self::Null).then(|| self.int())
    }

    pub fn bool(&self) -> bool {
        self.int() != 0
    }

    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn string(&self) -> Option<String> {
        self.text().map(str::to_owned)
    }

    /// A snowflake column.
    pub fn id(&self) -> u64 {
        self.opt_id().unwrap_or(0)
    }

    pub fn opt_id(&self) -> Option<u64> {
        match self {
            Self::Text(t) => t.parse().ok(),
            Self::Int(i) => u64::try_from(*i).ok(),
            Self::Null => None,
        }
    }
}

impl From<i64> for Arg {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<bool> for Arg {
    fn from(value: bool) -> Self {
        Self::Int(i64::from(value))
    }
}

impl From<&str> for Arg {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for Arg {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl<T: Into<Self>> From<Option<T>> for Arg {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

/// A snowflake as a sortable key.
pub fn key(id: u64) -> Arg {
    Arg::Text(format!("{id:020}"))
}

pub fn opt_key(id: Option<u64>) -> Arg {
    id.map_or(Arg::Null, key)
}

/// A count or limit.
pub fn count(n: usize) -> Arg {
    Arg::Int(i64::try_from(n).unwrap_or(i64::MAX))
}

pub type Row = Vec<Arg>;

/// One statement at a time inside a transaction. Placeholders are `?N`.
pub trait Db {
    fn query(&mut self, sql: &str, args: &[Arg]) -> Result<Vec<Row>>;
}

/// Runs work as one transaction: every statement commits, or none does
/// when `work` fails.
pub trait Backend {
    fn transaction(&self, work: &mut dyn FnMut(&mut dyn Db) -> Result<()>) -> Result<()>;
}
