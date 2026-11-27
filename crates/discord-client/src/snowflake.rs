//! Discord snowflakes: 64-bit IDs whose top 42 bits are milliseconds since the
//! Discord epoch, so IDs sort by time and a time can stand in for an ID.

#[cfg(feature = "native")]
use std::time::{SystemTime, UNIX_EPOCH};

/// 2015-01-01T00:00:00Z in Unix milliseconds.
const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;

/// The snowflake for the current instant.
#[cfg(feature = "native")]
pub fn now() -> u64 {
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    from_unix_ms(i64::try_from(unix_ms).unwrap_or(i64::MAX))
}

/// Parses a message ID, or a UTC date (`YYYY-MM-DD` or RFC 3339 like
/// `2026-11-06T13:15:33Z`) into the snowflake of that instant.
pub fn parse(input: &str) -> Result<String, String> {
    if input.len() > 15 && input.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(input.to_owned());
    }
    let invalid = || format!("{input:?} is not a date (YYYY-MM-DD or RFC 3339 UTC) or message ID");
    let field = |range: std::ops::Range<usize>| {
        input
            .get(range)
            .and_then(|digits| digits.parse::<i64>().ok())
            .ok_or_else(invalid)
    };
    let (year, month, day) = (field(0..4)?, field(5..7)?, field(8..10)?);
    let (hour, minute, second) = if input.len() >= 16 {
        (field(11..13)?, field(14..16)?, field(17..19).unwrap_or(0))
    } else {
        (0, 0, 0)
    };
    let seconds = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + minute * 60 + second;
    Ok(from_unix_ms(seconds * 1_000).to_string())
}

/// Normalizes a search or history bound to the first snowflake of its
/// millisecond. Accepts a snowflake, a UTC date (`YYYY-MM-DD`), or a date and
/// time (`T`, `t` or space separator; seconds and fraction optional; `Z`,
/// `±HH:MM` or no zone, which means UTC).
/// Instants before the Discord epoch clamp to `0`. This is the one parser for
/// every host: native REST, inbox search and the hosted Worker.
pub fn search_bound(input: &str) -> Result<String, String> {
    if !input.is_empty() && input.bytes().all(|b| b.is_ascii_digit()) {
        return input
            .parse::<u64>()
            .map(|id| id.to_string())
            .map_err(|_| format!("Invalid snowflake: {input}"));
    }
    // Wording is part of the MCP contract (tool argument errors).
    let fail = || format!("{input:?} is not a valid date, RFC 3339 timestamp, or message ID");
    let number = |part: Option<&str>| {
        part.filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|s| s.parse::<i64>().ok())
            .ok_or_else(fail)
    };
    let (year, month, day) = (
        number(input.get(..4))?,
        number(input.get(5..7))?,
        number(input.get(8..10))?,
    );
    if input.get(4..5) != Some("-") || input.get(7..8) != Some("-") {
        return Err(fail());
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let month_days = match month {
        2 => 28 + i64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return Err(fail()),
    };
    if !(1..=month_days).contains(&day) {
        return Err(fail());
    }
    let mut unix_ms = days_from_civil(year, month, day) * 86_400_000;
    if input.len() > 10 {
        let time = input[10..].strip_prefix(['T', 't', ' ']).ok_or_else(fail)?;
        let (hour, minute) = (number(time.get(..2))?, number(time.get(3..5))?);
        if time.get(2..3) != Some(":") || hour > 23 || minute > 59 {
            return Err(fail());
        }
        let after_minute = time.get(5..).ok_or_else(fail)?;
        let (second, tail) = match after_minute.strip_prefix(':') {
            Some(rest) => (number(rest.get(..2))?, rest.get(2..).ok_or_else(fail)?),
            None => (0, after_minute),
        };
        if second > 59 {
            return Err(fail());
        }
        let (fraction, zone) = tail.strip_prefix('.').map_or((None, tail), |tail| {
            let end = tail.bytes().take_while(u8::is_ascii_digit).count();
            (Some(&tail[..end]), &tail[end..])
        });
        let fraction_ms = match fraction {
            Some("") => return Err(fail()),
            Some(digits) => {
                let digits = &digits[..digits.len().min(3)];
                number(Some(digits))? * [100, 10, 1][digits.len() - 1]
            }
            None => 0,
        };
        // No zone means UTC.
        let offset_seconds = match zone.as_bytes() {
            [] | [b'Z' | b'z'] => 0,
            [sign @ (b'+' | b'-'), _, _, b':', _, _] => {
                let (hours, minutes) = (number(zone.get(1..3))?, number(zone.get(4..6))?);
                if hours > 23 || minutes > 59 {
                    return Err(fail());
                }
                (hours * 60 + minutes) * 60 * if *sign == b'+' { 1 } else { -1 }
            }
            _ => return Err(fail()),
        };
        unix_ms += (hour * 3_600 + minute * 60 + second - offset_seconds) * 1_000 + fraction_ms;
    }
    let millis = u64::try_from((unix_ms - DISCORD_EPOCH_MS).max(0)).unwrap_or(0);
    if millis > u64::MAX >> 22 {
        return Err(format!(
            "{input:?} is outside the range of Discord snowflakes"
        ));
    }
    Ok((millis << 22).to_string())
}

