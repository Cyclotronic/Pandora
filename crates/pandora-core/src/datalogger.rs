//! Multi-Meter HP/Agilent/Keysight 3458A Parallel Datalogger Data Model,
//! GUM Statistical & Distribution Engine, Vector PDF Report Generator (`printpdf`),
//! and Sandia PSL Suncal (`.yaml` + optional host `suncalf`) Exporter.

use crate::gum_mc::{run_host_suncal_on_yaml, SuncalHostArtifacts};
use chrono::{DateTime, Utc};
use pandora_instruments::hp3458a::{
    HP3458A_ACI_RANGES_A, HP3458A_ACV_RANGES_V, HP3458A_DCI_RANGES_A, HP3458A_DCV_RANGES_V,
    HP3458A_OHM_RANGES,
};
use pandora_instruments::thp_sensor::ThpSensorConfig;
use pandora_transport::EndpointConfig;
use printpdf::path::{PaintMode, WindingOrder};
use printpdf::*;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

const DEJAVU_SANS_MONO_TTF: &[u8] = include_bytes!("../assets/DejaVuSansMono.ttf");

/// Measurement function selectable per meter in the 3458A Datalogger pane.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum DatalogFunction {
    #[default]
    DcVolts,
    AcVolts,
    Ohms2W,
    Ohms4W,
    DcCurrent,
    AcCurrent,
    Frequency,
}

impl DatalogFunction {
    pub const ALL: &'static [Self] = &[
        Self::DcVolts,
        Self::AcVolts,
        Self::Ohms2W,
        Self::Ohms4W,
        Self::DcCurrent,
        Self::AcCurrent,
        Self::Frequency,
    ];

    pub const fn hpl_cmd(self) -> &'static str {
        match self {
            Self::DcVolts => "DCV",
            Self::AcVolts => "ACV",
            Self::Ohms2W => "OHM",
            Self::Ohms4W => "OHMF",
            Self::DcCurrent => "DCI",
            Self::AcCurrent => "ACI",
            Self::Frequency => "FREQ",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::DcVolts => "DC Volts (DCV)",
            Self::AcVolts => "AC Volts (ACV)",
            Self::Ohms2W => "2W Resistance (OHM)",
            Self::Ohms4W => "4W Resistance (OHMF)",
            Self::DcCurrent => "DC Current (DCI)",
            Self::AcCurrent => "AC Current (ACI)",
            Self::Frequency => "Frequency (FREQ)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::DcVolts => "DCV",
            Self::AcVolts => "ACV",
            Self::Ohms2W => "OHM 2W",
            Self::Ohms4W => "OHM 4W",
            Self::DcCurrent => "DCI",
            Self::AcCurrent => "ACI",
            Self::Frequency => "FREQ",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::DcVolts | Self::AcVolts => "V",
            Self::Ohms2W | Self::Ohms4W => "Ω",
            Self::DcCurrent | Self::AcCurrent => "A",
            Self::Frequency => "Hz",
        }
    }

    pub const fn ascii_unit(self) -> &'static str {
        match self {
            Self::DcVolts | Self::AcVolts => "V",
            Self::Ohms2W | Self::Ohms4W => "Ohm",
            Self::DcCurrent | Self::AcCurrent => "A",
            Self::Frequency => "Hz",
        }
    }

    /// Human-readable fixed full-scale ranges supported by HP 3458A for this function.
    pub const fn available_ranges(self) -> &'static [(f64, &'static str)] {
        match self {
            Self::DcVolts => HP3458A_DCV_RANGES_V,
            Self::AcVolts => HP3458A_ACV_RANGES_V,
            Self::Ohms2W | Self::Ohms4W => HP3458A_OHM_RANGES,
            Self::DcCurrent => HP3458A_DCI_RANGES_A,
            Self::AcCurrent => HP3458A_ACI_RANGES_A,
            Self::Frequency => &[],
        }
    }

    pub fn format_range(self, range: Option<f64>) -> String {
        match range {
            None => "AUTO".to_string(),
            Some(r) => {
                for &(fs, lbl) in self.available_ranges() {
                    if (r - fs).abs() <= fs * 0.05 {
                        return lbl.to_string();
                    }
                }
                format!("{r} {}", self.unit())
            }
        }
    }
}

/// HP 3458A DCV input impedance mode (`FIXEDZ ON` = 10 MΩ, `FIXEDZ OFF` = HiZ > 10 GΩ on <= 10 V).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum DatalogInputImpedance {
    Fixed10M,
    #[default]
    HiZ,
}

impl DatalogInputImpedance {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fixed10M => "10 MΩ (FIXEDZ ON)",
            Self::HiZ => "HiZ (FIXEDZ OFF)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Fixed10M => "10M",
            Self::HiZ => "HiZ",
        }
    }

    pub const fn is_fixed_10m(self) -> bool {
        matches!(self, Self::Fixed10M)
    }
}

/// HP 3458A ACV sampling mode (`SETACV SYNC`, `SETACV RNDM`, `SETACV ANA`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum DatalogAcvMode {
    #[default]
    Sync,
    Random,
    Analog,
}

impl DatalogAcvMode {
    pub const ALL: &'static [Self] = &[Self::Sync, Self::Random, Self::Analog];

    pub const fn hpl_arg(self) -> &'static str {
        match self {
            Self::Sync => "SYNC",
            Self::Random => "RNDM",
            Self::Analog => "ANA",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sync => "SYNC (Synchronous)",
            Self::Random => "Random (RNDM)",
            Self::Analog => "Analog (ANA)",
        }
    }
}

/// Unique per-meter configuration parameters for the HP 3458A Datalogger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatalogMeterConfig {
    pub slot_id: String,
    pub label: String,
    pub endpoint: EndpointConfig,
    pub enabled: bool,
    pub function: DatalogFunction,
    /// `None` = `AUTO`, `Some(fs)` = fixed full-scale range in SI units.
    pub range: Option<f64>,
    pub nplc: f64,
    pub ocomp: bool,
    pub delay_on: bool,
    pub delay_secs: f64,
    pub input_impedance: DatalogInputImpedance,
    pub acv_mode: DatalogAcvMode,
    /// Aperture in seconds (`0.0` = use NPLC; `> 0.0` = send `APER <secs>`).
    pub aperture_secs: f64,
    pub acband_low_hz: f64,
    pub acband_high_hz: f64,
}

impl DatalogMeterConfig {
    pub fn default_for_slot(
        slot_id: impl Into<String>,
        label: impl Into<String>,
        endpoint: EndpointConfig,
        enabled: bool,
    ) -> Self {
        Self {
            slot_id: slot_id.into(),
            label: label.into(),
            endpoint,
            enabled,
            function: DatalogFunction::DcVolts,
            range: Some(10.0),
            nplc: 10.0,
            ocomp: false,
            delay_on: false,
            delay_secs: 0.2,
            input_impedance: DatalogInputImpedance::HiZ,
            acv_mode: DatalogAcvMode::Sync,
            aperture_secs: 0.0,
            acband_low_hz: 20.0,
            acband_high_hz: 2_000_000.0,
        }
    }

