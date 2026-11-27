//! Validate and normalize the legacy MCP date-or-snowflake input.

const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
const DAY_MS: i64 = 86_400_000;

pub(crate) fn search_bound(input: &str) -> Result<String, String> {
    if !input.is_empty() && input.bytes().all(|byte| byte.is_ascii_digit()) {
        return input
            .parse::<u64>()
            .map(|id| id.to_string())
            .map_err(|_| format!("Invalid snowflake: {input}"));
    }
    date_bound(input)
        .ok_or_else(|| format!("{input:?} is not a valid date, RFC 3339 timestamp, or message ID"))
}

fn date_bound(input: &str) -> Option<String> {
    let date = input.get(..10)?;
    let year = date_number(date.get(..4)?)?;
    let month = date_number(date.get(5..7)?)?;
    let day = date_number(date.get(8..)?)?;
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        2 => 28 + i64::from(leap),
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    if date.get(4..5)? != "-" || date.get(7..8)? != "-" || !(1..=days).contains(&day) {
        return None;
    }
    let day_ms = match date {
        "2014-12-31" => -DAY_MS,
        older if older < "2014-12-31" => -2 * DAY_MS,
        _ => {
            let millis = i64::try_from(
                discord_client::parse_snowflake(date)
                    .ok()?
                    .parse::<u64>()
                    .ok()?
                    >> 22,
            )
            .ok()?;
            if !discord_client::rfc3339(DISCORD_EPOCH_MS + millis).starts_with(date) {
                return None;
            }
            millis
        }
    };
    let time_ms = if input.len() == 10 {
        0
    } else {
        timestamp_ms(input.get(10..)?)?
    };
    let elapsed = u64::try_from((day_ms + time_ms).max(0)).ok()?;
    (elapsed <= (u64::MAX >> 22)).then(|| (elapsed << 22).to_string())
}

fn date_number(text: &str) -> Option<i64> {
    text.bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| text.parse().ok())
        .flatten()
}

fn timestamp_ms(time: &str) -> Option<i64> {
    let time = time.strip_prefix(['T', 't', ' '])?;
    let hour = date_number(time.get(..2)?)?;
    let minute = date_number(time.get(3..5)?)?;
    if time.get(2..3)? != ":" || hour >= 24 || minute >= 60 {
        return None;
    }
    let (second, rest) = if let Some(tail) = time.get(5..)?.strip_prefix(':') {
        (date_number(tail.get(..2)?)?, tail.get(2..)?)
    } else {
        (0, time.get(5..)?)
    };
    if second >= 60 {
        return None;
    }
    let (fraction, zone) = if let Some(fraction) = rest.strip_prefix('.') {
        let split = fraction
            .find(|ch: char| !ch.is_ascii_digit())
            .unwrap_or(fraction.len());
        if split == 0 {
            return None;
        }
        let digits = split.min(3);
        let ms = date_number(&fraction[..digits])? * [100, 10, 1][digits - 1];
        (ms, &fraction[split..])
    } else {
        (0, rest)
    };
    let offset = match zone {
        "" | "Z" | "z" => 0,
        _ if zone.len() == 6 && zone.get(3..4)? == ":" => {
            let sign = match zone.get(..1)? {
                "+" => 1,
                "-" => -1,
                _ => return None,
            };
            let (hours, minutes) = (date_number(zone.get(1..3)?)?, date_number(zone.get(4..)?)?);
            if hours >= 24 || minutes >= 60 {
                return None;
            }
            sign * (hours * 3600 + minutes * 60)
        }
        _ => return None,
    };
    Some((hour * 3600 + minute * 60 + second - offset) * 1000 + fraction)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_timezones_and_short_ids() {
        assert_eq!(search_bound("42").unwrap(), "42");
        assert_eq!(
            search_bound("2026-01-01T10:00:00.123+05:30").unwrap(),
            search_bound("2026-01-01T04:30:00.123Z").unwrap()
        );
        assert!(search_bound("2026-02-29").is_err());
        assert!(search_bound("2026-01-01T24:00:00Z").is_err());
    }
}
