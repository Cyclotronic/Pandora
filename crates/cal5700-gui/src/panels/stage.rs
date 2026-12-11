//! The one As-Found / As-Returned selection shared by the results table, the selected point's
//! plots and the single-point exports. A point with no burst for the selected stage is reported
//! as missing; no view substitutes the other stage's readings.

use cal5700_core::{RangePointResult, SampleBurstStats};

pub fn stage_label(as_returned: bool) -> &'static str {
    if as_returned {
        "As-Returned"
    } else {
        "As-Found"
    }
}

/// The burst recorded for `stage`, or `None` when this point has no As-Returned readings.
/// As-Found always exists (a skipped point carries an empty burst and a SKIP verdict).
pub fn stage_stats(r: &RangePointResult, as_returned: bool) -> Option<&SampleBurstStats> {
    if as_returned {
        r.post_stats.as_ref().filter(|s| !s.readings.is_empty())
    } else {
        Some(&r.pre_stats)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Cal5700App;
    use cal5700_core::EngineChannels;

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
}