    pub fn summary_line(&self) -> String {
        let timing = if self.aperture_secs > 0.0 {
            format!("APER {:.4}s", self.aperture_secs)
        } else {
            format!("NPLC {:.2}", self.nplc)
        };
        let ac_part = if matches!(
            self.function,
            DatalogFunction::AcVolts | DatalogFunction::AcCurrent
        ) {
            format!(
                " | {} ACBAND {:.0}-{:.0} Hz",
                self.acv_mode.hpl_arg(),
                self.acband_low_hz,
                self.acband_high_hz
            )
        } else {
            String::new()
        };
        format!(
            "{} {} | {} | Z={} | OCOMP={} | DELAY={}{}",
            self.function.short_label(),
            self.function.format_range(self.range),
            timing,
            self.input_impedance.short_label(),
            if self.ocomp { "ON" } else { "OFF" },
            if self.delay_on {
                format!("{:.2}s", self.delay_secs)
            } else {
                "OFF".to_string()
            },
            ac_part
        )
    }
}

/// Complete Datalogger session configuration passed to the background worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatalogSessionConfig {
    pub sample_interval_secs: f64,
    pub io_timeout_secs: u32,
    pub thp_sensor: ThpSensorConfig,
    pub meters: Vec<DatalogMeterConfig>,
}

/// Single timed sample captured from one HP 3458A meter in the Datalogger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatalogSample {
    pub timestamp_utc: DateTime<Utc>,
    pub elapsed_secs: f64,
    pub slot_id: String,
    pub value: f64,
    pub unit: String,
    pub function_label: String,
    pub env_temp_c: Option<f64>,
    pub env_rh_pct: Option<f64>,
    pub env_pressure_hpa: Option<f64>,
    pub resumed_after_acal: bool,
    /// Seconds since the previous good sample of this slot, set only on the first good sample
    /// after one or more failed reads. `None` when no read failed in between.
    #[serde(default)]
    pub gap_before_s: Option<f64>,
    /// Number of failed reads between the previous good sample and this one (set with
    /// `gap_before_s`).
    #[serde(default)]
    pub failed_reads_before: Option<u32>,
}

/// Tracks failed reads per slot so the first good sample after them can be marked as following
/// a gap. No placeholder samples are ever created.
#[derive(Debug, Default, Clone)]
pub struct DatalogGapTracker {
    last_good: std::collections::BTreeMap<String, DateTime<Utc>>,
    failed: std::collections::BTreeMap<String, u32>,
}

impl DatalogGapTracker {
    /// Forgets all history (a new or restarted session does not carry failures over).
    pub fn reset(&mut self) {
        self.last_good.clear();
        self.failed.clear();
    }

    /// Notes one failed read for `slot_id`.
    pub fn record_failure(&mut self, slot_id: &str) {
        *self.failed.entry(slot_id.to_string()).or_insert(0) += 1;
    }

    /// Notes a good sample at `at` and returns `(gap_before_s, failed_reads_before)` for it:
    /// both `Some` only when reads failed since the previous good sample of this slot.
    pub fn record_success(
        &mut self,
        slot_id: &str,
        at: DateTime<Utc>,
    ) -> (Option<f64>, Option<u32>) {
        let failed = self.failed.remove(slot_id).unwrap_or(0);
        let prev = self.last_good.insert(slot_id.to_string(), at);
        match prev {
            Some(p) if failed > 0 => (
                Some(((at - p).num_milliseconds() as f64 / 1000.0).max(0.0)),
                Some(failed),
            ),
            _ => (None, None),
        }
    }
}

/// Splits a sample series into index ranges that are drawn as separate line segments: a new
/// segment starts at every sample whose `gap_before_s` is set. An empty series gives no segments.
pub fn datalog_line_segments(samples: &[DatalogSample]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, s) in samples.iter().enumerate() {
        if i > start && s.gap_before_s.is_some() {
            out.push(start..i);
            start = i;
        }
    }
    if !samples.is_empty() {
        out.push(start..samples.len());
    }
    out
}

/// GUM statistical & distribution summary for one Datalogger meter series.
#[derive(Debug, Clone)]
pub struct DatalogMeterStats {
    pub count: usize,
    pub mean: f64,
    pub std_dev: f64,
    pub std_uncert_type_a: f64,
    pub expanded_u_k2: f64,
    pub expanded_u_95: f64,
    pub coverage_k_95: f64,
    pub min: f64,
    pub max: f64,
    pub pk_pk: f64,
    pub spread_ppm: Option<f64>,
    pub interval_68: (f64, f64),
    pub interval_95: (f64, f64),
    pub interval_99: (f64, f64),
    pub bin_centers: Vec<f64>,
    pub bin_width: f64,
    pub bin_densities: Vec<f64>,
    pub gum_curve_points: Vec<[f64; 2]>,
    pub env_temp_mean: Option<f64>,
    pub env_rh_mean: Option<f64>,
    pub env_pressure_mean: Option<f64>,
}

fn student_t_95_factor(dof: usize) -> f64 {
    match dof {
        0 => 2.0,
        1 => 12.706,
        2 => 4.303,
        3 => 3.182,
        4 => 2.776,
        5 => 2.571,
        6 => 2.447,
        7 => 2.365,
        8 => 2.306,
        9 => 2.262,
        10 => 2.228,
        11..=15 => 2.131,
        16..=25 => 2.060,
        26..=50 => 2.009,
        51..=120 => 1.980,
        _ => 1.960,
    }
}

