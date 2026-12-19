//! Small text formatters used across the UI (DESIGN.md "Voice & Content Strategy").

use std::time::{Duration, SystemTime};

/// Relative age like the design's `2m`, `14m`, `1h`, `3d`.
pub fn relative_age(at: SystemTime, now: SystemTime) -> String {
    let secs = now.duration_since(at).unwrap_or(Duration::ZERO).as_secs();
    match secs {
        0..60 => "now".into(),
        60..3600 => format!("{}m", secs / 60),
        3600..86_400 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// Mebibytes with one decimal, e.g. `11.4 MB` (Activity Monitor style).
pub fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
}

/// Compact duration for session labels: `15m`, `1h`, `1h 30m`.
pub fn short_duration(d: Duration) -> String {
    let mins = d.as_secs().div_ceil(60);
    match (mins / 60, mins % 60) {
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

/// 12-hour clock like `2:05 PM` from local hour/minute.
pub fn clock_12h(hour: u32, minute: u32) -> String {
    let (h, suffix) = match hour {
        0 => (12, "AM"),
        1..=11 => (hour, "AM"),
        12 => (12, "PM"),
        _ => (hour - 12, "PM"),
    };
    format!("{h}:{minute:02} {suffix}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100_000);
        let ago = |s| relative_age(now - Duration::from_secs(s), now);
        assert_eq!(ago(5), "now");
        assert_eq!(ago(120), "2m");
        assert_eq!(ago(3600), "1h");
        assert_eq!(ago(90_000), "1d");
    }

    #[test]
    fn durations_and_clock() {
        assert_eq!(short_duration(Duration::from_secs(15 * 60)), "15m");
        assert_eq!(short_duration(Duration::from_secs(3600)), "1h");
        assert_eq!(short_duration(Duration::from_secs(5400)), "1h 30m");
        assert_eq!(short_duration(Duration::from_secs(61)), "2m");
        assert_eq!(clock_12h(0, 5), "12:05 AM");
        assert_eq!(clock_12h(14, 5), "2:05 PM");
        assert_eq!(megabytes(11 * 1024 * 1024 + 400 * 1024), "11.4 MB");
    }
}
