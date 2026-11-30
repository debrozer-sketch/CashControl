//! Форматирование для UI: размеры, даты, права, скорость, время.

use chrono::{Local, TimeZone};

pub fn size(b: u64) -> String {
    const U: [&str; 5] = ["Б", "КБ", "МБ", "ГБ", "ТБ"];
    if b < 1024 {
        return format!("{b} Б");
    }
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v >= 100.0 {
        format!("{:.0} {}", v, U[i])
    } else if v >= 10.0 {
        format!("{:.1} {}", v, U[i])
    } else {
        format!("{:.2} {}", v, U[i])
    }
}

pub fn speed(bps: f64) -> String {
    if bps < 1.0 {
        "—".into()
    } else {
        format!("{}/с", size(bps as u64))
    }
}

pub fn eta(secs: Option<u64>) -> String {
    match secs {
        None => String::new(),
        Some(s) if s < 60 => format!("ещё {s} с"),
        Some(s) if s < 3600 => format!("ещё {} мин {} с", s / 60, s % 60),
        Some(s) => format!("ещё {} ч {} мин", s / 3600, (s % 3600) / 60),
    }
}

/// `2026-03-04 12:30` в локальной зоне; 0 — пусто.
pub fn datetime(unix: i64) -> String {
    if unix <= 0 {
        return String::new();
    }
    match Local.timestamp_opt(unix, 0).single() {
        Some(t) => t.format("%Y-%m-%d %H:%M").to_string(),
        None => String::new(),
    }
}

/// `rwxr-xr-x`
pub fn rwx(mode: u32) -> String {
    let mut s = String::with_capacity(9);
    for (i, ch) in "rwxrwxrwx".chars().enumerate() {
        s.push(if mode & (1 << (8 - i)) != 0 { ch } else { '-' });
    }
    if mode & 0o4000 != 0 {
        s.replace_range(2..3, if mode & 0o100 != 0 { "s" } else { "S" });
    }
    if mode & 0o2000 != 0 {
        s.replace_range(5..6, if mode & 0o010 != 0 { "s" } else { "S" });
    }
    if mode & 0o1000 != 0 {
        s.replace_range(8..9, if mode & 0o001 != 0 { "t" } else { "T" });
    }
    s
}

pub fn parse_octal(s: &str) -> Option<u32> {
    let t = s.trim();
    if t.is_empty() || t.len() > 4 || !t.chars().all(|c| ('0'..='7').contains(&c)) {
        return None;
    }
    u32::from_str_radix(t, 8).ok()
}

pub fn plural(n: usize, one: &str, few: &str, many: &str) -> String {
    let m100 = n % 100;
    let m10 = n % 10;
    let w = if (11..=14).contains(&m100) {
        many
    } else if m10 == 1 {
        one
    } else if (2..=4).contains(&m10) {
        few
    } else {
        many
    };
    format!("{n} {w}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(size(0), "0 Б");
        assert_eq!(size(1023), "1023 Б");
        assert_eq!(size(1536), "1.50 КБ");
        assert_eq!(size(5 * 1024 * 1024), "5.00 МБ");
        assert_eq!(size(150 * 1024 * 1024), "150 МБ");
        assert_eq!(rwx(0o755), "rwxr-xr-x");
        assert_eq!(rwx(0o644), "rw-r--r--");
        assert_eq!(rwx(0o4755), "rwsr-xr-x");
        assert_eq!(rwx(0o1777), "rwxrwxrwt");
        assert_eq!(parse_octal("755"), Some(0o755));
        assert_eq!(parse_octal("0644"), Some(0o644));
        assert_eq!(parse_octal("789"), None);
        assert_eq!(parse_octal(""), None);
        assert_eq!(plural(1, "файл", "файла", "файлов"), "1 файл");
        assert_eq!(plural(3, "файл", "файла", "файлов"), "3 файла");
        assert_eq!(plural(11, "файл", "файла", "файлов"), "11 файлов");
        assert_eq!(plural(21, "файл", "файла", "файлов"), "21 файл");
        assert_eq!(eta(Some(75)), "ещё 1 мин 15 с");
        assert_eq!(datetime(0), "");
        assert_eq!(speed(0.0), "—");
    }
}
