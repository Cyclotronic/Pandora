//! Shared time-series X-axis mode (`GraphTimeAxisMode`) and adaptive UTC timestamp /
//! elapsed-since-epoch tick generation & formatting helpers.
//!
//! All time-based graphs across Pandora (desktop GUI, embedded web dashboard, and vector PDF
//! exports) plot elapsed time relative to the active epoch origin
//! (`GraphTimeAxisMode::ElapsedSinceEpoch`) by default, with a persisted operator option to
//! switch to each record's actual UTC timestamp (`GraphTimeAxisMode::Timestamp`).

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// X-axis display mode for all time-series graphs across GUI, Web Dashboard, and PDF exports.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GraphTimeAxisMode {
    /// Plot elapsed time relative to the active epoch origin (session start or custom
    /// right-click "Set as Epoch" origin) using adaptive engineering units (`s`, `min`, `h`, `d`, `mo`) (default).
    #[default]
    ElapsedSinceEpoch,
    /// Plot every record at its actual UTC timestamp (`timestamp_utc`).
    Timestamp,
}

impl GraphTimeAxisMode {
    pub const ALL: [Self; 2] = [Self::ElapsedSinceEpoch, Self::Timestamp];

    #[inline]
    pub const fn is_timestamp(self) -> bool {
        matches!(self, Self::Timestamp)
    }

    #[inline]
    pub const fn is_elapsed(self) -> bool {
        matches!(self, Self::ElapsedSinceEpoch)
    }

    #[inline]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Timestamp => "Timestamp",
            Self::ElapsedSinceEpoch => "Elapsed",
        }
    }

    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Timestamp => "Timestamp (UTC)",
            Self::ElapsedSinceEpoch => "Elapsed Since Epoch",
        }
    }

    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Timestamp => "timestamp",
            Self::ElapsedSinceEpoch => "elapsed_since_epoch",
        }
    }

    pub fn parse_mode(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "timestamp" | "utc" | "ts" => Some(Self::Timestamp),
            "elapsed" | "elapsed_since_epoch" | "epoch" => Some(Self::ElapsedSinceEpoch),
            _ => None,
        }
    }
}

/// Converts a `DateTime<Utc>` into floating-point Unix epoch seconds with sub-second precision.
#[inline]
pub fn datetime_to_unix_secs(dt: DateTime<Utc>) -> f64 {
    dt.timestamp() as f64 + (dt.timestamp_subsec_nanos() as f64) * 1e-9
}

/// Converts floating-point Unix epoch seconds back into a `DateTime<Utc>`, returning `None`
/// for non-finite or out-of-range values.
pub fn unix_secs_to_datetime(unix_secs: f64) -> Option<DateTime<Utc>> {
    if !unix_secs.is_finite() {
        return None;
    }
    // Clamp to sensible calendar range (year 1970..=3000) to avoid chrono overflow panics.
    if !(-62_135_596_800.0..=32_503_680_000.0).contains(&unix_secs) {
        return None;
    }
    let whole = unix_secs.floor() as i64;
    let frac = ((unix_secs - whole as f64) * 1e9)
        .round()
        .clamp(0.0, 999_999_999.0) as u32;
    Utc.timestamp_opt(whole, frac).single()
}

/// Parses an RFC 3339 or common UTC timestamp string (`YYYY-MM-DD HH:MM:SS`, `YYYY-MM-DDTHH:MM:SSZ`)
/// into floating-point Unix epoch seconds.
pub fn parse_timestamp_to_unix_secs(ts: &str) -> Option<f64> {
    let trimmed = ts.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(datetime_to_unix_secs(dt.with_timezone(&Utc)));
    }
    let cleaned = trimmed
        .trim_end_matches(" UTC")
        .trim_end_matches('Z')
        .trim();
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%d",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(cleaned, fmt) {
            return Some(datetime_to_unix_secs(Utc.from_utc_datetime(&ndt)));
        }
    }
    if let Ok(nd) = chrono::NaiveDate::parse_from_str(cleaned, "%Y-%m-%d") {
        if let Some(ndt) = nd.and_hms_opt(0, 0, 0) {
            return Some(datetime_to_unix_secs(Utc.from_utc_datetime(&ndt)));
        }
    }
    None
}