/// Computes GUM Type A uncertainty, Student-`t` coverage intervals, histogram bins,
/// and Gaussian/GUM PDF curve for a Datalogger sample series.
pub fn compute_datalog_stats(samples: &[DatalogSample]) -> DatalogMeterStats {
    let vals: Vec<f64> = samples
        .iter()
        .map(|s| s.value)
        .filter(|v| v.is_finite())
        .collect();
    let count = vals.len();
    if count == 0 {
        return DatalogMeterStats {
            count: 0,
            mean: 0.0,
            std_dev: 0.0,
            std_uncert_type_a: 0.0,
            expanded_u_k2: 0.0,
            expanded_u_95: 0.0,
            coverage_k_95: 2.0,
            min: 0.0,
            max: 0.0,
            pk_pk: 0.0,
            spread_ppm: None,
            interval_68: (0.0, 0.0),
            interval_95: (0.0, 0.0),
            interval_99: (0.0, 0.0),
            bin_centers: Vec::new(),
            bin_width: 0.0,
            bin_densities: Vec::new(),
            gum_curve_points: Vec::new(),
            env_temp_mean: None,
            env_rh_mean: None,
            env_pressure_mean: None,
        };
    }

    let nf = count as f64;
    let mean = vals.iter().sum::<f64>() / nf;
    let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let pk_pk = (max - min).max(0.0);
    let std_dev = if count >= 2 {
        let var = vals.iter().map(|&x| (x - mean).powi(2)).sum::<f64>() / (nf - 1.0);
        var.max(0.0).sqrt()
    } else {
        0.0
    };
    let std_uncert_type_a = if count >= 2 { std_dev / nf.sqrt() } else { 0.0 };
    let k95 = student_t_95_factor(count.saturating_sub(1));
    let expanded_u_k2 = 2.0 * std_uncert_type_a;
    let expanded_u_95 = k95 * std_uncert_type_a;
    let spread_ppm = (mean.abs() > 1e-12).then_some((std_dev / mean.abs()) * 1e6);

    let sigma_plot = std_dev.max(pk_pk / 6.0).max(mean.abs() * 1e-9).max(1e-12);
    let interval_68 = (mean - sigma_plot, mean + sigma_plot);
    let interval_95 = (mean - 1.96 * sigma_plot, mean + 1.96 * sigma_plot);
    let interval_99 = (mean - 2.576 * sigma_plot, mean + 2.576 * sigma_plot);

    let mut bin_centers = Vec::new();
    let mut bin_densities = Vec::new();
    let mut gum_curve_points = Vec::new();
    let mut bin_width = 0.0;

    if count >= 2 {
        let lo = (min.min(mean - 3.5 * sigma_plot)).min(mean - 1e-12);
        let hi = (max.max(mean + 3.5 * sigma_plot)).max(mean + 1e-12);
        let span = (hi - lo).max(1e-12);
        let n_bins = ((count as f64).sqrt().round() as usize).clamp(6, 28);
        bin_width = span / (n_bins as f64);
        let mut counts = vec![0usize; n_bins];
        for &v in &vals {
            let idx =
                (((v - lo) / bin_width).floor() as isize).clamp(0, (n_bins - 1) as isize) as usize;
            counts[idx] += 1;
        }
        for (i, &c) in counts.iter().enumerate() {
            bin_centers.push(lo + (i as f64 + 0.5) * bin_width);
            bin_densities.push((c as f64) / (nf * bin_width));
        }

        let norm = 1.0 / (sigma_plot * (2.0 * std::f64::consts::PI).sqrt());
        for i in 0..=80 {
            let x = lo + span * (i as f64 / 80.0);
            let z = (x - mean) / sigma_plot;
            let y = norm * (-0.5 * z * z).exp();
            gum_curve_points.push([x, y]);
        }
    }

    let mean_opt = |iter: Vec<f64>| -> Option<f64> {
        (!iter.is_empty()).then(|| iter.iter().sum::<f64>() / iter.len() as f64)
    };
    let env_temp_mean = mean_opt(samples.iter().filter_map(|s| s.env_temp_c).collect());
    let env_rh_mean = mean_opt(samples.iter().filter_map(|s| s.env_rh_pct).collect());
    let env_pressure_mean = mean_opt(samples.iter().filter_map(|s| s.env_pressure_hpa).collect());

    DatalogMeterStats {
        count,
        mean,
        std_dev,
        std_uncert_type_a,
        expanded_u_k2,
        expanded_u_95,
        coverage_k_95: k95,
        min,
        max,
        pk_pk,
        spread_ppm,
        interval_68,
        interval_95,
        interval_99,
        bin_centers,
        bin_width,
        bin_densities,
        gum_curve_points,
        env_temp_mean,
        env_rh_mean,
        env_pressure_mean,
    }
}

/// Result of exporting Datalogger PDF reports (individual per meter + combined summary).
#[derive(Debug, Clone)]
pub struct DatalogPdfExportBundle {
    pub individual_pdfs: Vec<(String, PathBuf)>,
    pub combined_pdf: PathBuf,
}

/// Result of exporting Datalogger Suncal reports (individual per meter + combined summary).
#[derive(Debug, Clone)]
pub struct DatalogSuncalExportBundle {
    pub individual_yamls: Vec<(String, PathBuf)>,
    pub combined_yaml: PathBuf,
    pub host_reports: Vec<(String, SuncalHostArtifacts)>,
}

fn sanitize_filename_part(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "meter".to_string()
    } else {
        out
    }
}

fn fmt_signed_sci(val: f64) -> String {
    let raw = format!("{val:.9e}");
    if let Some((mant, exp)) = raw.split_once('e') {
        if let Ok(e) = exp.parse::<i32>() {
            return format!("{mant}e{e:+03}");
        }
    }
    raw
}

fn draw_pdf_rect(
    layer: &PdfLayerReference,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    fill_rgb: Option<(f32, f32, f32)>,
    stroke_rgb: Option<(f32, f32, f32)>,
) {
    let pts = vec![
        (Point::new(Mm(x_mm), Mm(y_mm)), false),
        (Point::new(Mm(x_mm + w_mm), Mm(y_mm)), false),
        (Point::new(Mm(x_mm + w_mm), Mm(y_mm + h_mm)), false),
        (Point::new(Mm(x_mm), Mm(y_mm + h_mm)), false),
    ];
    let mode = match (fill_rgb, stroke_rgb) {
        (Some(_), Some(_)) => PaintMode::FillStroke,
        (Some(_), None) => PaintMode::Fill,
        (None, Some(_)) => PaintMode::Stroke,
        (None, None) => return,
    };
    if let Some((r, g, b)) = fill_rgb {
        layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
    }
    if let Some((r, g, b)) = stroke_rgb {
        layer.set_outline_color(Color::Rgb(Rgb::new(r, g, b, None)));
        layer.set_outline_thickness(0.5);
    }
    layer.add_polygon(Polygon {
        rings: vec![pts],
        mode,
        winding_order: WindingOrder::NonZero,
    });
}

