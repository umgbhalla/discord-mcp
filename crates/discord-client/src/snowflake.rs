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
}
