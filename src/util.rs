//! Time, ids, text. No dependencies beyond std.

use std::time::{SystemTime, UNIX_EPOCH};

/// Seconds since the epoch.
pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// `YYYY-MM-DDTHH:MM:SSZ` in UTC.
pub fn iso(secs: i64) -> String {
    let (y, m, d, hh, mm, ss) = civil(secs);
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, m, d, hh, mm, ss)
}

pub fn now() -> String {
    iso(unix_now())
}

pub fn today() -> String {
    iso(unix_now())[..10].to_string()
}

/// Howard Hinnant's civil_from_days, UTC.
fn civil(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (
        y,
        m,
        d,
        (rem / 3600) as u32,
        ((rem % 3600) / 60) as u32,
        (rem % 60) as u32,
    )
}

/// Parse `YYYY-MM-DDTHH:MM:SSZ` (or with a `+00:00` tail) back to seconds.
pub fn parse_iso(text: &str) -> Option<i64> {
    let b = text.as_bytes();
    let valid_len = (b.len() == 20 && b[19] == b'Z') || (b.len() == 25 && &b[19..] == b"+00:00");
    if !valid_len || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':'
    {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> {
        let s = text.get(a..z)?;
        if !s.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        s.parse::<i64>().ok()
    };
    let (y, m, d) = (num(0, 4)?, num(5, 7)? as u32, num(8, 10)? as u32);
    let (hh, mm, ss) = (num(11, 13)?, num(14, 16)?, num(17, 19)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let days = match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if y < 0 || d == 0 || d > days || hh >= 24 || mm >= 60 || ss >= 60 {
        return None;
    }
    Some(days_from_civil(y, m, d) * 86_400 + hh * 3600 + mm * 60 + ss)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn age_secs(stamp: &str) -> i64 {
    parse_iso(stamp).map(|t| unix_now() - t).unwrap_or(i64::MAX)
}

/// Is this process alive?  Used to tell a dead host from a live one.
pub fn pid_alive(pid: i64) -> bool {
    if pid <= 0 {
        return false;
    }
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Stable, dependency-free id: two FNV-1a passes over the parts.
pub fn key(parts: &[&str]) -> String {
    let mut a: u64 = 0xcbf2_9ce4_8422_2325;
    let mut b: u64 = 0x9e37_79b9_7f4a_7c15;
    for (i, p) in parts.iter().enumerate() {
        for byte in p.as_bytes() {
            a ^= *byte as u64;
            a = a.wrapping_mul(0x100_0000_01b3);
            b = b.rotate_left(7) ^ (*byte as u64).wrapping_mul(0x9e37_79b9);
        }
        a ^= i as u64;
        b = b.wrapping_add(i as u64 + 1);
    }
    format!("{:016x}{:08x}", a, (b & 0xffff_ffff) as u32)
}

pub fn short(prefix: &str, parts: &[&str]) -> String {
    format!("{}_{}", prefix, key(parts))
}

pub fn words(text: &str) -> usize {
    text.split_whitespace().count()
}

pub fn clip(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let head: String = text.chars().take(limit).collect();
    format!("{}… [{} chars more]", head, text.chars().count() - limit)
}

pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A glob over paths: `*` matches within one segment, `**` crosses `/`,
/// `?` matches one non-slash character.
pub fn glob_match(pat: &str, text: &str) -> bool {
    fn go(p: &[char], t: &[char]) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        match p[0] {
            '?' => !t.is_empty() && t[0] != '/' && go(&p[1..], &t[1..]),
            '*' => {
                if p.len() > 1 && p[1] == '*' {
                    let rest = &p[2..];
                    let mut i = 0;
                    loop {
                        if go(rest, &t[i..]) {
                            return true;
                        }
                        if i >= t.len() {
                            return false;
                        }
                        i += 1;
                    }
                } else {
                    let rest = &p[1..];
                    let mut i = 0;
                    loop {
                        if go(rest, &t[i..]) {
                            return true;
                        }
                        if i >= t.len() || t[i] == '/' {
                            return false;
                        }
                        i += 1;
                    }
                }
            }
            c => !t.is_empty() && t[0] == c && go(&p[1..], &t[1..]),
        }
    }
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = text.chars().collect();
    go(&p, &t)
}

/// A regex subset good enough for `recall`: literal text, `.` and `.*`,
/// case-insensitive. Full regexes are not worth a dependency here.
pub fn loose_match(pattern: &str, text: &str) -> bool {
    let hay = text.to_lowercase();
    let pat = pattern.to_lowercase();
    if pat.is_empty() {
        return true;
    }
    if !pat.contains('.') {
        return hay.contains(&pat);
    }
    let parts: Vec<&str> = pat.split(".*").collect();
    if parts.len() == 1 {
        // `.` matches one character
        let p: Vec<char> = pat.chars().collect();
        let h: Vec<char> = hay.chars().collect();
        if p.len() > h.len() {
            return false;
        }
        return h
            .windows(p.len())
            .any(|w| w.iter().zip(p.iter()).all(|(c, q)| *q == '.' || c == q));
    }
    let mut at = 0usize;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        match hay[at..].find(part) {
            Some(pos) => {
                at += pos + part.len();
            }
            None => {
                // the last part may match without a trailing `.*`
                let _ = i;
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_roundtrip() {
        let t = 1_700_000_000;
        assert_eq!(parse_iso(&iso(t)), Some(t));
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(parse_iso("1970-01-01T00:00:00+00:00"), Some(0));
    }

    #[test]
    fn malformed_age_is_not_zero() {
        assert_eq!(age_secs("not a date"), i64::MAX);
    }

    #[test]
    fn malformed_iso_is_none() {
        for bad in [
            "2026-13-01T00:00:00Z",
            "2026-02-30T00:00:00Z",
            "2026-01-01T24:00:00Z",
            "2026-01-01T00:60:00Z",
            "2026-01-01T00:00:60Z",
            "2026-01-01 00:00:00Z",
            "2026-01-01T00:00:00",
            "2026-01-01T00:00:00.000Z",
        ] {
            assert_eq!(parse_iso(bad), None, "{} must not parse", bad);
        }
    }

    #[test]
    fn keys_are_stable() {
        assert_eq!(key(&["a", "b"]), key(&["a", "b"]));
        assert_ne!(key(&["a", "b"]), key(&["b", "a"]));
    }

    #[test]
    fn globs() {
        assert!(glob_match("src/*.rs", "src/main.rs"));
        assert!(!glob_match("src/*.rs", "src/deep/main.rs"));
        assert!(glob_match("src/**/*.rs", "src/deep/main.rs"));
        assert!(glob_match("*.rs", "a.rs"));
        assert!(glob_match("a?c", "abc"));
    }

    #[test]
    fn loose_regex() {
        assert!(loose_match("MEMORY", "the memory is durable"));
        assert!(loose_match("mem.*opt", "memory optional"));
        assert!(!loose_match("zzz", "memory"));
    }
}
