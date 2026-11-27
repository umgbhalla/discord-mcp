//! JSON and the Discord data types carried by Erlang external terms.
//! <https://www.erlang.org/doc/apps/erts/erl_ext_dist.html>

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Map, Number, Value};
use wreq::ws::message::Message;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Encoding {
    Json,
    Etf,
}

impl Encoding {
    pub(super) fn configured() -> Result<Self> {
        match std::env::var("DISCORD_MCP_GATEWAY_ENCODING").as_deref() {
            Ok("json") | Err(std::env::VarError::NotPresent) => Ok(Self::Json),
            Ok("etf") => Ok(Self::Etf),
            _ => bail!("DISCORD_MCP_GATEWAY_ENCODING expects json or etf"),
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Etf => "etf",
        }
    }

    pub(super) fn decode(self, bytes: &[u8]) -> Result<Value> {
        match self {
            Self::Json => Ok(serde_json::from_slice(bytes)?),
            Self::Etf => {
                let mut reader = Reader {
                    bytes,
                    remaining: 2_000_000,
                };
                ensure!(reader.byte()? == VERSION, "invalid ETF version");
                let value = reader.term(0, false)?;
                ensure!(reader.bytes.is_empty(), "trailing data in ETF payload");
                Ok(value)
            }
        }
    }

    pub(super) fn message(self, value: &Value) -> Result<Message> {
        match self {
            Self::Json => Ok(Message::text(value.to_string())),
            Self::Etf => {
                let mut bytes = vec![VERSION];
                encode(value, &mut bytes)?;
                Ok(Message::Binary(bytes.into()))
            }
        }
    }
}

const VERSION: u8 = 131;
const FLOAT: u8 = 70;
const SMALL_INT: u8 = 97;
const INT: u8 = 98;
const OLD_FLOAT: u8 = 99;
const ATOM: u8 = 100;
const SMALL_TUPLE: u8 = 104;
const TUPLE: u8 = 105;
const NIL: u8 = 106;
const BYTE_LIST: u8 = 107;
const LIST: u8 = 108;
const BINARY: u8 = 109;
const SMALL_BIG: u8 = 110;
const BIG: u8 = 111;
const SMALL_ATOM: u8 = 115;
const MAP: u8 = 116;
const UTF8_ATOM: u8 = 118;
const SMALL_UTF8_ATOM: u8 = 119;

fn write_binary(text: &str, buffer: &mut Vec<u8>) -> Result<()> {
    buffer.push(BINARY);
    buffer.extend_from_slice(&u32::try_from(text.len())?.to_be_bytes());
    buffer.extend_from_slice(text.as_bytes());
    Ok(())
}

fn encode(value: &Value, buffer: &mut Vec<u8>) -> Result<()> {
    match value {
        Value::Null => buffer.extend_from_slice(b"\x77\x03nil"),
        Value::Bool(true) => buffer.extend_from_slice(b"\x77\x04true"),
        Value::Bool(false) => buffer.extend_from_slice(b"\x77\x05false"),
        Value::String(text) => write_binary(text, buffer)?,
        Value::Number(n) => {
            if let Some(x) = n.as_u64().and_then(|x| u8::try_from(x).ok()) {
                buffer.extend_from_slice(&[SMALL_INT, x]);
            } else if let Some(x) = n.as_i64().and_then(|x| i32::try_from(x).ok()) {
                buffer.push(INT);
                buffer.extend_from_slice(&x.to_be_bytes());
            } else if let Some(magnitude) = n.as_u64().or_else(|| n.as_i64().map(i64::unsigned_abs))
            {
                let digits = magnitude.to_le_bytes();
                let len = u8::try_from((u64::BITS - magnitude.leading_zeros()).div_ceil(8))?;
                buffer.extend_from_slice(&[
                    SMALL_BIG,
                    len,
                    u8::from(n.as_i64().is_some_and(|x| x < 0)),
                ]);
                buffer.extend_from_slice(&digits[..usize::from(len)]);
            } else {
                buffer.push(FLOAT);
                buffer.extend_from_slice(&n.as_f64().context("invalid ETF number")?.to_be_bytes());
            }
        }
        Value::Array(values) => {
            if !values.is_empty() {
                buffer.push(LIST);
                buffer.extend_from_slice(&u32::try_from(values.len())?.to_be_bytes());
                for item in values {
                    encode(item, buffer)?;
                }
            }
            buffer.push(NIL);
        }
        Value::Object(fields) => {
            buffer.push(MAP);
            buffer.extend_from_slice(&u32::try_from(fields.len())?.to_be_bytes());
            for (key, item) in fields {
                write_binary(key, buffer)?;
                encode(item, buffer)?;
            }
        }
    }
    Ok(())
}

