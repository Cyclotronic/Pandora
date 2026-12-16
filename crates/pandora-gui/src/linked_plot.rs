//! Click-to-select helpers for plots that draw one mark per result record.
//!
//! The hit tests are pure so they can be tested without a screen; the click test is the one
//! place that decides which pointer gestures select a record.

use eframe::egui;

/// Pixel distance within which a click selects the nearest mark (as for the graph-point menu).
pub const PICK_THRESHOLD_PX: f64 = 24.0;

/// For a bar chart where record `i` is drawn at `x = i + 1` and owns the band
/// `[i + 0.5, i + 1.5)`, returns the record under `x`; `None` outside every band.
pub fn bar_record_at(x: f64, count: usize) -> Option<usize> {
    if !x.is_finite() {
        return None;
    }
    let slot = (x - 0.5).floor();
    if slot < 0.0 || slot >= count as f64 {
        return None;
    }
    Some(slot as usize)
}

/// Record of the mark nearest to `pointer` (plot coordinates), measured in screen pixels, if it is
/// within `threshold_px`. `marks` are `(record, [x, y])`; `size_px` is the plot rectangle size.
pub fn nearest_mark_within(
    marks: &[(usize, [f64; 2])],
    pointer: [f64; 2],
    bounds_min: [f64; 2],
    bounds_max: [f64; 2],
    size_px: [f64; 2],
    threshold_px: f64,
) -> Option<usize> {
    let span_x = (bounds_max[0] - bounds_min[0]).abs().max(1e-12);
    let span_y = (bounds_max[1] - bounds_min[1]).abs().max(1e-12);
    let mut best: Option<(f64, usize)> = None;
    for &(record, p) in marks {
        if !p[0].is_finite() || !p[1].is_finite() {
            continue;
        }
        let dx = (p[0] - pointer[0]) / span_x * size_px[0];
        let dy = (p[1] - pointer[1]) / span_y * size_px[1];
        let d = (dx * dx + dy * dy).sqrt();
        if d <= threshold_px && best.map_or(true, |(bd, _)| d < bd) {
            best = Some((d, record));
        }
    }
    best.map(|(_, r)| r)
}

/// A plain left click: no modifier keys (Ctrl+click places the A/B cursors, Shift/Alt belong to
/// wheel zoom), not the second click of a double-click (which resets the view), and not the end of
/// a drag. Right and middle clicks never select.
pub fn is_selecting_click(response: &egui::Response) -> bool {
    response.clicked_by(egui::PointerButton::Primary)
        && !response.double_clicked()
        && !response.dragged()
        && response.ctx.input(|i| i.modifiers.is_none())
}

/// Drives a context through whole frames with scripted pointer input, for tests that click on a
/// rendered panel.
#[cfg(test)]
pub(crate) mod sim {
    use eframe::egui;

    /// Screen the simulated panels are laid out on.
    pub fn screen() -> egui::Rect {
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0))
    }

    /// One frame with `events` and the held `modifiers`; `t` is the clock and advances 50 ms.
    pub fn frame(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
        modifiers: egui::Modifiers,
        t: &mut f64,
        run: &mut dyn FnMut(&egui::Context),
    ) {
        *t += 0.05;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(screen()),
                time: Some(*t),
                events,
                modifiers,
                ..Default::default()
            },
            |ctx| run(ctx),
        );
    }

    /// Moves to `pos`, presses `button` and releases it, one frame each. The clock first moves on
    /// a second, so two calls are two separate clicks and never a double-click.
    pub fn click(
        ctx: &egui::Context,
        pos: egui::Pos2,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
        t: &mut f64,
        run: &mut dyn FnMut(&egui::Context),
    ) {
        *t += 1.0;
        frame(ctx, vec![egui::Event::PointerMoved(pos)], modifiers, t, run);
        for pressed in [true, false] {
            let ev = egui::Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            };
            frame(ctx, vec![ev], modifiers, t, run);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_index_comes_from_x() {
        assert_eq!(bar_record_at(1.0, 4), Some(0));
        assert_eq!(bar_record_at(0.5, 4), Some(0));
        assert_eq!(bar_record_at(1.49, 4), Some(0));
        assert_eq!(bar_record_at(1.5, 4), Some(1));
        assert_eq!(bar_record_at(4.0, 4), Some(3));
        assert_eq!(bar_record_at(4.49, 4), Some(3));
    }

    #[test]
    fn bar_index_is_none_outside_the_bars() {
        assert_eq!(bar_record_at(0.49, 4), None);
        assert_eq!(bar_record_at(-3.0, 4), None);
        assert_eq!(bar_record_at(4.5, 4), None);
        assert_eq!(bar_record_at(9.0, 4), None);
        assert_eq!(bar_record_at(1.0, 0), None);
        assert_eq!(bar_record_at(f64::NAN, 4), None);
    }

    fn pick(pointer: [f64; 2], marks: &[(usize, [f64; 2])]) -> Option<usize> {
        // 100 x 100 plot units drawn on 500 x 500 px: 5 px per unit.
        nearest_mark_within(
            marks,
            pointer,
            [0.0, 0.0],
            [100.0, 100.0],
            [500.0, 500.0],
            PICK_THRESHOLD_PX,
        )
    }

    #[test]
    fn nearest_mark_within_threshold_wins() {
        let marks = [(0, [10.0, 10.0]), (1, [20.0, 10.0]), (2, [30.0, 10.0])];
        assert_eq!(pick([10.5, 10.5], &marks), Some(0));
        assert_eq!(pick([19.0, 10.0], &marks), Some(1));
        // 4 units = 20 px from mark 2: within the threshold.
        assert_eq!(pick([34.0, 10.0], &marks), Some(2));
    }

    #[test]
    fn mark_beyond_threshold_is_not_picked() {
        let marks = [(0, [10.0, 10.0]), (1, [20.0, 10.0])];
        // 5 units = 25 px from the nearest mark.
        assert_eq!(pick([25.0, 10.0 + 5.0], &marks), None);
        assert_eq!(pick([60.0, 60.0], &marks), None);
        assert_eq!(pick([10.0, 10.0], &[]), None);
    }

    #[test]
    fn distance_is_measured_in_pixels_not_plot_units() {
        // Same unit offset, but the Y axis is squeezed to 1 px per unit.
        let marks = [(7, [50.0, 50.0])];
        let squeezed = nearest_mark_within(
            &marks,
            [50.0, 70.0],
            [0.0, 0.0],
            [100.0, 500.0],
            [500.0, 100.0],
            PICK_THRESHOLD_PX,
        );
        assert_eq!(squeezed, Some(7));
        assert_eq!(pick([50.0, 70.0], &marks), None);
    }

    #[test]
    fn non_finite_marks_are_skipped() {
        let marks = [(0, [f64::NAN, 10.0]), (1, [10.0, 10.0])];
        assert_eq!(pick([10.0, 10.0], &marks), Some(1));
    }
}
