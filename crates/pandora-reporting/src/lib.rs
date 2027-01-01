//! Vector PDF certificate/report generation (`printpdf`) and Excel/OOXML exporters
//! for the Pandora electrical metrology suite.

pub mod datalog_pdf;
pub mod deep_cal_pdf;
pub mod report;
#[cfg(feature = "smu")]
pub mod thermal_sweep_pdf;
pub mod uncertainty_budget_pdf;
#[cfg(feature = "smu")]
pub mod vi_export;

pub use datalog_pdf::{export_datalog_pdf_reports, export_datalog_pdf_reports_with_bounds};
pub use deep_cal_pdf::write_deep_cal_pdf_report;
pub use report::{
    draw_pandora_pdf_mark, export_results_csv, export_results_csv_with_profile,
    export_results_json, export_results_json_with_plans, flatness_diverging_rgb_f32,
    flatness_diverging_rgb_u8, flatness_ppm_to_ramp_u, flatness_ramp_u_to_ppm,
    flatness_symmetric_bound_ppm, full_pdf_path_for, generate_dual_stage_pdf_reports,
    generate_pdf_report, generate_pdf_reports_for_session, generate_stage_pdf_report,
    generate_stage_pdf_report_summary, summary_pdf_path_for, write_5790a_cal_pdf_report,
    write_ac_flatness_pdf_report, write_calcheck_pdf_report, write_linearity_pdf_report,
    write_protocol_spell_guide_pdf, CertificateStage, ReportError,
};
#[cfg(feature = "smu")]
pub use thermal_sweep_pdf::write_thermal_tc_pdf_report;
pub use uncertainty_budget_pdf::write_uncertainty_budget_pdf_report;
#[cfg(feature = "smu")]
pub use vi_export::{export_family_pdf, export_family_xlsx};

/// Installs `pandora-reporting`'s PDF certificate generators into [`pandora_core::report`]
/// so background engine commands and MCP tools produce PDF certificates transparently.
pub fn install_pdf_report_hooks() {
    pandora_core::report::register_pdf_report_hooks(pandora_core::report::PdfReportHooks {
        generate_session: report::generate_pdf_reports_for_session,
        generate_dual_stage: report::generate_dual_stage_pdf_reports,
    });
}
