pub type Time = u64;

pub const US: Time = 1_000;
pub const MS: Time = 1_000_000;
pub const SEC: Time = 1_000_000_000;

pub fn fmt_time(t: Time) -> String {
    format!("{:>4}.{:06}", t / SEC, (t % SEC) / US)
}

pub fn fmt_dur(t: Time) -> String {
    if t >= SEC {
        format!("{:.3}s", t as f64 / SEC as f64)
    } else if t >= MS {
        format!("{:.3}ms", t as f64 / MS as f64)
    } else if t >= US {
        format!("{:.1}us", t as f64 / US as f64)
    } else {
        format!("{t}ns")
    }
}

pub fn parse_dur(s: &str) -> Option<Time> {
    let s = s.trim();
    let split = s.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(s.len());
    let (num, unit) = s.split_at(split);
    let v: f64 = num.parse().ok()?;
    if v < 0.0 {
        return None;
    }
    let mul = match unit {
        "" if v == 0.0 => 1.0,
        "ns" => 1.0,
        "us" => 1e3,
        "ms" => 1e6,
        "s" => 1e9,
        "min" => 60e9,
        _ => return None,
    };
    Some((v * mul).round() as Time)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_dur("0"), Some(0));
        assert_eq!(parse_dur("2us"), Some(2 * US));
        assert_eq!(parse_dur("1.5ms"), Some(1_500_000));
        assert_eq!(parse_dur("3s"), Some(3 * SEC));
        assert_eq!(parse_dur("10"), None);
        assert_eq!(fmt_time(3 * SEC + 1_234 * US), "   3.001234");
    }
}