/// Maps a record timestamp (Unix seconds) to its plot X coordinate for the active axis mode.
///
/// - `Timestamp`: `timestamp_unix_secs`
/// - `ElapsedSinceEpoch`: `timestamp_unix_secs - origin_unix_secs` (elapsed seconds)
#[inline]
pub fn time_plot_x(
    mode: GraphTimeAxisMode,
    timestamp_unix_secs: f64,
    origin_unix_secs: f64,
) -> f64 {
    match mode {
        GraphTimeAxisMode::Timestamp => timestamp_unix_secs,
        GraphTimeAxisMode::ElapsedSinceEpoch => timestamp_unix_secs - origin_unix_secs,
    }
}

/// Maps an elapsed duration in days (relative to `origin_unix_secs`) to its plot X coordinate.
///
/// Keeps all drift/regression/forecast math invariant in elapsed days while plotting smoothly
/// on either UTC timestamps (including future forecast dates) or elapsed seconds.
#[inline]
pub fn elapsed_days_to_plot_x(
    mode: GraphTimeAxisMode,
    elapsed_days: f64,
    origin_unix_secs: f64,
) -> f64 {
    let elapsed_secs = elapsed_days * 86_400.0;
    match mode {
        GraphTimeAxisMode::Timestamp => origin_unix_secs + elapsed_secs,
        GraphTimeAxisMode::ElapsedSinceEpoch => elapsed_secs,
    }
}

/// Recovers `(unix_secs, elapsed_secs)` from a plot X coordinate given the active mode and
/// epoch origin (Unix seconds). Useful for hover tooltips that display both UTC timestamp and
/// elapsed time.
#[inline]
pub fn plot_x_to_timestamp_and_elapsed(
    mode: GraphTimeAxisMode,
    plot_x: f64,
    origin_unix_secs: f64,
) -> (f64, f64) {
    match mode {
        GraphTimeAxisMode::Timestamp => (plot_x, plot_x - origin_unix_secs),
        GraphTimeAxisMode::ElapsedSinceEpoch => (origin_unix_secs + plot_x, plot_x),
    }
}

/// Returns the adaptive engineering unit `(unit_str, divisor_secs)` for an elapsed time span.
///
/// Matches the engineering ladder `s`, `min`, `h`, `d`, `mo`.
pub fn elapsed_axis_unit(span_secs: f64) -> (&'static str, f64) {
    let span = span_secs.abs();
    if span < 120.0 {
        ("s", 1.0)
    } else if span < 7_200.0 {
        ("min", 60.0)
    } else if span < 172_800.0 {
        ("h", 3_600.0)
    } else if span < 7_776_000.0 {
        ("d", 86_400.0)
    } else {
        ("mo", 2_592_000.0)
    }
}

/// Formats an elapsed duration in seconds using adaptive engineering units (`s`, `min`, `h`, `d`, `mo`).
pub fn format_elapsed_engineering(elapsed_secs: f64) -> String {
    if !elapsed_secs.is_finite() {
        return "—".to_string();
    }
    let abs = elapsed_secs.abs();
    let sign = if elapsed_secs < -1e-9 { "-" } else { "" };
    if (abs * 10.0).round() < 1_200.0 {
        let v = (abs * 10.0).round() / 10.0;
        let s = if v == 0.0 { "" } else { sign };
        format!("{s}{v:.1} s")
    } else if ((abs / 60.0) * 100.0).round() < 12_000.0 {
        format!("{sign}{:.2} min", abs / 60.0)
    } else if ((abs / 3_600.0) * 100.0).round() < 4_800.0 {
        format!("{sign}{:.2} h", abs / 3_600.0)
    } else if ((abs / 86_400.0) * 100.0).round() < 9_000.0 {
        format!("{sign}{:.2} d", abs / 86_400.0)
    } else {
        format!("{sign}{:.2} mo", abs / 2_592_000.0)
    }
}

