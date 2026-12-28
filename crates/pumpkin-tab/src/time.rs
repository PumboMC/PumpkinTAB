//! The clock behind `%time%`, `%date%` and `%uptime%`.
//!
//! The plugin API has no time call, and the clock a WASI plugin does have reads UTC
//! with no time zone, so the offset comes from the config and does not follow daylight
//! saving.

/// Seconds since 1970 in UTC.
pub fn unix_seconds() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

/// The year, month and day `days` after 1970-01-01.
///
/// Howard Hinnant's `civil_from_days`, which counts from 0000-03-01 so that a leap day
/// is the last day of its year.
fn civil(days: i64) -> (i64, i64, i64) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// `seconds` written by `pattern`: `yyyy yy MM M dd d HH H hh h mm m ss s a`.
///
/// Anything else in the pattern is copied, and so is text between single quotes.
pub fn format(pattern: &str, seconds: i64) -> String {
    let (year, month, day) = civil(seconds.div_euclid(86_400));
    let of_day = seconds.rem_euclid(86_400);
    let (hour, minute, second) = (of_day / 3600, of_day / 60 % 60, of_day % 60);
    let half = if hour % 12 == 0 { 12 } else { hour % 12 };

    let mut out = String::new();
    let mut rest = pattern;
    while let Some(letter) = rest.chars().next() {
        if letter == '\'' {
            let quoted = &rest[1..];
            let end = quoted.find('\'').unwrap_or(quoted.len());
            out.push_str(&quoted[..end]);
            rest = quoted.get(end + 1..).unwrap_or_default();
            continue;
        }
        let width = rest.chars().take_while(|next| *next == letter).count();
        let value = match letter {
            'y' if width == 2 => Some(year % 100),
            'y' => Some(year),
            'M' => Some(month),
            'd' => Some(day),
            'H' => Some(hour),
            'h' => Some(half),
            'm' => Some(minute),
            's' => Some(second),
            _ => None,
        };
        match value {
            Some(value) => out.push_str(&format!("{value:0width$}")),
            None if letter == 'a' => out.push_str(if hour < 12 { "AM" } else { "PM" }),
            None => out.extend(std::iter::repeat_n(letter, width)),
        }
        rest = &rest[width * letter.len_utf8()..];
    }
    out
}

/// `seconds` as the two largest of days, hours, minutes and seconds.
pub fn duration(seconds: u64) -> String {
    let parts = [
        (seconds / 86_400, "d"),
        (seconds / 3600 % 24, "h"),
        (seconds / 60 % 60, "m"),
        (seconds % 60, "s"),
    ];
    let first = parts.iter().position(|(value, _)| *value > 0).unwrap_or(3);
    parts[first..]
        .iter()
        .take(2)
        .map(|(value, unit)| format!("{value}{unit}"))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_right_around_leap_days_and_before_the_epoch() {
        for (seconds, expected) in [
            (0, "1970-01-01 00:00:00"),
            (951_782_399, "2000-02-28 23:59:59"),
            (951_782_400, "2000-02-29 00:00:00"),
            (1_709_251_200, "2024-03-01 00:00:00"),
            (1_798_761_599, "2026-12-31 23:59:59"),
            (-1, "1969-12-31 23:59:59"),
        ] {
            assert_eq!(format("yyyy-MM-dd HH:mm:ss", seconds), expected);
        }
    }

    #[test]
    fn a_pattern_can_be_twelve_hour_and_carry_text() {
        assert_eq!(format("h:mm a", 0), "12:00 AM");
        assert_eq!(format("hh:mm a", 13 * 3600 + 300), "01:05 PM");
        assert_eq!(format("d.M.yy 'at' H", 86_400), "2.1.70 at 0");
        assert_eq!(format("ʜʜ 'open", 0), "ʜʜ open");
    }

    #[test]
    fn a_duration_keeps_its_two_largest_parts() {
        for (seconds, expected) in [
            (0, "0s"),
            (59, "59s"),
            (61, "1m 1s"),
            (3600, "1h 0m"),
            (200_000, "2d 7h"),
        ] {
            assert_eq!(duration(seconds), expected);
        }
    }
}
