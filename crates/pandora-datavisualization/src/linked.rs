//! Stable record identity and the pinned-or-following selection rule used by linked views.
//!
//! A record is addressed by an opaque [`RecordKey`] instead of a row number, so a table row,
//! a plot mark and a live readout all agree on which record is meant even when rows are
//! appended, merged, re-numbered or re-ordered. The crate does not interpret the key: whoever
//! owns the records decides what goes into it.

use std::hash::{Hash, Hasher};

/// Stable identity of one result record.
///
/// `point` names the measured point (function, range, target and frequency, in whatever form the
/// owner chose) and `ordinal` separates records that are otherwise identical, in list order.
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct RecordKey {
    pub run: Option<String>,
    pub point: String,
    pub attempt: Option<u32>,
    pub ordinal: u32,
}

impl RecordKey {
    pub fn new(run: Option<String>, point: String, attempt: Option<u32>, ordinal: u32) -> Self {
        Self {
            run,
            point,
            attempt,
            ordinal,
        }
    }

    /// A compact identifier for row-identity lists. Stable for equal keys within and across runs
    /// of the program (FNV-1a over the fields), so it can be given to a grid as a row id.
    pub fn digest(&self) -> u64 {
        let mut h = Fnv(0xcbf2_9ce4_8422_2325);
        self.run.hash(&mut h);
        self.point.hash(&mut h);
        self.attempt.hash(&mut h);
        self.ordinal.hash(&mut h);
        h.finish()
    }
}

struct Fnv(u64);

impl Hasher for Fnv {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// One live or recorded sample of a record: the record, its capture stage and the sample number.
#[derive(
    Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub struct SampleKey {
    pub record: RecordKey,
    pub stage: u8,
    pub sample: u32,
}

/// What a re-resolution of the selection against a changed record list produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// Following live: no record is pinned.
    Following,
    /// A record is pinned and sits at this position in the list.
    Pinned(usize),
    /// A pinned record is no longer in the list; the selection went back to following live.
    Dropped,
}

impl Resolution {
    /// Position of the pinned record, if any.
    pub fn index(self) -> Option<usize> {
        match self {
            Resolution::Pinned(i) => Some(i),
            _ => None,
        }
    }
}

/// Selection of one record for analysis: either following the newest data or pinned to a record.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LinkedSelection {
    #[default]
    Follow,
    Pinned(RecordKey),
}

impl LinkedSelection {
    /// Pins `key`; later records do not move the selection.
    pub fn pin(&mut self, key: RecordKey) {
        *self = LinkedSelection::Pinned(key);
    }

    /// Returns to following live data. This is the only way back from a pin besides the pinned
    /// record disappearing.
    pub fn follow_live(&mut self) {
        *self = LinkedSelection::Follow;
    }

    pub fn is_pinned(&self) -> bool {
        matches!(self, LinkedSelection::Pinned(_))
    }

    pub fn pinned(&self) -> Option<&RecordKey> {
        match self {
            LinkedSelection::Pinned(k) => Some(k),
            LinkedSelection::Follow => None,
        }
    }

    /// Re-resolves the selection against the current record list. A pinned record that is gone
    /// drops the selection back to following and reports [`Resolution::Dropped`].
    pub fn on_records_changed(&mut self, keys: &[RecordKey]) -> Resolution {
        match self {
            LinkedSelection::Follow => Resolution::Following,
            LinkedSelection::Pinned(k) => match keys.iter().position(|c| c == k) {
                Some(i) => Resolution::Pinned(i),
                None => {
                    *self = LinkedSelection::Follow;
                    Resolution::Dropped
                }
            },
        }
    }