/// Selects clean clock/calendar-aligned UTC timestamp tick step (in seconds) and tick values
/// covering `[t_min_secs, t_max_secs]` with at most `max_ticks` ticks so labels never overlap.
pub fn choose_utc_timestamp_ticks(
    t_min_secs: f64,
    t_max_secs: f64,
    max_ticks: usize,
) -> (Vec<f64>, f64) {
    let max_t = max_ticks.max(2);
    if !t_min_secs.is_finite() || !t_max_secs.is_finite() {
        return (Vec::new(), 1.0);
    }
    let lo = t_min_secs.min(t_max_secs);
    let hi = t_min_secs.max(t_max_secs);
    let half_span = (hi * 0.5 - lo * 0.5).abs();
    if !half_span.is_finite() {
        return (Vec::new(), 1.0);
    }
    let span = if (hi - lo).is_finite() {
        (hi - lo).max(1e-6)
    } else {
        (half_span * 2.0).max(1e-6)
    };

    // Clean UTC clock/calendar step ladder in seconds.
    const STEPS: &[f64] = &[
        1.0,
        2.0,
        5.0,
        10.0,
        15.0,
        30.0,
        60.0,         // 1 min
        120.0,        // 2 min
        300.0,        // 5 min
        600.0,        // 10 min
        900.0,        // 15 min
        1_800.0,      // 30 min
        3_600.0,      // 1 h
        7_200.0,      // 2 h
        10_800.0,     // 3 h
        21_600.0,     // 6 h
        43_200.0,     // 12 h
        86_400.0,     // 1 d
        172_800.0,    // 2 d
        259_200.0,    // 3 d
        604_800.0,    // 7 d
        1_209_600.0,  // 14 d
        2_592_000.0,  // 30 d
        5_184_000.0,  // 60 d
        7_776_000.0,  // 90 d
        15_552_000.0, // 180 d
        31_536_000.0, // 365 d
    ];

    let target_step = if span.is_finite() {
        (span / (max_t as f64)).max(1e-6)
    } else {
        ((half_span / (max_t as f64)) * 2.0).max(1e-6)
    };
    let mut step = STEPS
        .iter()
        .copied()
        .find(|&s| s >= target_step)
        .unwrap_or_else(|| {
            let yrs = (target_step / 31_536_000.0).ceil().max(1.0);
            let s = 31_536_000.0 * yrs;
            if s.is_finite() && s > 0.0 {
                s
            } else {
                target_step.max(31_536_000.0)
            }
        });
    if !step.is_finite() || step <= 0.0 {
        return (Vec::new(), 1.0);
    }

    // Ensure the aligned tick count never exceeds `max_t`.
    loop {
        let first_q = (lo / step).ceil();
        let last_q = (hi / step).floor();
        let first = first_q * step;
        let count_f = (last_q - first_q) + 1.0;
        let count = if !first.is_finite()
            || !first_q.is_finite()
            || !last_q.is_finite()
            || last_q < first_q
            || (first / step) > (hi / step) + 1e-6
        {
            0
        } else if count_f.is_finite() && count_f > 0.0 {
            (count_f as usize).min(max_t + 2)
        } else {
            max_t + 2
        };
        if count <= max_t || step >= 31_536_000.0 * 100.0 {
            let mut ticks = Vec::with_capacity(count.min(max_t + 2));
            if first.is_finite() {
                for k in 0..=max_t {
                    let t = first + (k as f64) * step;
                    if !t.is_finite()
                        || (t / step) - (hi / step) > 1e-6
                        || ticks.last().is_some_and(|&prev| t <= prev)
                    {
                        break;
                    }
                    ticks.push(t);
                }
            }
            if ticks.is_empty() {
                ticks.push(lo);
                if (hi / step - lo / step).abs() > 1e-6 && hi > lo {
                    ticks.push(hi);
                }
            }
            return (ticks, step);
        }
        // Advance to next larger step.
        if let Some(&next) = STEPS.iter().find(|&&s| s > step) {
            step = next;
        } else if (step * 2.0).is_finite() {
            step *= 2.0;
        } else {
            return (vec![lo], step);
        }
    }
}

