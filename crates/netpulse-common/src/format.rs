//! Human-readable byte/byte-rate formatting shared by the daemon (log lines)
//! and, via the same rules, the GUI (which reimplements it in JS so it can
//! react to the live units setting without a round-trip).

/// Decimal SI units — network throughput convention.
const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

fn scale(value: f64) -> (f64, &'static str) {
    let mut v = value;
    let mut unit = 0;
    while v >= 1000.0 && unit < UNITS.len() - 1 {
        v /= 1000.0;
        unit += 1;
    }
    (v, UNITS[unit])
}

fn render(value: f64, unit: &str, suffix: &str) -> String {
    if unit == "B" && value < 10.0 {
        return alloc::format!("{value:.1} {unit}{suffix}");
    }
    alloc::format!("{value:.2} {unit}{suffix}")
}

/// Format a byte-per-second rate, e.g. `1.50 MB/s` or (bits mode) `12.00 Mb/s`.
pub fn format_speed(bytes_per_sec: f64, bits: bool) -> String {
    if bytes_per_sec <= 0.0 {
        return if bits { "0 Kb/s".into() } else { "0 B/s".into() };
    }
    if bits {
        let (v, unit) = scale(bytes_per_sec * 8.0);
        // Byte units → bit units: lowercase the letter that becomes ambiguous.
        let unit = unit.replace('B', "b");
        render(v, &unit, "/s")
    } else {
        let (v, unit) = scale(bytes_per_sec);
        render(v, unit, "/s")
    }
}

/// Format a cumulative byte amount, e.g. `48.21 GB`.
pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".into();
    }
    let (v, unit) = scale(bytes as f64);
    render(v, unit, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speeds_below_one_kb_stay_in_bytes() {
        assert_eq!(format_speed(0.0, false), "0 B/s");
        assert_eq!(format_speed(1.0, false), "1.0 B/s");
        assert_eq!(format_speed(512.0, false), "512.00 B/s");
    }

    #[test]
    fn speeds_scale_in_decimal_units() {
        assert_eq!(format_speed(1024.0, false), "1.02 KB/s");
        assert_eq!(format_speed(1_500_000.0, false), "1.50 MB/s");
        assert_eq!(format_speed(0.0, true), "0 Kb/s");
        assert_eq!(format_speed(1_500_000.0, true), "12.00 Mb/s");
    }

    #[test]
    fn bytes_scale_and_never_go_negative() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(999), "999.00 B");
        assert_eq!(format_bytes(48_210_000_000), "48.21 GB");
        assert_eq!(format_speed(-5.0, false), "0 B/s");
    }
}
