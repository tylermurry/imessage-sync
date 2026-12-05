//! Timestamp conversion helpers (no external date crate needed).

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds between the Unix epoch and the Apple/Cocoa epoch (2001-01-01Z).
pub const APPLE_EPOCH_UNIX_SECS: i64 = 978_307_200;

/// Raw `message.date` values at or above this magnitude are nanoseconds
/// (macOS 10.13+); smaller values are seconds (older releases). Seconds since
/// 2001 stay below 1e11 for roughly 3,000 years, while nanosecond values for any
/// date after early 2001 exceed it.
const NANOSECOND_THRESHOLD: i64 = 100_000_000_000;

/// Convert an Apple-epoch `message.date` to UTC Unix milliseconds.
///
/// Returns `None` for zero/absent values, which Apple uses for "unknown".
pub fn apple_to_unix_ms(raw: i64) -> Option<i64> {
    if raw == 0 {
        return None;
    }
    let apple_ms = if raw.abs() >= NANOSECOND_THRESHOLD {
        raw.div_euclid(1_000_000)
    } else {
        raw.checked_mul(1000)?
    };
    apple_ms.checked_add(APPLE_EPOCH_UNIX_SECS * 1000)
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn parts(unix_ms: i64) -> (i64, u32, u32, i64, i64, i64) {
    let secs = unix_ms.div_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    (y, m, d, sod / 3600, (sod % 3600) / 60, sod % 60)
}

/// `2026-12-05T17:00:00Z`
pub fn format_iso_utc(unix_ms: i64) -> String {
    let (y, mo, d, h, mi, s) = parts(unix_ms);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

/// `20261205T170000Z` (used in filenames)
pub fn format_compact_utc(unix_ms: i64) -> String {
    let (y, mo, d, h, mi, s) = parts(unix_ms);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_seconds_and_nanoseconds() {
        // 2026-12-05T16:42:00Z
        let unix_s = 1_796_488_920_i64;
        let apple_s = unix_s - APPLE_EPOCH_UNIX_SECS;
        assert_eq!(apple_to_unix_ms(apple_s), Some(unix_s * 1000));
        assert_eq!(
            apple_to_unix_ms(apple_s * 1_000_000_000 + 123_456_789),
            Some(unix_s * 1000 + 123)
        );
        assert_eq!(apple_to_unix_ms(0), None);
        assert_eq!(format_iso_utc(unix_s * 1000), "2026-12-05T16:42:00Z");
        assert_eq!(format_compact_utc(unix_s * 1000), "20261205T164200Z");
    }

    #[test]
    fn formats_epochs() {
        assert_eq!(format_iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(
            format_iso_utc(APPLE_EPOCH_UNIX_SECS * 1000),
            "2001-01-01T00:00:00Z"
        );
        assert_eq!(format_iso_utc(951_782_400_000), "2000-02-29T00:00:00Z");
    }
}