    /// A record arrived. Returns true when the live readout should move to it (following);
    /// a pinned selection is left exactly as it is.
    pub fn on_new_record(&mut self, _key: &RecordKey) -> bool {
        matches!(self, LinkedSelection::Follow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(point: &str, ordinal: u32) -> RecordKey {
        RecordKey::new(Some("run-a".into()), point.into(), None, ordinal)
    }

    #[test]
    fn default_is_follow() {
        let sel = LinkedSelection::default();
        assert!(!sel.is_pinned());
        assert_eq!(sel.pinned(), None);
    }

    #[test]
    fn pin_then_follow_live_round_trips() {
        let mut sel = LinkedSelection::Follow;
        sel.pin(key("a", 0));
        assert!(sel.is_pinned());
        assert_eq!(sel.pinned(), Some(&key("a", 0)));
        sel.follow_live();
        assert_eq!(sel, LinkedSelection::Follow);
    }

    #[test]
    fn pinning_again_replaces_the_pin() {
        let mut sel = LinkedSelection::Follow;
        sel.pin(key("a", 0));
        sel.pin(key("b", 0));
        assert_eq!(sel.pinned(), Some(&key("b", 0)));
    }

    #[test]
    fn follow_resolves_to_following() {
        let mut sel = LinkedSelection::Follow;
        let keys = vec![key("a", 0), key("b", 0)];
        assert_eq!(sel.on_records_changed(&keys), Resolution::Following);
        assert_eq!(sel.on_records_changed(&[]), Resolution::Following);
        assert_eq!(Resolution::Following.index(), None);
    }

    #[test]
    fn pinned_resolves_to_its_new_position() {
        let mut sel = LinkedSelection::Follow;
        sel.pin(key("b", 0));
        let keys = vec![key("a", 0), key("b", 0)];
        assert_eq!(sel.on_records_changed(&keys), Resolution::Pinned(1));
        let reordered = vec![key("c", 0), key("a", 0), key("b", 0)];
        let res = sel.on_records_changed(&reordered);
        assert_eq!(res, Resolution::Pinned(2));
        assert_eq!(res.index(), Some(2));
        assert!(sel.is_pinned());
    }

    #[test]
    fn missing_pinned_record_falls_back_to_follow_and_says_so() {
        let mut sel = LinkedSelection::Follow;
        sel.pin(key("b", 0));
        let res = sel.on_records_changed(&[key("a", 0)]);
        assert_eq!(res, Resolution::Dropped);
        assert_eq!(res.index(), None);
        assert_eq!(sel, LinkedSelection::Follow);
        // Once dropped it stays following.
        assert_eq!(
            sel.on_records_changed(&[key("a", 0)]),
            Resolution::Following
        );
    }

    #[test]
    fn new_record_moves_follow_but_not_a_pin() {
        let mut sel = LinkedSelection::Follow;
        assert!(sel.on_new_record(&key("z", 0)));
        assert_eq!(sel, LinkedSelection::Follow);
        sel.pin(key("a", 0));
        assert!(!sel.on_new_record(&key("z", 0)));
        assert_eq!(sel.pinned(), Some(&key("a", 0)));
    }

    #[test]
    fn keys_differing_in_any_field_are_distinct() {
        let base = key("p", 0);
        let mut other = base.clone();
        other.run = None;
        assert_ne!(base, other);
        let mut other = base.clone();
        other.attempt = Some(1);
        assert_ne!(base, other);
        assert_ne!(base, key("p", 1));
        assert_ne!(base, key("q", 0));
    }

    #[test]
    fn digest_is_stable_and_distinguishes_keys() {
        assert_eq!(key("p", 0).digest(), key("p", 0).digest());
        assert_ne!(key("p", 0).digest(), key("p", 1).digest());
        assert_ne!(key("p", 0).digest(), key("q", 0).digest());
        let mut none_run = key("p", 0);
        none_run.run = None;
        assert_ne!(key("p", 0).digest(), none_run.digest());
    }

    #[test]
    fn sample_key_orders_by_record_then_stage_then_sample() {
        let a = SampleKey {
            record: key("p", 0),
            stage: 0,
            sample: 5,
        };
        let b = SampleKey {
            record: key("p", 0),
            stage: 1,
            sample: 0,
        };
        assert!(a < b);
        assert_ne!(a, b);
    }
}