struct Reader<'a> {
    bytes: &'a [u8],
    remaining: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let (value, rest) = self
            .bytes
            .split_at_checked(len)
            .context("truncated ETF payload")?;
        self.bytes = rest;
        Ok(value)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into()?)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.fixed::<1>()?[0])
    }

    fn length(&mut self) -> Result<usize> {
        Ok(usize::try_from(u32::from_be_bytes(self.fixed()?))?)
    }

    fn term(&mut self, depth: u8, string_id: bool) -> Result<Value> {
        ensure!(
            depth <= 128 && self.remaining > 0,
            "ETF nesting or element limit exceeded"
        );
        self.remaining -= 1;
        let tag = self.byte()?;
        let value = match tag {
            SMALL_INT => Value::from(self.byte()?),
            INT => Value::from(i32::from_be_bytes(self.fixed()?)),
            FLOAT | OLD_FLOAT => {
                let x = if tag == FLOAT {
                    f64::from_be_bytes(self.fixed()?)
                } else {
                    let bytes = self.take(31)?.split(|n| *n == 0).next().unwrap_or_default();
                    std::str::from_utf8(bytes)?.parse()?
                };
                Value::Number(Number::from_f64(x).context("nonfinite ETF float")?)
            }
            SMALL_BIG | BIG => {
                let n = if tag == BIG {
                    self.length()?
                } else {
                    usize::from(self.byte()?)
                };
                ensure!(n <= 16, "ETF integer exceeds 128 bits");
                let sign = self.byte()?;
                ensure!(sign <= 1, "invalid ETF integer sign");
                let mut digits = [0; 16];
                digits[..n].copy_from_slice(self.take(n)?);
                let magnitude = u128::from_le_bytes(digits);
                if sign == 0 {
                    u64::try_from(magnitude)
                        .map_or_else(|_| Value::String(magnitude.to_string()), Value::from)
                } else {
                    let negative = format!("-{magnitude}");
                    negative
                        .parse::<i64>()
                        .map_or(Value::String(negative), Value::from)
                }
            }
            BINARY => {
                let n = self.length()?;
                let bytes = self.take(n)?;
                match std::str::from_utf8(bytes) {
                    Ok(text) => Value::from(text),
                    Err(_) => Value::String(STANDARD.encode(bytes)),
                }
            }
            ATOM | SMALL_ATOM | UTF8_ATOM | SMALL_UTF8_ATOM => {
                let n = if matches!(tag, ATOM | UTF8_ATOM) {
                    usize::from(u16::from_be_bytes(self.fixed()?))
                } else {
                    usize::from(self.byte()?)
                };
                let bytes = self.take(n)?;
                match bytes {
                    b"true" => Value::Bool(true),
                    b"false" => Value::Bool(false),
                    b"nil" | b"null" => Value::Null,
                    _ if matches!(tag, ATOM | SMALL_ATOM) => {
                        Value::String(bytes.iter().copied().map(char::from).collect())
                    }
                    _ => Value::from(std::str::from_utf8(bytes)?),
                }
            }
            NIL => Value::Array(Vec::new()),
            BYTE_LIST => {
                let n = usize::from(u16::from_be_bytes(self.fixed()?));
                self.remaining = self
                    .remaining
                    .checked_sub(n)
                    .context("ETF element limit exceeded")?;
                Value::Array(
                    self.take(n)?
                        .iter()
                        .map(|n| {
                            if string_id {
                                Value::String(n.to_string())
                            } else {
                                Value::from(*n)
                            }
                        })
                        .collect(),
                )
            }
            SMALL_TUPLE | TUPLE | LIST => {
                let n = if tag == SMALL_TUPLE {
                    usize::from(self.byte()?)
                } else {
                    self.length()?
                };
                ensure!(
                    n <= self.remaining && n <= self.bytes.len(),
                    "invalid ETF list length"
                );
                let mut values = Vec::new();
                for _ in 0..n {
                    values.push(self.term(depth + 1, string_id)?);
                }
                if tag == LIST {
                    ensure!(self.byte()? == NIL, "improper ETF list");
                }
                Value::Array(values)
            }
            MAP => {
                let n = self.length()?;
                ensure!(
                    n <= self.remaining / 2 && n <= self.bytes.len() / 2,
                    "invalid ETF map length"
                );
                let mut fields = Map::new();
                for _ in 0..n {
                    let key = match self.term(depth + 1, false)? {
                        Value::String(key) => key,
                        Value::Number(key) => key.to_string(),
                        _ => bail!("invalid ETF object key"),
                    };
                    let id = key == "id"
                        || key.ends_with("_id")
                        || key.ends_with("_ids")
                        || matches!(key.as_str(), "roles" | "permissions" | "allow" | "deny");
                    let value = self.term(depth + 1, id)?;
                    ensure!(
                        fields.insert(key, value).is_none(),
                        "duplicate ETF object key"
                    );
                }
                Value::Object(fields)
            }
            _ => bail!("unsupported Discord ETF term {tag}"),
        };
        if string_id && value.is_number() {
            return Ok(Value::String(value.to_string()));
        }
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gateway_etf_uses_binary_keys_and_preserves_snowflakes() {
        let value = json!({"op":0,"s":4_294_967_297_u64,"t":"READY","d":{"user":{"id":u64::MAX},"roles":[17],"ok":true,"extra":[null,-5_000_000_000_i64,3.5]}});
        let Message::Binary(bytes) = Encoding::Etf.message(&value).unwrap() else {
            panic!("expected a binary packet")
        };
        assert!(bytes.starts_with(&[131, 116, 0, 0, 0, 4, 109]));
        let decoded = Encoding::Etf.decode(&bytes).unwrap();
        assert_eq!(decoded["s"], value["s"]);
        assert_eq!(decoded["d"]["user"]["id"], u64::MAX.to_string());
        assert_eq!(decoded["d"]["roles"], json!(["17"]));
        assert_eq!(decoded["d"]["extra"], value["d"]["extra"]);
        assert_eq!(
            Encoding::Etf
                .decode(&[131, 109, 0, 0, 0, 2, 255, 0])
                .unwrap(),
            "/wA="
        );
        // Independently encoded map with an Erlang atom key.
        assert_eq!(
            Encoding::Etf
                .decode(&[131, 116, 0, 0, 0, 1, 119, 2, b'o', b'p', 97, 11])
                .unwrap(),
            json!({"op":11})
        );
        assert!(
            Encoding::Etf
                .decode(&[131, 108, 255, 255, 255, 255])
                .is_err()
        );
    }
}
