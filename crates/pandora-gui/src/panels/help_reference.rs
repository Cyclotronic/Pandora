//! Offline instrument reference inside `Help & Wiring`.
//!
//! The text is embedded in the binary by `pandora-instruments`; browsing it opens no listener,
//! sends no instrument command and reads no file.

use crate::AppFlavor;
use eframe::egui::{self, RichText};
use pandora_instruments::{all_reference_docs, InstrumentReferenceDocs};

/// Value of `Cal5700App::wiring_guide_tab` that selects the instrument reference page.
pub const REFERENCE_TAB: usize = 99;
/// Label of the instrument reference tab in every flavor's tab row.
pub const REFERENCE_TAB_LABEL: &str = "Instrument Reference";

/// Which of the three embedded documents of a family is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HelpDocKind {
    #[default]
    Operation,
    Communication,
    Service,
}

impl HelpDocKind {
    pub const ALL: [Self; 3] = [Self::Operation, Self::Communication, Self::Service];

    pub fn label(self) -> &'static str {
        match self {
            Self::Operation => "Operation",
            Self::Communication => "Communication",
            Self::Service => "Service",
        }
    }
}

/// Selection state of the reference page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HelpReferenceState {
    /// Position in the flavor's family order (not an index into `all_reference_docs`).
    pub family_pos: usize,
    pub doc: HelpDocKind,
}

/// Indexes into `all_reference_docs()` (HP 3458A, Fluke 5700A series, Datron, Fluke 5790A),
/// with the instruments the application itself drives listed first.
pub fn family_order(flavor: AppFlavor) -> [usize; 4] {
    match flavor {
        AppFlavor::Calibration => [1, 2, 0, 3],
        AppFlavor::Cal57xx => [1, 0, 3, 2],
        AppFlavor::Datron4708 => [2, 0, 1, 3],
        AppFlavor::Study3458a => [0, 1, 2, 3],
    }
}

/// The four families in display order for `flavor`.
pub fn ordered_docs(flavor: AppFlavor) -> [&'static InstrumentReferenceDocs; 4] {
    let all = all_reference_docs();
    family_order(flavor).map(|i| all[i])
}

/// The embedded text of one document.
pub fn doc_text(docs: &InstrumentReferenceDocs, kind: HelpDocKind) -> &'static str {
    match kind {
        HelpDocKind::Operation => docs.operation_md,
        HelpDocKind::Communication => docs.communication_md,
        HelpDocKind::Service => docs.service_md,
    }
}

/// Draws the family selector, the document selector and the text.
pub fn draw(ui: &mut egui::Ui, state: &mut HelpReferenceState, flavor: AppFlavor, max_height: f32) {
    let docs = ordered_docs(flavor);
    state.family_pos = state.family_pos.min(docs.len() - 1);

    ui.horizontal_wrapped(|ui| {
        for (pos, d) in docs.iter().enumerate() {
            ui.selectable_value(&mut state.family_pos, pos, d.family);
        }
    });
    ui.horizontal(|ui| {
        for kind in HelpDocKind::ALL {
            ui.selectable_value(&mut state.doc, kind, kind.label());
        }
    });
    ui.separator();

    let body = doc_text(docs[state.family_pos], state.doc);
    egui::ScrollArea::vertical()
        .id_salt("instrument_reference_body")
        .max_height(max_height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(body).monospace().size(12.5)).selectable(true));
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAVORS: [AppFlavor; 3] = [
        AppFlavor::Cal57xx,
        AppFlavor::Datron4708,
        AppFlavor::Study3458a,
    ];

    #[test]
    fn every_flavor_shows_all_four_families_once() {
        for flavor in FLAVORS {
            let mut order = family_order(flavor);
            order.sort_unstable();
            assert_eq!(order, [0, 1, 2, 3], "{flavor:?}");
        }
    }

    #[test]
    fn own_instruments_come_first() {
        let all = all_reference_docs();
        assert_eq!(ordered_docs(AppFlavor::Cal57xx)[0], all[1]);
        assert_eq!(ordered_docs(AppFlavor::Datron4708)[0], all[2]);
        assert_eq!(ordered_docs(AppFlavor::Study3458a)[0], all[0]);
        // Both calibrator applications use the 3458A as their meter.
        assert_eq!(ordered_docs(AppFlavor::Cal57xx)[1], all[0]);
        assert_eq!(ordered_docs(AppFlavor::Datron4708)[1], all[0]);
    }

    #[test]
    fn pages_are_static_text_and_distinct_per_kind() {
        for flavor in FLAVORS {
            for docs in ordered_docs(flavor) {
                let texts: Vec<&'static str> = HelpDocKind::ALL
                    .iter()
                    .map(|k| doc_text(docs, *k))
                    .collect();
                for t in &texts {
                    assert!(t.starts_with("# "));
                }
                assert_ne!(texts[0], texts[1]);
                assert_ne!(texts[1], texts[2]);
            }
        }
    }

    #[test]
    fn reference_page_draws_for_every_selection() {
        let ctx = egui::Context::default();
        for flavor in FLAVORS {
            for pos in 0..4 {
                for doc in HelpDocKind::ALL {
                    let mut state = HelpReferenceState {
                        family_pos: pos,
                        doc,
                    };
                    let _ = ctx.run(egui::RawInput::default(), |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            draw(ui, &mut state, flavor, 300.0);
                        });
                    });
                    assert_eq!(state.family_pos, pos);
                    assert_eq!(state.doc, doc);
                }
            }
        }
    }
}
