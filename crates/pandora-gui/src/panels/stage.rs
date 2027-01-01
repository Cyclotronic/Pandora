//! The one As-Found / As-Returned selection shared by the results table, the selected point's
//! plots and the single-point exports. A point with no burst for the selected stage is reported
//! as missing; no view substitutes the other stage's readings.

use pandora_core::{RangePointResult, SampleBurstStats};

pub fn stage_label(as_returned: bool) -> &'static str {
    if as_returned {
        "As-Returned"
    } else {
        "As-Found"
    }
}

/// The burst recorded for `stage`, or `None` when this point has no readings for that stage.
pub fn stage_stats(r: &RangePointResult, as_returned: bool) -> Option<&SampleBurstStats> {
    if as_returned {
        r.post_stats.as_ref().filter(|s| !s.readings.is_empty())
    } else if r.pre_stats.readings.is_empty()
        && r.skipped_reason.is_none()
        && r.post_stats.is_some()
    {
        None
    } else {
        Some(&r.pre_stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Cal5700App;
    use pandora_core::EngineChannels;

    #[test]
    fn missing_as_returned_is_never_replaced_by_as_found() {
        let mut app =
            Cal5700App::new_for_flavor(crate::AppFlavor::Cal57xx, EngineChannels::dummy().0, true);
        app.seed_demo_data();
        let differing = &app.completed_results[2];
        let pre = stage_stats(differing, false).unwrap().mean_ppm;
        let post = stage_stats(differing, true).unwrap().mean_ppm;
        assert!((pre - post).abs() > 1.0);
        let verified_only = &app.completed_results[4];
        assert!(stage_stats(verified_only, false).is_some());
        assert!(stage_stats(verified_only, true).is_none());
    }

    #[test]
    fn standalone_as_returned_leaves_as_found_empty() {
        let mut app =
            Cal5700App::new_for_flavor(crate::AppFlavor::Cal57xx, EngineChannels::dummy().0, true);
        app.seed_demo_data();
        let mut row = app.completed_results[4].clone();
        row.post_stats = None;
        let mut merged = Vec::new();
        pandora_core::protocol::merge_point_result_for_stage(
            &mut merged,
            row,
            pandora_core::CaptureStageMode::AsReturned,
        );
        assert_eq!(merged.len(), 1);
        assert!(stage_stats(&merged[0], false).is_none());
        assert!(stage_stats(&merged[0], true).is_some());
    }
}
