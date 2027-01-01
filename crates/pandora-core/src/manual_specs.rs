//! Re-export of static published OEM datasheet specification tables from [`pandora_cal_specs`],
//! plus protocol-coupled convenience wrappers.

pub use pandora_cal_specs::manual_specs::*;

/// Returns the specification-validated 46-amplitude × 27-frequency Fluke 5790A ACV test matrix
/// for [`crate::protocol::VerificationPointProfile::Fluke5790AAcv`].
pub fn fluke_5790a_acv_matrix_points(
    family: crate::protocol::CalibratorFamily,
    has_5725a: bool,
    use_input1: bool,
) -> Vec<crate::protocol::EditableTestPoint> {
    crate::protocol::fluke_5790a_alternate_acv_points(family, has_5725a, use_input1)
}
