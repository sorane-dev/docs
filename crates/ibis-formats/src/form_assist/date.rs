// SPDX-License-Identifier: AGPL-3.0-only
// Copyright (c) ibis inc. and masanork (contributed under the ibisOffice CLA, https://github.com/ibisjp/ibis-office/issues/226)
// Additional terms under AGPL-3.0 section 7(b): see NOTICE.

// ---------------------------------------------------------------------------
// 5. Japanese Era & Date Parsing / Formatting
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SimpleDate {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

fn era_start_year(era: &str) -> Option<i32> {
    match era {
        "令和" | "R" | "r" => Some(2018),
        "平成" | "H" | "h" => Some(1988),
        "昭和" | "S" | "s" => Some(1925),
        "大正" | "T" | "t" => Some(1911),
        "明治" | "M" | "m" => Some(1867),
        _ => None,
    }
}

fn valid_ymd(year: i32, month: u32, day: u32) -> bool {
    if !(1868..=2999).contains(&year) || !(1..=12).contains(&month) || day == 0 {
        return false;
    }
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if leap { 29 } else { 28 },
        _ => 0,
    };
    day <= max_day
}

/// Parses ISO (`YYYY-MM-DD`, `YYYY/MM/DD`) and Japanese Era (`令和8年11月25日`, `令和元年5月1日`, `R8.11.25`) dates.
pub fn parse_date_ymd(raw: &str) -> Option<SimpleDate> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    // Check Japanese Era prefix (kanji or single-letter R/H/S/T/M)
    for prefix in ["令和", "平成", "昭和", "大正", "明治", "R", "r", "H", "h", "S", "s", "T", "t", "M", "m"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            let base = era_start_year(prefix)?;
            let normalized = rest.replace('元', "1");
            let nums: Vec<u32> = normalized
                .split(|c: char| !c.is_ascii_digit())
                .filter(|seg| !seg.is_empty())
                .filter_map(|seg| seg.parse::<u32>().ok())
                .collect();
            if nums.len() == 3 && nums[0] >= 1 {
                let year = base + nums[0] as i32;
                if valid_ymd(year, nums[1], nums[2]) {
                    return Some(SimpleDate {
                        year,
                        month: nums[1],
                        day: nums[2],
                    });
                }
            }
            return None;
        }
    }
    // Standard YYYY-MM-DD / YYYY/MM/DD / YYYY年M月D日
    let nums: Vec<u32> = s
        .split(|c: char| !c.is_ascii_digit())
        .filter(|seg| !seg.is_empty())
        .filter_map(|seg| seg.parse::<u32>().ok())
        .collect();
    if nums.len() >= 3 {
        let year = nums[0] as i32;
        if valid_ymd(year, nums[1], nums[2]) {
            return Some(SimpleDate {
                year,
                month: nums[1],
                day: nums[2],
            });
        }
    }
    None
}

/// Converts a Gregorian date into `(era_name, era_year, month, day)`.
pub fn to_japanese_era(date: SimpleDate) -> Option<(&'static str, u32, u32, u32)> {
    let key = (date.year, date.month, date.day);
    if key >= (2019, 5, 1) {
        Some(("令和", (date.year - 2018) as u32, date.month, date.day))
    } else if key >= (1989, 1, 8) {
        Some(("平成", (date.year - 1988) as u32, date.month, date.day))
    } else if key >= (1926, 12, 25) {
        Some(("昭和", (date.year - 1925) as u32, date.month, date.day))
    } else if key >= (1912, 7, 30) {
        Some(("大正", (date.year - 1911) as u32, date.month, date.day))
    } else if key >= (1868, 1, 25) {
        Some(("明治", (date.year - 1867) as u32, date.month, date.day))
    } else {
        None
    }
}

/// Formats a date in Japanese Era notation (e.g. `"令和8年11月25日"`, `"令和元年5月1日"`).
pub fn format_date_ja(date: SimpleDate) -> String {
    match to_japanese_era(date) {
        Some((era, 1, m, d)) => format!("{era}元年{m}月{d}日"),
        Some((era, y, m, d)) => format!("{era}{y}年{m}月{d}日"),
        None => format!("{:04}-{:02}-{:02}", date.year, date.month, date.day),
    }
}

/// Helper to return current local/UTC date as `"YYYY-MM-DD"` on native platforms.
pub fn current_date_ymd() -> Option<String> {
    #[cfg(not(target_family = "wasm"))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_secs() as i64;
        let (year, m, d, _, _, _) = civil_datetime_from_unix(secs);
        Some(format!("{year:04}-{m:02}-{d:02}"))
    }
    #[cfg(target_family = "wasm")]
    {
        None
    }
}

/// Helper to return current UTC timestamp as ISO-8601 `"YYYY-MM-DDTHH:MM:SSZ"`.
pub fn current_utc_timestamp_iso() -> String {
    #[cfg(not(target_family = "wasm"))]
    {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let (year, m, d, hh, mm, ss) = civil_datetime_from_unix(secs);
        format!("{year:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
    }
    #[cfg(target_family = "wasm")]
    {
        "1970-01-01T00:00:00Z".to_string()
    }
}

#[cfg(not(target_family = "wasm"))]
fn civil_datetime_from_unix(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400) as u32;
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d, hh, mm, ss)
}

/// Computes lowercase hex SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let digest = ibis_doc_model::sd_jwt::sha256(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