/// Formats a UTC timestamp tick label adaptively based on the visible time span (`span_secs`):
/// - Short runs (`< 6 h`): `HH:MM:SS`
/// - Multi-hour / multi-day runs (`6 h .. 14 d`): `MM-DD HH:MM`
/// - Multi-week / multi-month runs (`>= 14 d`): `YYYY-MM-DD`
pub fn format_utc_timestamp_tick(unix_secs: f64, span_secs: f64) -> String {
    let Some(dt) = unix_secs_to_datetime(unix_secs) else {
        return String::new();
    };
    let span = span_secs.abs();
    if span < 6.0 * 3_600.0 {
        dt.format("%H:%M:%S").to_string()
    } else if span < 14.0 * 86_400.0 {
        dt.format("%m-%d %H:%M").to_string()
    } else {
        dt.format("%Y-%m-%d").to_string()
    }
}

/// Formats an exact UTC timestamp for hover tooltips (`YYYY-MM-DD HH:MM:SS UTC`).
pub fn format_utc_timestamp_full(unix_secs: f64) -> String {
    unix_secs_to_datetime(unix_secs)
        .map(|dt| dt.format("%Y-%m-%d %H:%M:%S UTC").to_string())
        .unwrap_or_else(|| "—".to_string())
}

/// Formats an X-axis title string for the active `GraphTimeAxisMode` and visible span.
///
/// - `Timestamp`: `"Timestamp (UTC)"` (or `"Timestamp (UTC — {suffix})"` if `suffix` is `Some`)
/// - `ElapsedSinceEpoch`: `"Elapsed Time ({unit})"` (or `"Elapsed Time ({unit} — {suffix})"`)
pub fn format_time_axis_label(
    mode: GraphTimeAxisMode,
    span_secs: f64,
    suffix: Option<&str>,
) -> String {
    match mode {
        GraphTimeAxisMode::Timestamp => match suffix {
            Some(s) if !s.is_empty() => format!("Timestamp (UTC — {s})"),
            _ => "Timestamp (UTC)".to_string(),
        },
        GraphTimeAxisMode::ElapsedSinceEpoch => {
            let (unit, _) = elapsed_axis_unit(span_secs);
            match suffix {
                Some(s) if !s.is_empty() => format!("Elapsed Time ({unit} — {s})"),
                _ => format!("Elapsed Time ({unit})"),
            }
        }
    }
}

/// Formats an elapsed tick value in seconds using the engineering unit for `span_secs`.
pub fn format_elapsed_tick(elapsed_secs: f64, span_secs: f64) -> String {
    if !elapsed_secs.is_finite() {
        return String::new();
    }
    let (unit, div) = elapsed_axis_unit(span_secs);
    let val = elapsed_secs / div;
    let span_u = (span_secs.abs() / div).max(1e-6);
    if span_u < 2.0 {
        let v = if val.abs() < 0.005 { 0.0 } else { val };
        format!("{v:.2} {unit}")
    } else if span_u < 20.0 {
        let v = if val.abs() < 0.05 { 0.0 } else { val };
        format!("{v:.1} {unit}")
    } else {
        let v = if val.abs() < 0.5 { 0.0 } else { val };
        format!("{v:.0} {unit}")
    }
}

