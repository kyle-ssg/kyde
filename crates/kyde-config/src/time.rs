//! Times as Unix seconds — no clock or calendar crate needed for the few Kyde reads.

/// Seconds since the Unix epoch for an ISO-8601 UTC time (`2026-10-29T14:38:38Z`); fractional
/// seconds are dropped, as in the times Claude Code writes (`2026-12-15T11:00:00.731Z`).
///
/// ```
/// use kyde_config::time::iso_secs;
/// assert_eq!(iso_secs("2026-12-15T11:00:00.731Z"), Some(1_797_332_400));
/// assert_eq!(iso_secs("yesterday"), None);
/// ```
#[must_use]
pub fn iso_secs(iso: &str) -> Option<i64> {
    let (date, time) = iso.trim().split_once('T')?;
    let mut d = date.split('-').map(str::parse::<i64>);
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let mut tm = time
        .trim_end_matches('Z')
        .split(':')
        .map(|x| x.split('.').next().unwrap_or("0").parse::<i64>());
    let (hh, mm) = (tm.next()?.ok()?, tm.next()?.ok()?);
    let ss = tm.next().and_then(Result::ok).unwrap_or(0);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146_097 + doe - 719_468) * 86_400 + hh * 3600 + mm * 60 + ss)
}
