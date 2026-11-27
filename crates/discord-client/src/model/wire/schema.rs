use std::borrow::Cow;

use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Preserve absent, null and present fields independently. Unexpected wire
/// values survive decoding, even when the rest of the object is understood.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Field<T> {
    #[default]
    #[serde(skip)]
    Missing,
    Null,
    Known(T),
    Raw(Value),
}

impl<T> Field<T> {
    pub(in crate::model) const fn is_missing(&self) -> bool {
        matches!(self, Self::Missing)
    }

    #[must_use]
    pub const fn value(&self) -> Option<&T> {
        match self {
            Self::Known(value) => Some(value),
            _ => None,
        }
    }
}

impl<T: JsonSchema> JsonSchema for Field<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> Cow<'static, str> {
        Option::<T>::schema_name()
    }

    fn schema_id() -> Cow<'static, str> {
        Option::<T>::schema_id()
    }

    fn json_schema(generator: &mut SchemaGenerator) -> Schema {
        // Describe the known shape while allowing the original value through
        // when Discord adds a shape this client cannot decode.
        schemars::json_schema!({
            "anyOf": [Option::<T>::json_schema(generator), {}]
        })
    }
}

macro_rules! wire_object {
    ($name:ident { $($(#[$attr:meta])* $field:ident: $ty:ty),* $(,)? }) => {
        #[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
        pub struct $name {
            $(
                $(#[$attr])*
                #[serde(default, skip_serializing_if = "Field::is_missing")]
                pub $field: Field<$ty>,
            )*
            #[serde(flatten)]
            pub extra_fields: BTreeMap<String, Value>,
        }
    };
}

macro_rules! wire_number {
    ($name:ident { $($variant:ident = $number:literal,)* }) => {
        #[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
        #[serde(from = "u64", into = "u64")]
        #[schemars(with = "u64")]
        pub enum $name {
            $($variant,)*
            Unknown(u64),
        }

        impl From<u64> for $name {
            fn from(value: u64) -> Self {
                match value {
                    $($number => Self::$variant,)*
                    value => Self::Unknown(value),
                }
            }
        }

        impl From<$name> for u64 {
            fn from(value: $name) -> Self {
                match value {
                    $($name::$variant => $number,)*
                    $name::Unknown(value) => value,
                }
            }
        }
    };
}
