//! Live measurement sparkline widget backed by `ratatui::widgets::Sparkline`.
//!
//! Normalizes finite `f64` samples deterministically while safely ignoring `NaN` / `±inf`, and
//! handles empty or constant series without panicking.

use crate::theme::TuiPalette;
use crate::widgets::truncate_chars;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Sparkline};
use ratatui::Frame;
use serde::{Deserialize, Serialize};

/// Summary statistics over finite samples in a [`SparklineSeries`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SparklineSummary {
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub last: f64,
}

/// Named time-series or sweep-series rendered by [`render_sparkline`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SparklineSeries {
    pub title: String,
    pub unit: String,
    pub samples: Vec<f64>,
    pub nominal: Option<f64>,
    pub spec_lower: Option<f64>,
    pub spec_upper: Option<f64>,
}

impl SparklineSeries {
    pub fn new(title: impl Into<String>, unit: impl Into<String>, samples: Vec<f64>) -> Self {
        Self {
            title: title.into(),
            unit: unit.into(),
            samples,
            nominal: None,
            spec_lower: None,
            spec_upper: None,
        }
    }

    pub fn with_bounds(
        mut self,
        nominal: Option<f64>,
        spec_lower: Option<f64>,
        spec_upper: Option<f64>,
    ) -> Self {
        self.nominal = nominal.filter(|v| v.is_finite());
        self.spec_lower = spec_lower.filter(|v| v.is_finite());
        self.spec_upper = spec_upper.filter(|v| v.is_finite());
        self
    }

    /// Computes min, max, and last over finite samples, returning `None` if no finite samples exist.
    pub fn summary(&self) -> Option<SparklineSummary> {
        let mut count = 0usize;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut last = 0.0;
        for &v in &self.samples {
            if v.is_finite() {
                count += 1;
                if v < min {
                    min = v;
                }
                if v > max {
                    max = v;
                }
                last = v;
            }
        }
        if count == 0 {
            None
        } else {
            Some(SparklineSummary {
                count,
                min,
                max,
                last,
            })
        }
    }

    /// Deterministically normalizes finite samples into `[0..=max_scale]` (`u64`) for `ratatui`.
    ///
    /// Non-finite values (`NaN`, `±inf`) are skipped. Constant finite series map to `max_scale / 2`
    /// (clamped to `>= 1` when `max_scale >= 1`) so they draw a steady mid-height line without NaN.
    pub fn normalized_u64(&self, max_scale: u64) -> Vec<u64> {
        let Some(sum) = self.summary() else {
            return Vec::new();
        };
        let scale = max_scale.max(1);
        let span = sum.max - sum.min;
        if !span.is_finite() || span <= 0.0 {
            let mid = (scale / 2).max(1).min(scale);
            return vec![mid; sum.count];
        }
        self.samples
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .map(|v| {
                let ratio = ((v - sum.min) / span).clamp(0.0, 1.0);
                (ratio * scale as f64).round() as u64
            })
            .collect()
    }
}

fn format_compact_val(v: f64) -> String {
    let a = v.abs();
    if a == 0.0 {
        "0".to_string()
    } else if a >= 1000.0 || a < 1e-3 {
        format!("{v:.3e}")
    } else {
        format!("{v:.3}")
    }
}

/// Renders a live measurement sparkline with compact `min / max / last` header text.
pub fn render_sparkline(
    frame: &mut Frame<'_>,
    area: Rect,
    series: &SparklineSeries,
    palette: TuiPalette,
) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    let inner_w = area.width.saturating_sub(2) as usize;
    let block = Block::default()
        .title(truncate_chars(&format!(" {} ", series.title), inner_w))
        .borders(Borders::ALL)
        .border_style(palette.border_style())
        .style(palette.panel_style());

    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let Some(sum) = series.summary() else {
        let empty = Paragraph::new(truncate_chars("No finite samples", inner.width as usize))
            .style(palette.muted_style());
        frame.render_widget(empty, inner);
        return;
    };

    let unit_suffix = if series.unit.trim().is_empty() {
        String::new()
    } else {
        format!(" {}", series.unit.trim())
    };
    let stats_line = format!(
        "n={} min={} max={} last={}{}",
        sum.count,
        format_compact_val(sum.min),
        format_compact_val(sum.max),
        format_compact_val(sum.last),
        unit_suffix
    );

    if inner.height == 1 {
        let p = Paragraph::new(truncate_chars(&stats_line, inner.width as usize))
            .style(palette.reference_style());
        frame.render_widget(p, inner);
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(inner);

    let header = Paragraph::new(Line::from(Span::styled(
        truncate_chars(&stats_line, inner.width as usize),
        palette.muted_style(),
    )));
    frame.render_widget(header, chunks[0]);

    let max_scale = 100u64;
    let normalized = series.normalized_u64(max_scale);
    // Keep only the rightmost `chunks[1].width` samples so the latest points always fill the sparkline.
    let view_w = chunks[1].width as usize;
    let slice = if normalized.len() > view_w {
        &normalized[normalized.len() - view_w..]
    } else {
        &normalized[..]
    };

    let spark = Sparkline::default()
        .data(slice)
        .max(max_scale)
        .style(palette.reference_style());
    frame.render_widget(spark, chunks[1]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::render_to_test_buffer;

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn sparkline_normalization_handles_empty_constant_and_nonfinite_samples() {
        let empty = SparklineSeries::new("Empty", "ppm", vec![]);
        assert!(empty.summary().is_none());
        assert!(empty.normalized_u64(100).is_empty());

        let nonfinite = SparklineSeries::new(
            "NonFinite",
            "V",
            vec![f64::NAN, f64::INFINITY, f64::NEG_INFINITY],
        );
        assert!(nonfinite.summary().is_none());
        assert!(nonfinite.normalized_u64(100).is_empty());

        let constant = SparklineSeries::new("Const", "ppm", vec![1.25, f64::NAN, 1.25, 1.25]);
        assert_eq!(constant.summary().unwrap().count, 3);
        assert_eq!(constant.normalized_u64(100), vec![50, 50, 50]);

        let ramp = SparklineSeries::new("Ramp", "ppm", vec![-10.0, f64::INFINITY, 0.0, 10.0]);
        assert_eq!(ramp.normalized_u64(100), vec![0, 50, 100]);
    }

    #[test]
    fn sparkline_renders_summary_and_handles_narrow_viewport() {
        let series = SparklineSeries::new("Slot A Drift", "ppm", vec![0.1, 0.4, -0.2, 0.8])
            .with_bounds(Some(0.0), Some(-2.0), Some(2.0));
        let buf = render_to_test_buffer(60, 6, |frame| {
            render_sparkline(frame, frame.area(), &series, TuiPalette::METRIC_DARK);
        });
        let text = buffer_text(&buf);
        assert!(text.contains("Slot A Drift"));
        assert!(text.contains("n=4"));
        assert!(text.contains("ppm"));

        let empty = SparklineSeries::new("Empty", "V", vec![]);
        let buf_empty = render_to_test_buffer(30, 4, |frame| {
            render_sparkline(frame, frame.area(), &empty, TuiPalette::METRIC_DARK);
        });
        assert!(buffer_text(&buf_empty).contains("No finite samples"));
    }
}