/// Selects clean ticks in elapsed-seconds space for `ElapsedSinceEpoch` mode so ticks align
/// cleanly to the active engineering unit (`s`, `min`, `h`, `d`, `mo`).
pub fn choose_elapsed_ticks(
    e_min_secs: f64,
    e_max_secs: f64,
    max_ticks: usize,
) -> (Vec<f64>, f64, &'static str, f64) {
    let max_t = max_ticks.max(2);
    if !e_min_secs.is_finite() || !e_max_secs.is_finite() {
        return (Vec::new(), 1.0, "s", 1.0);
    }
    let lo = e_min_secs.min(e_max_secs);
    let hi = e_min_secs.max(e_max_secs);
    let half_span = (hi * 0.5 - lo * 0.5).abs();
    if !half_span.is_finite() {
        return (Vec::new(), 1.0, "s", 1.0);
    }
    let span = if (hi - lo).is_finite() {
        (hi - lo).max(1e-6)
    } else {
        (half_span * 2.0).max(1e-6)
    };
    let (unit, div) = elapsed_axis_unit(if span.is_finite() { span } else { f64::MAX });
    let span_u = ((hi * 0.5 / div) - (lo * 0.5 / div)).abs() * 2.0;
    let span_u = if span_u.is_finite() {
        span_u.max(1e-9)
    } else {
        f64::MAX
    };
    let raw_step = (span_u / (max_t as f64)).max(1e-9);
    let mag = 10.0_f64.powf(raw_step.log10().floor());
    let norm = raw_step / mag;
    let nice = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 2.5 {
        2.5
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    let step_u = nice * mag;
    let mut step_s = step_u * div;
    if !step_s.is_finite() || step_s <= 0.0 {
        step_s = ((half_span / (max_t as f64)) * 2.0).max(1e-6);
        if !step_s.is_finite() || step_s <= 0.0 {
            step_s = half_span.max(1.0);
        }
    }
    let first = (lo / step_s).ceil() * step_s;
    let mut ticks = Vec::with_capacity(max_t + 3);
    if first.is_finite() {
        for k in 0..=(max_t + 2) {
            let t = first + (k as f64) * step_s;
            if !t.is_finite()
                || (t / step_s) - (hi / step_s) > 1e-6
                || ticks.last().is_some_and(|&prev| t <= prev)
            {
                break;
            }
            ticks.push(if t.abs() < step_s * 1e-9 { 0.0 } else { t });
        }
    }
    if ticks.is_empty() {
        ticks.push(lo);
        if (hi / step_s - lo / step_s).abs() > 1e-6 && hi > lo {
            ticks.push(hi);
        }
    }
    (ticks, step_s, unit, div)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_mode_is_elapsed_since_epoch_and_roundtrips() {
        assert_eq!(
            GraphTimeAxisMode::default(),
            GraphTimeAxisMode::ElapsedSinceEpoch
        );
        assert!(GraphTimeAxisMode::default().is_elapsed());
        assert!(!GraphTimeAxisMode::default().is_timestamp());

        let j_ts = serde_json::to_string(&GraphTimeAxisMode::Timestamp).unwrap();
        assert_eq!(j_ts, "\"timestamp\"");
        assert_eq!(
            serde_json::from_str::<GraphTimeAxisMode>(&j_ts).unwrap(),
            GraphTimeAxisMode::Timestamp
        );

        let j_el = serde_json::to_string(&GraphTimeAxisMode::ElapsedSinceEpoch).unwrap();
        assert_eq!(j_el, "\"elapsed_since_epoch\"");
        assert_eq!(
            serde_json::from_str::<GraphTimeAxisMode>(&j_el).unwrap(),
            GraphTimeAxisMode::ElapsedSinceEpoch
        );

        assert_eq!(
            GraphTimeAxisMode::parse_mode("timestamp"),
            Some(GraphTimeAxisMode::Timestamp)
        );
        assert_eq!(
            GraphTimeAxisMode::parse_mode("elapsed_since_epoch"),
            Some(GraphTimeAxisMode::ElapsedSinceEpoch)
        );
    }

    #[test]
    fn adaptive_utc_timestamp_tick_formatting_across_spans() {
        let dt = Utc.with_ymd_and_hms(2026, 12, 18, 14, 25, 30).unwrap();
        let unix = datetime_to_unix_secs(dt);

        // Short span (10 minutes) -> HH:MM:SS
        assert_eq!(format_utc_timestamp_tick(unix, 600.0), "14:25:30");

        // Medium span (2 days) -> MM-DD HH:MM
        assert_eq!(
            format_utc_timestamp_tick(unix, 2.0 * 86_400.0),
            "12-18 14:25"
        );

        // Long span (45 days) -> YYYY-MM-DD
        assert_eq!(
            format_utc_timestamp_tick(unix, 45.0 * 86_400.0),
            "2026-12-18"
        );

        // Full hover timestamp
        assert_eq!(format_utc_timestamp_full(unix), "2026-12-18 14:25:30 UTC");
    }

    #[test]
    fn utc_tick_selection_respects_max_ticks_and_monotonic() {
        let t0 = datetime_to_unix_secs(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap());
        for span in [30.0, 900.0, 36_000.0, 5.0 * 86_400.0, 90.0 * 86_400.0] {
            let (ticks, step) = choose_utc_timestamp_ticks(t0, t0 + span, 6);
            assert!(step > 0.0);
            assert!(!ticks.is_empty());
            assert!(
                ticks.len() <= 6,
                "span={span} produced {} ticks",
                ticks.len()
            );
            for w in ticks.windows(2) {
                assert!(w[1] > w[0]);
            }
        }
    }

    #[test]
    fn elapsed_since_epoch_mapping_with_default_and_custom_origins() {
        let t0 = datetime_to_unix_secs(Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap());
        let t_mid = t0 + 5.0 * 86_400.0;
        let t_end = t0 + 12.5 * 86_400.0;

        // Default origin = t0
        assert!((time_plot_x(GraphTimeAxisMode::Timestamp, t_end, t0) - t_end).abs() < 1e-6);
        assert!(
            (time_plot_x(GraphTimeAxisMode::ElapsedSinceEpoch, t_end, t0) - 12.5 * 86_400.0).abs()
                < 1e-6
        );

        // Custom epoch origin = t_mid (Day 5)
        assert!((time_plot_x(GraphTimeAxisMode::Timestamp, t_end, t_mid) - t_end).abs() < 1e-6);
        assert!(
            (time_plot_x(GraphTimeAxisMode::ElapsedSinceEpoch, t_end, t_mid) - 7.5 * 86_400.0)
                .abs()
                < 1e-6
        );
        // Pre-epoch sample relative to custom origin has negative elapsed time
        assert!(
            (time_plot_x(GraphTimeAxisMode::ElapsedSinceEpoch, t0, t_mid) + 5.0 * 86_400.0).abs()
                < 1e-6
        );

        // Forecast extension (+30 days from t_end)
        let f_ts = elapsed_days_to_plot_x(GraphTimeAxisMode::Timestamp, 42.5, t0);
        let expected_f = t0 + 42.5 * 86_400.0;
        assert!((f_ts - expected_f).abs() < 1e-6);

        let f_el = elapsed_days_to_plot_x(GraphTimeAxisMode::ElapsedSinceEpoch, 42.5, t0);
        assert!((f_el - 42.5 * 86_400.0).abs() < 1e-6);

        // Round-trip plot_x -> (ts, elapsed)
        let (rt_ts, rt_el) =
            plot_x_to_timestamp_and_elapsed(GraphTimeAxisMode::Timestamp, t_end, t_mid);
        assert!((rt_ts - t_end).abs() < 1e-6);
        assert!((rt_el - 7.5 * 86_400.0).abs() < 1e-6);

        let (rt_ts2, rt_el2) = plot_x_to_timestamp_and_elapsed(
            GraphTimeAxisMode::ElapsedSinceEpoch,
            7.5 * 86_400.0,
            t_mid,
        );
        assert!((rt_ts2 - t_end).abs() < 1e-6);
        assert!((rt_el2 - 7.5 * 86_400.0).abs() < 1e-6);
    }

    #[test]
    fn elapsed_engineering_units_and_axis_labels() {
        assert_eq!(format_elapsed_engineering(45.2), "45.2 s");
        assert_eq!(format_elapsed_engineering(900.0), "15.00 min");
        assert_eq!(format_elapsed_engineering(36_000.0), "10.00 h");
        assert_eq!(format_elapsed_engineering(3.5 * 86_400.0), "3.50 d");
        assert_eq!(format_elapsed_engineering(-1.25 * 86_400.0), "-30.00 h");
        assert_eq!(format_elapsed_engineering(-3.5 * 86_400.0), "-3.50 d");

        assert_eq!(
            format_time_axis_label(GraphTimeAxisMode::Timestamp, 600.0, None),
            "Timestamp (UTC)"
        );
        assert_eq!(
            format_time_axis_label(
                GraphTimeAxisMode::Timestamp,
                86_400.0 * 30.0,
                Some("Historical + 30-Day Forward Forecast")
            ),
            "Timestamp (UTC — Historical + 30-Day Forward Forecast)"
        );
        assert_eq!(
            format_time_axis_label(GraphTimeAxisMode::ElapsedSinceEpoch, 5.0 * 86_400.0, None),
            "Elapsed Time (d)"
        );
    }

    #[test]
    fn extreme_tick_bounds_stay_bounded() {
        let cases = [
            (0.0, 0.0),
            (1.7e9, 1.7e9),
            (1.7e9, 1.7e9 + 1e-12),
            (1e18, 1e18 + 100.0),
            (-1e18, 1e18),
            (0.0, 1e308),
            (-1e308, 1e308),
            (f64::MIN, f64::MAX),
            (100.0, -100.0),
            (f64::NAN, 100.0),
            (0.0, f64::INFINITY),
            (f64::NEG_INFINITY, f64::INFINITY),
        ];

        for (lo, hi) in cases {
            let (utc_ticks, utc_step) = choose_utc_timestamp_ticks(lo, hi, 6);
            assert!(
                utc_step.is_finite() && utc_step > 0.0,
                "UTC step must stay finite and positive for ({lo}, {hi}), got {utc_step}"
            );
            assert!(
                utc_ticks.len() <= 8,
                "UTC ticks count must stay bounded for ({lo}, {hi}), got {}",
                utc_ticks.len()
            );
            assert!(
                utc_ticks.iter().all(|t| t.is_finite()),
                "UTC ticks must all be finite for ({lo}, {hi}): {utc_ticks:?}"
            );
            for w in utc_ticks.windows(2) {
                assert!(
                    w[1] > w[0],
                    "UTC ticks must be strictly increasing: {utc_ticks:?}"
                );
            }

            let (el_ticks, el_step, _, div) = choose_elapsed_ticks(lo, hi, 7);
            assert!(
                el_step.is_finite() && el_step > 0.0 && div.is_finite() && div > 0.0,
                "Elapsed step/div must stay finite and positive for ({lo}, {hi}), got ({el_step}, {div})"
            );
            assert!(
                el_ticks.len() <= 10,
                "Elapsed ticks count must stay bounded for ({lo}, {hi}), got {}",
                el_ticks.len()
            );
            assert!(
                el_ticks.iter().all(|t| t.is_finite()),
                "Elapsed ticks must all be finite for ({lo}, {hi}): {el_ticks:?}"
            );
            for w in el_ticks.windows(2) {
                assert!(
                    w[1] > w[0],
                    "Elapsed ticks must be strictly increasing: {el_ticks:?}"
                );
            }
        }
    }

    #[test]
    fn elapsed_formatting_advances_unit_before_rounded_threshold_and_avoids_minus_zero() {
        assert_eq!(format_elapsed_engineering(119.94), "119.9 s");
        assert_eq!(format_elapsed_engineering(119.95), "2.00 min");
        assert_eq!(format_elapsed_engineering(-0.0), "0.0 s");
        assert_eq!(format_elapsed_engineering(-0.01), "0.0 s");
        assert_eq!(format_elapsed_tick(-0.001, 10.0), "0.0 s");
        assert_eq!(format_elapsed_tick(-0.001, 1.0), "0.00 s");
        assert_eq!(format_elapsed_tick(-0.1, 100.0), "0 s");
    }
}
