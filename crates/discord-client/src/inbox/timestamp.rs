//! Microseconds since Discord's epoch, for comparing RFC 3339 timestamps
//! with different offsets and fractional precision.
use crate::snowflake;

pub(super) fn micros(text: &str) -> Option<i64> {
    const EPOCH: i64 = 1_420_070_400_000;
    let local = text.get(..19)?;
    let raw: u64 = snowflake::parse(local).ok()?.parse().ok()?;
    let ms = i64::try_from(raw >> 22).ok()?;
    if snowflake::rfc3339(EPOCH + ms).get(..19)? != local {
        return None;
    }
    let suffix = text.get(19..)?;
    let zone = suffix.find(['Z', '+', '-'])?;
    let (fraction, offset) = suffix.split_at(zone);
    let mut digits = [b'0'; 6];
    if !fraction.is_empty() {
        let f = fraction.strip_prefix('.')?.as_bytes();
        if f.is_empty() || !f.iter().all(u8::is_ascii_digit) {
            return None;
        }
        for (slot, digit) in digits.iter_mut().zip(f) {
            *slot = *digit;
        }
    }
    let subsecond: i64 = std::str::from_utf8(&digits).ok()?.parse().ok()?;
    let offset = if offset == "Z" {
        0
    } else {
        if offset.len() != 6 || offset.get(3..4)? != ":" {
            return None;
        }
        let h: i64 = offset.get(1..3)?.parse().ok()?;
        let m: i64 = offset.get(4..6)?.parse().ok()?;
        if !(0..=23).contains(&h) || !(0..=59).contains(&m) {
            return None;
        }
        let sign = if offset.starts_with('-') { -1 } else { 1 };
        sign * (h * 60 + m) * 60 * 1_000_000
    };
    Some(ms * 1_000 + subsecond - offset)
}