fn draw_pdf_polyline(
    layer: &PdfLayerReference,
    pts_mm: &[(f32, f32)],
    rgb: (f32, f32, f32),
    thickness: f32,
) {
    if pts_mm.len() < 2 {
        return;
    }
    layer.set_outline_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
    layer.set_outline_thickness(thickness);
    let points = pts_mm
        .iter()
        .map(|&(x, y)| (Point::new(Mm(x), Mm(y)), false))
        .collect();
    layer.add_line(Line {
        points,
        is_closed: false,
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_timeseries_chart(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    title: &str,
    samples: &[DatalogSample],
    stats: &DatalogMeterStats,
    unit: &str,
) {
    draw_pdf_rect(
        layer,
        x_mm,
        y_mm,
        w_mm,
        h_mm,
        Some((0.985, 0.99, 0.995)),
        Some((0.75, 0.78, 0.82)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.12, 0.16, 0.22, None)));
    layer.use_text(title, 8.0, Mm(x_mm + 2.5), Mm(y_mm + h_mm - 4.2), font);

    if samples.is_empty() {
        layer.use_text(
            "No samples recorded",
            7.5,
            Mm(x_mm + 10.0),
            Mm(y_mm + h_mm * 0.5),
            font,
        );
        return;
    }

    let plot_x = x_mm + 22.0;
    let plot_y = y_mm + 7.5;
    let plot_w = (w_mm - 26.0).max(10.0);
    let plot_h = (h_mm - 14.5).max(10.0);

    let t_min = samples.first().map(|s| s.elapsed_secs).unwrap_or(0.0);
    let t_max = samples
        .last()
        .map(|s| s.elapsed_secs)
        .unwrap_or(1.0)
        .max(t_min + 1e-6);
    let y_pad = (stats.pk_pk * 0.18).max(stats.std_dev * 1.5).max(1e-12);
    let y_lo = stats.min - y_pad;
    let y_hi = stats.max + y_pad;
    let y_span = (y_hi - y_lo).max(1e-12);

    // Subtle horizontal grid + Y ticks
    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let gy = plot_y + frac * plot_h;
        draw_pdf_polyline(
            layer,
            &[(plot_x, gy), (plot_x + plot_w, gy)],
            (0.87, 0.89, 0.92),
            0.3,
        );
        let yv = y_lo + (frac as f64) * y_span;
        layer.set_fill_color(Color::Rgb(Rgb::new(0.28, 0.32, 0.38, None)));
        layer.use_text(format!("{yv:.6}"), 6.0, Mm(x_mm + 1.2), Mm(gy - 1.2), font);
    }

    // +/- 1 sigma shaded band
    if stats.std_dev > 0.0 {
        let b_lo = (((stats.mean - stats.std_dev) - y_lo) / y_span).clamp(0.0, 1.0) as f32;
        let b_hi = (((stats.mean + stats.std_dev) - y_lo) / y_span).clamp(0.0, 1.0) as f32;
        if b_hi > b_lo {
            draw_pdf_rect(
                layer,
                plot_x,
                plot_y + b_lo * plot_h,
                plot_w,
                (b_hi - b_lo) * plot_h,
                Some((0.86, 0.93, 0.99)),
                None,
            );
        }
    }

    // Mean line
    let mean_y = plot_y + (((stats.mean - y_lo) / y_span).clamp(0.0, 1.0) as f32) * plot_h;
    draw_pdf_polyline(
        layer,
        &[(plot_x, mean_y), (plot_x + plot_w, mean_y)],
        (0.16, 0.60, 0.36),
        0.65,
    );

    // Data trace (decimated to <= 300 vertices for crisp PDF size)
    let stride = (samples.len() / 300).max(1);
    let pts: Vec<(f32, f32)> = samples
        .iter()
        .step_by(stride)
        .map(|s| {
            let fx = ((s.elapsed_secs - t_min) / (t_max - t_min)).clamp(0.0, 1.0) as f32;
            let fy = ((s.value - y_lo) / y_span).clamp(0.0, 1.0) as f32;
            (plot_x + fx * plot_w, plot_y + fy * plot_h)
        })
        .collect();
    draw_pdf_polyline(layer, &pts, (0.08, 0.38, 0.78), 0.95);

    layer.set_fill_color(Color::Rgb(Rgb::new(0.28, 0.32, 0.38, None)));
    layer.use_text(
        format!(
            "t: {:.1}s .. {:.1}s   |   Mean: {:.7} {}   |   s: {:.3e} {}",
            t_min, t_max, stats.mean, unit, stats.std_dev, unit
        ),
        6.2,
        Mm(plot_x),
        Mm(y_mm + 2.2),
        font,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_pdf_gum_chart(
    layer: &PdfLayerReference,
    font: &IndirectFontRef,
    x_mm: f32,
    y_mm: f32,
    w_mm: f32,
    h_mm: f32,
    title: &str,
    stats: &DatalogMeterStats,
    unit: &str,
) {
    draw_pdf_rect(
        layer,
        x_mm,
        y_mm,
        w_mm,
        h_mm,
        Some((0.985, 0.99, 0.995)),
        Some((0.75, 0.78, 0.82)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.12, 0.16, 0.22, None)));
    layer.use_text(title, 8.0, Mm(x_mm + 2.5), Mm(y_mm + h_mm - 4.2), font);

    if stats.count < 2 || stats.bin_centers.is_empty() {
        layer.use_text(
            "Need >= 2 samples for GUM distribution histogram",
            7.2,
            Mm(x_mm + 6.0),
            Mm(y_mm + h_mm * 0.5),
            font,
        );
        return;
    }

    let plot_x = x_mm + 8.0;
    let plot_y = y_mm + 7.5;
    let plot_w = (w_mm - 12.0).max(10.0);
    let plot_h = (h_mm - 14.5).max(10.0);

    let x_lo = stats.bin_centers.first().copied().unwrap_or(0.0) - stats.bin_width * 0.5;
    let x_hi = stats.bin_centers.last().copied().unwrap_or(1.0) + stats.bin_width * 0.5;
    let x_span = (x_hi - x_lo).max(1e-12);
    let max_d = stats
        .bin_densities
        .iter()
        .copied()
        .chain(stats.gum_curve_points.iter().map(|p| p[1]))
        .fold(1e-12_f64, f64::max);

    // Histogram bars
    for (&cx, &d) in stats.bin_centers.iter().zip(stats.bin_densities.iter()) {
        let bx0 = plot_x
            + (((cx - stats.bin_width * 0.45 - x_lo) / x_span).clamp(0.0, 1.0) as f32) * plot_w;
        let bx1 = plot_x
            + (((cx + stats.bin_width * 0.45 - x_lo) / x_span).clamp(0.0, 1.0) as f32) * plot_w;
        let bh = ((d / max_d).clamp(0.0, 1.0) as f32) * plot_h;
        if bx1 > bx0 && bh > 0.1 {
            draw_pdf_rect(
                layer,
                bx0,
                plot_y,
                bx1 - bx0,
                bh,
                Some((0.72, 0.84, 0.96)),
                Some((0.40, 0.60, 0.84)),
            );
        }
    }

    // GUM PDF curve
    let curve_pts: Vec<(f32, f32)> = stats
        .gum_curve_points
        .iter()
        .map(|&[xv, yv]| {
            let fx = ((xv - x_lo) / x_span).clamp(0.0, 1.0) as f32;
            let fy = (yv / max_d).clamp(0.0, 1.0) as f32;
            (plot_x + fx * plot_w, plot_y + fy * plot_h)
        })
        .collect();
    draw_pdf_polyline(layer, &curve_pts, (0.82, 0.18, 0.22), 1.0);

    layer.set_fill_color(Color::Rgb(Rgb::new(0.28, 0.32, 0.38, None)));
    layer.use_text(
        format!(
            "u_A: {:.3e} {}  |  U(k=2): {:.3e} {}  |  U_95(k={:.2}): {:.3e} {}",
            stats.std_uncert_type_a,
            unit,
            stats.expanded_u_k2,
            unit,
            stats.coverage_k_95,
            stats.expanded_u_95,
            unit
        ),
        6.0,
        Mm(plot_x),
        Mm(y_mm + 2.2),
        font,
    );
}

fn write_single_meter_pdf(
    path: &Path,
    cfg: &DatalogMeterConfig,
    samples: &[DatalogSample],
) -> Result<(), String> {
    let stats = compute_datalog_stats(samples);
    let unit = cfg.function.ascii_unit();
    let (doc, page1, layer1) = PdfDocument::new(
        format!("Pandora-3458A Datalogger Report - {}", cfg.label),
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| format!("PDF font error: {e}"))?;
    let layer = doc.get_page(page1).get_layer(layer1);

    // Header banner
    draw_pdf_rect(
        &layer,
        10.0,
        192.0,
        277.0,
        11.0,
        Some((0.10, 0.18, 0.30)),
        None,
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
    layer.use_text(
        format!(
            "PANDORA-3458A DATALOGGER REPORT — {} ({})",
            cfg.label,
            cfg.function.label()
        ),
        10.0,
        Mm(13.0),
        Mm(196.2),
        &font,
    );

    layer.set_fill_color(Color::Rgb(Rgb::new(0.12, 0.16, 0.22, None)));
    let ts_now = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    layer.use_text(
        format!(
            "Generated: {ts_now}   |   Endpoint: {}   |   Samples: {}",
            cfg.endpoint.bus_summary(),
            stats.count
        ),
        7.5,
        Mm(12.0),
        Mm(186.5),
        &font,
    );
    layer.use_text(
        format!("Meter Config: {}", cfg.summary_line()),
        7.5,
        Mm(12.0),
        Mm(181.5),
        &font,
    );

    // Statistical & GUM Summary Box
    draw_pdf_rect(
        &layer,
        10.0,
        151.0,
        277.0,
        27.0,
        Some((0.97, 0.98, 0.99)),
        Some((0.75, 0.78, 0.82)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.16, 0.24, None)));
    layer.use_text(
        format!(
            "Mean      : {:.9} {}     |   Min     : {:.9} {}     |   Max : {:.9} {}",
            stats.mean, unit, stats.min, unit, stats.max, unit
        ),
        7.4,
        Mm(13.0),
        Mm(172.0),
        &font,
    );
    layer.use_text(
        format!(
            "Std Dev s : {:.4e} {}       |   Pk-Pk   : {:.4e} {}       |   Spread: {}",
            stats.std_dev,
            unit,
            stats.pk_pk,
            unit,
            stats
                .spread_ppm
                .map(|p| format!("{p:.3} ppm"))
                .unwrap_or_else(|| "N/A".to_string())
        ),
        7.4,
        Mm(13.0),
        Mm(165.5),
        &font,
    );
    layer.use_text(
        format!(
            "GUM u_A   : {:.4e} {}       |   U(k=2)  : {:.4e} {}       |   U_95(k={:.2}): {:.4e} {}",
            stats.std_uncert_type_a,
            unit,
            stats.expanded_u_k2,
            unit,
            stats.coverage_k_95,
            stats.expanded_u_95,
            unit
        ),
        7.4,
        Mm(13.0),
        Mm(159.0),
        &font,
    );
    let env_line = match (
        stats.env_temp_mean,
        stats.env_rh_mean,
        stats.env_pressure_mean,
    ) {
        (Some(t), Some(rh), Some(p)) => {
            format!("Lab Environment (mean): T = {t:.2} C  |  RH = {rh:.1} %  |  P = {p:.1} hPa")
        }
        (Some(t), Some(rh), None) => {
            format!("Lab Environment (mean): T = {t:.2} C  |  RH = {rh:.1} %")
        }
        _ => "Lab Environment: THP sensor not active during capture".to_string(),
    };
    layer.use_text(env_line, 7.2, Mm(13.0), Mm(153.2), &font);

    // Charts side-by-side: Time Series (left 165 mm) + GUM Distribution (right 108 mm)
    draw_pdf_timeseries_chart(
        &layer,
        &font,
        10.0,
        20.0,
        165.0,
        126.0,
        &format!(
            "Time Series — {} ({})",
            cfg.label,
            cfg.function.short_label()
        ),
        samples,
        &stats,
        unit,
    );
    draw_pdf_gum_chart(
        &layer,
        &font,
        179.0,
        20.0,
        108.0,
        126.0,
        "GUM Type A Distribution & PDF",
        &stats,
        unit,
    );

    layer.set_fill_color(Color::Rgb(Rgb::new(0.45, 0.50, 0.56, None)));
    layer.use_text(
        "Pandora-3458A Parallel Datalogger — Vector Metrology Report",
        6.5,
        Mm(10.0),
        Mm(10.0),
        &font,
    );

    let file = File::create(path).map_err(|e| format!("Create PDF {}: {e}", path.display()))?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| format!("Save PDF {}: {e}", path.display()))?;
    Ok(())
}

fn write_combined_summary_pdf(
    path: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
) -> Result<(), String> {
    let (doc, page1, layer1) = PdfDocument::new(
        "Pandora-3458A Datalogger Combined Summary Report",
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| format!("PDF font error: {e}"))?;
    let layer = doc.get_page(page1).get_layer(layer1);

    draw_pdf_rect(
        &layer,
        10.0,
        192.0,
        277.0,
        11.0,
        Some((0.10, 0.18, 0.30)),
        None,
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
    layer.use_text(
        format!(
            "PANDORA-3458A DATALOGGER COMBINED SUMMARY ({} ACTIVE METERS)",
            meters.len()
        ),
        10.0,
        Mm(13.0),
        Mm(196.2),
        &font,
    );

    let ts_now = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    layer.set_fill_color(Color::Rgb(Rgb::new(0.12, 0.16, 0.22, None)));
    layer.use_text(
        format!("Generated: {ts_now}"),
        7.5,
        Mm(12.0),
        Mm(186.5),
        &font,
    );

    // Summary Table
    let mut row_y = 179.0_f32;
    draw_pdf_rect(
        &layer,
        10.0,
        row_y - 2.0,
        277.0,
        6.5,
        Some((0.90, 0.93, 0.97)),
        Some((0.75, 0.78, 0.82)),
    );
    layer.use_text(
        "Meter              Func/Range       N      Mean                 Std Dev s       U(k=2)          Spread",
        7.0,
        Mm(12.0),
        Mm(row_y),
        &font,
    );
    row_y -= 6.8;

    for (cfg, samples) in meters.iter().take(6) {
        let st = compute_datalog_stats(samples);
        let unit = cfg.function.ascii_unit();
        let line = format!(
            "{:<18} {:<16} {:<6} {:<20} {:<15} {:<15} {}",
            cfg.label.chars().take(18).collect::<String>(),
            format!(
                "{} {}",
                cfg.function.short_label(),
                cfg.function.format_range(cfg.range)
            )
            .chars()
            .take(16)
            .collect::<String>(),
            st.count,
            format!("{:.7} {}", st.mean, unit),
            format!("{:.3e}", st.std_dev),
            format!("{:.3e}", st.expanded_u_k2),
            st.spread_ppm
                .map(|p| format!("{p:.2} ppm"))
                .unwrap_or_else(|| "N/A".to_string())
        );
        layer.use_text(line, 6.7, Mm(12.0), Mm(row_y), &font);
        row_y -= 5.8;
    }

    // Stacked vector time-series plots for up to 4 active meters on page 1
    let plot_top = (row_y - 4.0).min(132.0);
    let visible = meters.len().clamp(1, 4);
    let gap = 3.5_f32;
    let avail_h = (plot_top - 16.0).max(40.0);
    let each_h = ((avail_h - gap * ((visible - 1) as f32)) / (visible as f32)).max(24.0);
    for (idx, (cfg, samples)) in meters.iter().take(visible).enumerate() {
        let st = compute_datalog_stats(samples);
        let y_bot = plot_top - ((idx + 1) as f32) * each_h - (idx as f32) * gap;
        draw_pdf_timeseries_chart(
            &layer,
            &font,
            10.0,
            y_bot,
            277.0,
            each_h,
            &format!("{} — {}", cfg.label, cfg.summary_line()),
            samples,
            &st,
            cfg.function.ascii_unit(),
        );
    }

    layer.set_fill_color(Color::Rgb(Rgb::new(0.45, 0.50, 0.56, None)));
    layer.use_text(
        "Pandora-3458A Parallel Datalogger — Combined Multi-Meter Summary Report",
        6.5,
        Mm(10.0),
        Mm(8.5),
        &font,
    );

    let file = File::create(path).map_err(|e| format!("Create PDF {}: {e}", path.display()))?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer)
        .map_err(|e| format!("Save PDF {}: {e}", path.display()))?;
    Ok(())
}

/// Exports individual per-meter PDF reports AND a combined multi-meter summary PDF.
pub fn export_datalog_pdf_reports(
    dir: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
) -> Result<DatalogPdfExportBundle, String> {
    if meters.is_empty() {
        return Err("No active meters with datalogger data to export.".to_string());
    }
    let resolved = pandora_transport::resolve_app_path(dir);
    std::fs::create_dir_all(&resolved)
        .map_err(|e| format!("Create directory {}: {e}", resolved.display()))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();

    let mut individual_pdfs = Vec::with_capacity(meters.len());
    for (cfg, samples) in meters {
        let fname = format!("datalog_{}_{ts}.pdf", sanitize_filename_part(&cfg.slot_id));
        let path = resolved.join(fname);
        write_single_meter_pdf(&path, cfg, samples)?;
        individual_pdfs.push((cfg.label.clone(), path));
    }

    let combined_pdf = resolved.join(format!("datalog_combined_summary_{ts}.pdf"));
    write_combined_summary_pdf(&combined_pdf, meters)?;

    Ok(DatalogPdfExportBundle {
        individual_pdfs,
        combined_pdf,
    })
}

fn build_single_meter_suncal_yaml(cfg: &DatalogMeterConfig, samples: &[DatalogSample]) -> String {
    let st = compute_datalog_stats(samples);
    let unit = cfg.function.ascii_unit();
    let dof = st.count.saturating_sub(1).max(1);
    let u_a = st.std_uncert_type_a.max(1e-12);
    format!(
        "# Sandia PSL SunCAL Project (Pandora-3458A Datalogger)\n\
         # Meter: {} ({})\n\
         # Config: {}\n\
         # Samples: {} | Mean: {} {} | s: {} {}\n\
         - mode: uncertainty\n\
           name: {}\n\
           samples: 100000\n\
           seed: 3458\n\
           functions:\n\
             - name: y\n\
               expr: x_meas\n\
               units: {}\n\
               desc: \"{} ({})\"\n\
           inputs:\n\
             - name: x_meas\n\
               mean: {}\n\
               units: {}\n\
               desc: \"3458A Datalogger Mean ({} samples)\"\n\
               uncerts:\n\
                 - name: u_type_a\n\
                   desc: \"Type A Repeatability (s / sqrt(N))\"\n\
                   dist: normal\n\
                   std: {}\n\
                   degf: {}\n",
        cfg.label,
        cfg.slot_id,
        cfg.summary_line(),
        st.count,
        fmt_signed_sci(st.mean),
        unit,
        fmt_signed_sci(st.std_dev),
        unit,
        sanitize_filename_part(&cfg.slot_id),
        unit,
        cfg.label.replace('"', "'"),
        cfg.function.short_label(),
        fmt_signed_sci(st.mean),
        unit,
        st.count,
        fmt_signed_sci(u_a),
        dof,
    )
}

fn build_combined_suncal_yaml(meters: &[(DatalogMeterConfig, Vec<DatalogSample>)]) -> String {
    let mut out = String::from(
        "# Sandia PSL SunCAL Combined Multi-Meter Project (Pandora-3458A Datalogger)\n\
         - mode: uncertainty\n\
           name: datalog_combined_summary\n\
           samples: 100000\n\
           seed: 3458\n\
           functions:\n",
    );
    for (idx, (cfg, _)) in meters.iter().enumerate() {
        let var = format!("m{}", idx + 1);
        out.push_str(&format!(
            "    - name: y_{var}\n\
               expr: {var}\n\
               units: {}\n\
               desc: \"{} ({})\"\n",
            cfg.function.ascii_unit(),
            cfg.label.replace('"', "'"),
            cfg.function.short_label(),
        ));
    }
    out.push_str("  inputs:\n");
    for (idx, (cfg, samples)) in meters.iter().enumerate() {
        let st = compute_datalog_stats(samples);
        let var = format!("m{}", idx + 1);
        let dof = st.count.saturating_sub(1).max(1);
        let u_a = st.std_uncert_type_a.max(1e-12);
        out.push_str(&format!(
            "    - name: {var}\n\
               mean: {}\n\
               units: {}\n\
               desc: \"{} ({} samples)\"\n\
               uncerts:\n\
                 - name: u_a_{var}\n\
                   desc: \"Type A Repeatability (s / sqrt(N))\"\n\
                   dist: normal\n\
                   std: {}\n\
                   degf: {}\n",
            fmt_signed_sci(st.mean),
            cfg.function.ascii_unit(),
            cfg.label.replace('"', "'"),
            st.count,
            fmt_signed_sci(u_a),
            dof,
        ));
    }
    out
}

/// Exports individual per-meter Suncal `.yaml` projects AND a combined multi-meter Suncal `.yaml`
/// project, and invokes host `suncalf` (when installed) to generate PDF/HTML Suncal reports.
pub fn export_datalog_suncal_reports(
    dir: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
) -> Result<DatalogSuncalExportBundle, String> {
    if meters.is_empty() {
        return Err("No active meters with datalogger data to export.".to_string());
    }
    let resolved = pandora_transport::resolve_app_path(dir);
    std::fs::create_dir_all(&resolved)
        .map_err(|e| format!("Create directory {}: {e}", resolved.display()))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();

    let mut individual_yamls = Vec::with_capacity(meters.len());
    let mut host_reports = Vec::new();

    for (cfg, samples) in meters {
        let fname = format!(
            "datalog_{}_{ts}_suncal.yaml",
            sanitize_filename_part(&cfg.slot_id)
        );
        let yaml_path = resolved.join(fname);
        let yaml = build_single_meter_suncal_yaml(cfg, samples);
        std::fs::write(&yaml_path, yaml)
            .map_err(|e| format!("Write Suncal YAML {}: {e}", yaml_path.display()))?;
        if let Ok(art) = run_host_suncal_on_yaml(&yaml_path) {
            host_reports.push((cfg.label.clone(), art));
        }
        individual_yamls.push((cfg.label.clone(), yaml_path));
    }

    let combined_yaml = resolved.join(format!("datalog_combined_summary_{ts}_suncal.yaml"));
    std::fs::write(&combined_yaml, build_combined_suncal_yaml(meters)).map_err(|e| {
        format!(
            "Write combined Suncal YAML {}: {e}",
            combined_yaml.display()
        )
    })?;
    if let Ok(art) = run_host_suncal_on_yaml(&combined_yaml) {
        host_reports.push(("Combined Summary".to_string(), art));
    }

    Ok(DatalogSuncalExportBundle {
        individual_yamls,
        combined_yaml,
        host_reports,
    })
}

/// Exports individual per-meter CSV logs + a combined CSV file.
pub fn export_datalog_csv(
    dir: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
) -> Result<Vec<PathBuf>, String> {
    if meters.is_empty() {
        return Err("No active meters with datalogger data to export.".to_string());
    }
    let resolved = pandora_transport::resolve_app_path(dir);
    std::fs::create_dir_all(&resolved)
        .map_err(|e| format!("Create directory {}: {e}", resolved.display()))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();
    let mut written = Vec::new();

    let combined_path = resolved.join(format!("datalog_combined_{ts}.csv"));
    let mut comb = BufWriter::new(
        File::create(&combined_path)
            .map_err(|e| format!("Create CSV {}: {e}", combined_path.display()))?,
    );
    writeln!(
        comb,
        "timestamp_utc,elapsed_secs,slot_id,meter_label,function,value,unit,env_temp_c,env_rh_pct,env_pressure_hpa,resumed_after_acal,gap_before_s"
    )
    .map_err(|e| e.to_string())?;

    for (cfg, samples) in meters {
        let p = resolved.join(format!(
            "datalog_{}_{ts}.csv",
            sanitize_filename_part(&cfg.slot_id)
        ));
        let mut f = BufWriter::new(
            File::create(&p).map_err(|e| format!("Create CSV {}: {e}", p.display()))?,
        );
        writeln!(
            f,
            "timestamp_utc,elapsed_secs,slot_id,function,value,unit,env_temp_c,env_rh_pct,env_pressure_hpa,resumed_after_acal,gap_before_s"
        )
        .map_err(|e| e.to_string())?;
        for s in samples {
            let et = s.env_temp_c.map(|v| format!("{v:.3}")).unwrap_or_default();
            let er = s.env_rh_pct.map(|v| format!("{v:.2}")).unwrap_or_default();
            let ep = s
                .env_pressure_hpa
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default();
            let gap = s
                .gap_before_s
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default();
            writeln!(
                f,
                "{},{:.3},{},{},{:.10},{},{},{},{},{},{}",
                s.timestamp_utc.to_rfc3339(),
                s.elapsed_secs,
                s.slot_id,
                s.function_label,
                s.value,
                cfg.function.ascii_unit(),
                et,
                er,
                ep,
                s.resumed_after_acal,
                gap
            )
            .map_err(|e| e.to_string())?;
            writeln!(
                comb,
                "{},{:.3},{},{},{},{:.10},{},{},{},{},{},{}",
                s.timestamp_utc.to_rfc3339(),
                s.elapsed_secs,
                s.slot_id,
                cfg.label.replace(',', " "),
                s.function_label,
                s.value,
                cfg.function.ascii_unit(),
                et,
                er,
                ep,
                s.resumed_after_acal,
                gap
            )
            .map_err(|e| e.to_string())?;
        }
        written.push(p);
    }
    written.push(combined_path);
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_instruments::hp3458a::{
        validate_3458a_calstr, HP3458A_ACAL_ALL_TIMEOUT_SECS, HP3458A_CAL_10K_TIMEOUT_SECS,
        HP3458A_CAL_10V_TIMEOUT_SECS, HP3458A_CAL_ZERO_TIMEOUT_SECS,
    };

    fn make_sample(slot_id: &str, t: f64, val: f64) -> DatalogSample {
        DatalogSample {
            timestamp_utc: Utc::now(),
            elapsed_secs: t,
            slot_id: slot_id.to_string(),
            value: val,
            unit: "V".to_string(),
            function_label: "DCV".to_string(),
            env_temp_c: Some(23.15),
            env_rh_pct: Some(45.2),
            env_pressure_hpa: Some(1013.2),
            resumed_after_acal: false,
            gap_before_s: None,
            failed_reads_before: None,
        }
    }

    #[test]
    fn adjustment_timeouts_and_calstr_validation_match_manual() {
        assert_eq!(HP3458A_CAL_ZERO_TIMEOUT_SECS, 430);
        assert_eq!(HP3458A_CAL_10V_TIMEOUT_SECS, 180);
        assert_eq!(HP3458A_CAL_10K_TIMEOUT_SECS, 680);
        const { assert!(HP3458A_ACAL_ALL_TIMEOUT_SECS >= 900) };

        let exact_75 = "A".repeat(75);
        assert!(validate_3458a_calstr(&exact_75).is_ok());
        let too_long_76 = "A".repeat(76);
        assert!(validate_3458a_calstr(&too_long_76).is_err());
        assert!(validate_3458a_calstr("   ").is_err());
        assert!(validate_3458a_calstr("BAD'QUOTE").is_err());
        assert!(validate_3458a_calstr("BAD;CMD").is_err());
        assert!(validate_3458a_calstr("2026-12-16 732B/742A CALNUM=42").is_ok());
    }

    #[test]
    fn datalog_stats_pdf_suncal_and_csv_exports_succeed() {
        let ep1 = EndpointConfig::Simulated {
            profile: "hp3458a".to_string(),
            pad: 22,
        };
        let ep2 = EndpointConfig::Simulated {
            profile: "hp3458a".to_string(),
            pad: 23,
        };
        let cfg1 = DatalogMeterConfig::default_for_slot("slot_a", "3458A-A", ep1, true);
        let mut cfg2 = DatalogMeterConfig::default_for_slot("slot_b", "3458A-B", ep2, true);
        cfg2.function = DatalogFunction::Ohms4W;
        cfg2.range = Some(10e3);
        cfg2.ocomp = true;
        cfg2.delay_on = true;

        let s1: Vec<DatalogSample> = (0..12)
            .map(|i| {
                make_sample(
                    "slot_a",
                    i as f64 * 2.0,
                    10.000_000 + (i as f64 - 5.5) * 1e-6,
                )
            })
            .collect();
        let s2: Vec<DatalogSample> = (0..12)
            .map(|i| {
                make_sample(
                    "slot_b",
                    i as f64 * 2.0,
                    10_000.000 + (i as f64 - 5.5) * 2e-3,
                )
            })
            .collect();

        let st1 = compute_datalog_stats(&s1);
        assert_eq!(st1.count, 12);
        assert!((st1.mean - 10.0).abs() < 1e-6);
        assert!(st1.std_dev > 0.0);
        assert!(st1.expanded_u_k2 > 0.0);
        assert!(!st1.bin_centers.is_empty());
        assert!(!st1.gum_curve_points.is_empty());
        assert!((st1.env_temp_mean.unwrap() - 23.15).abs() < 1e-9);

        let tmp = std::env::temp_dir().join(format!(
            "pandora_datalog_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let payload = vec![(cfg1, s1), (cfg2, s2)];

        let pdfs = export_datalog_pdf_reports(&tmp, &payload).expect("PDF export");
        assert_eq!(pdfs.individual_pdfs.len(), 2);
        for (_, p) in &pdfs.individual_pdfs {
            let bytes = std::fs::read(p).expect("read individual PDF");
            assert!(bytes.starts_with(b"%PDF-"));
        }
        let comb_bytes = std::fs::read(&pdfs.combined_pdf).expect("read combined PDF");
        assert!(comb_bytes.starts_with(b"%PDF-"));

        let suncal = export_datalog_suncal_reports(&tmp, &payload).expect("Suncal export");
        assert_eq!(suncal.individual_yamls.len(), 2);
        let comb_yaml = std::fs::read_to_string(&suncal.combined_yaml).expect("read combined yaml");
        assert!(comb_yaml.contains("datalog_combined_summary"));
        assert!(comb_yaml.contains("y_m1"));
        assert!(comb_yaml.contains("y_m2"));

        let csvs = export_datalog_csv(&tmp, &payload).expect("CSV export");
        assert_eq!(csvs.len(), 3);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Runs `ticks` (offset in seconds from a fixed start, read succeeded) through the gap
    /// tracker the way the engine does, and returns the samples of the good reads.
    fn run_ticks(ticks: &[(i64, bool)]) -> Vec<DatalogSample> {
        let start = DateTime::parse_from_rfc3339("2026-03-14T13:00:00+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let mut tracker = DatalogGapTracker::default();
        let mut out = Vec::new();
        for &(off, ok) in ticks {
            if ok {
                let at = start + chrono::Duration::seconds(off);
                let mut s = make_sample("slot_a", off as f64, 10.0 + off as f64 * 1e-6);
                s.timestamp_utc = at;
                let (gap, failed) = tracker.record_success("slot_a", at);
                s.gap_before_s = gap;
                s.failed_reads_before = failed;
                out.push(s);
            } else {
                tracker.record_failure("slot_a");
            }
        }
        out
    }

    #[test]
    fn gap_is_recorded_on_first_good_sample_after_failed_reads() {
        let s = run_ticks(&[(0, true), (10, false), (20, false), (30, true), (40, true)]);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].gap_before_s, None);
        assert_eq!(s[1].gap_before_s, Some(30.0));
        assert_eq!(s[1].failed_reads_before, Some(2));
        assert_eq!(s[2].gap_before_s, None);
        assert_eq!(s[2].failed_reads_before, None);
    }

    #[test]
    fn no_failures_means_no_gap_marks() {
        let s = run_ticks(&[(0, true), (10, true), (20, true)]);
        assert!(s
            .iter()
            .all(|x| x.gap_before_s.is_none() && x.failed_reads_before.is_none()));
    }

    #[test]
    fn failures_before_the_first_good_sample_and_after_a_reset_are_not_gaps() {
        let s = run_ticks(&[(0, false), (10, true)]);
        assert_eq!(s[0].gap_before_s, None);

        let mut t = DatalogGapTracker::default();
        let at = Utc::now();
        t.record_success("slot_a", at);
        t.record_failure("slot_a");
        t.reset();
        assert_eq!(t.record_success("slot_a", at), (None, None));
    }

    #[test]
    fn line_segments_split_at_gaps_only() {
        let none = run_ticks(&[(0, true), (10, true), (20, true)]);
        assert_eq!(datalog_line_segments(&none), vec![0..3]);

        let gaps = run_ticks(&[
            (0, true),
            (10, true),
            (20, false),
            (30, true),
            (40, true),
            (50, false),
            (60, true),
        ]);
        assert_eq!(datalog_line_segments(&gaps), vec![0..2, 2..4, 4..5]);
        assert!(datalog_line_segments(&[]).is_empty());
    }

    #[test]
    fn statistics_do_not_depend_on_gap_marks() {
        let with_gap = run_ticks(&[(0, true), (10, false), (20, true), (30, true)]);
        let mut plain = with_gap.clone();
        for s in &mut plain {
            s.gap_before_s = None;
            s.failed_reads_before = None;
        }
        let a = compute_datalog_stats(&with_gap);
        let b = compute_datalog_stats(&plain);
        assert_eq!(a.count, 3);
        assert_eq!(a.count, b.count);
        assert_eq!(a.mean, b.mean);
        assert_eq!(a.std_dev, b.std_dev);
        assert_eq!(a.expanded_u_k2, b.expanded_u_k2);
    }

    #[test]
    fn csv_export_fills_gap_column_only_on_the_marked_row() {
        let samples = run_ticks(&[(0, true), (10, false), (20, false), (30, true), (40, true)]);
        let cfg = DatalogMeterConfig::default_for_slot(
            "slot_a",
            "3458A-A",
            EndpointConfig::Simulated {
                profile: "hp3458a".to_string(),
                pad: 22,
            },
            true,
        );
        let tmp = std::env::temp_dir().join(format!(
            "pandora_datalog_gap_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let files = export_datalog_csv(&tmp, &[(cfg, samples)]).expect("CSV export");
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            assert!(lines[0].ends_with(",resumed_after_acal,gap_before_s"));
            assert_eq!(lines.len(), 4);
            let last_col = |l: &str| l.rsplit(',').next().unwrap().to_string();
            assert_eq!(last_col(lines[1]), "");
            assert_eq!(last_col(lines[2]), "30.000");
            assert_eq!(last_col(lines[3]), "");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