pub fn from_unix_ms(unix_ms: i64) -> u64 {
    u64::try_from(unix_ms - DISCORD_EPOCH_MS).unwrap_or(0) << 22
}

/// Unix milliseconds as an RFC 3339 UTC timestamp with second precision.
pub fn rfc3339(unix_ms: i64) -> String {
    let seconds = unix_ms.div_euclid(1_000);
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60
    )
}

/// The inverse of [`days_from_civil`].
const fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_from_march = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_from_march + 2) / 5 + 1;
    let month = if month_from_march < 10 {
        month_from_march + 3
    } else {
        month_from_march - 9
    };
    let year = year_of_era + era * 400 + if month <= 2 { 1 } else { 0 };
    (year, month, day)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's
/// `days_from_civil`).
const fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_from_march = if month > 2 { month - 3 } else { month + 9 };
    let day_of_year = (153 * month_from_march + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dates_and_ids() {
        // Message 1568252501185003622 was sent at 2026-11-06T13:15:33.005Z.
        let at: u64 = parse("2026-11-06T13:15:33Z").unwrap().parse().unwrap();
        assert_eq!((at >> 22) + 5, 1_568_252_501_185_003_622_u64 >> 22);
        assert_eq!(parse("2015-01-01").unwrap(), "0");
        assert_eq!(parse("1568252501185003622").unwrap(), "1568252501185003622");
        assert!(parse("yesterday").is_err());
        assert_eq!(rfc3339(1_793_970_933_005), "2026-11-06T13:15:33Z");
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
    }

    #[test]
    fn search_bound_normalizes_ids_dates_offsets_and_fractions() {
        assert_eq!(search_bound("42").unwrap(), "42");
        assert_eq!(
            search_bound("1568252501185003622").unwrap(),
            "1568252501185003622"
        );
        assert_eq!(search_bound("2015-01-01").unwrap(), "0");
        assert_eq!(
            search_bound("2026-01-01T10:00:00.123+05:30").unwrap(),
            search_bound("2026-01-01T04:30:00.123Z").unwrap()
        );
        assert_eq!(
            search_bound("2030-02-28T23:59:59.123456-03:30").unwrap(),
            search_bound("2030-03-01T03:29:59.123Z").unwrap()
        );
        assert_eq!(search_bound("2014-12-31T23:00:00-01:00").unwrap(), "0");
        assert_eq!(search_bound("2014-06-01").unwrap(), "0");
        assert_eq!(search_bound("2015-01-01T00:00:00.001Z").unwrap(), "4194304");
        assert_eq!(search_bound("2015-01-01t00:00:00.001z").unwrap(), "4194304");
        // Lenient forms of the MCP contract: space separator, no seconds, no zone.
        assert_eq!(
            search_bound("2026-01-01 04:30").unwrap(),
            search_bound("2026-01-01T04:30:00Z").unwrap()
        );
        assert_eq!(
            search_bound("2026-01-01T04:30:00").unwrap(),
            search_bound("2026-01-01T04:30:00Z").unwrap()
        );
        // The snowflake of 2026-11-06T13:15:33Z, consistent with `parse`.
        assert_eq!(
            search_bound("2026-11-06T13:15:33Z").unwrap(),
            parse("2026-11-06T13:15:33Z").unwrap()
        );
        for bad in [
            "2030-02-29T00:00:00Z",
            "2026-02-29",
            "2026-01-01T24:00:00Z",
            "2026-01-01T10:00:00.Z",
            "2026-01-01X10:00:00Z",
            "2026-01-01T10:00:00+0530",
            "2026-13-01",
            "yesterday",
            "",
            "9999-01-01",
        ] {
            assert!(search_bound(bad).is_err(), "{bad} should be rejected");
        }
    }
}
