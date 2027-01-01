//! Unit tests for the Fluke 5440A/B Direct Voltage Calibrator driver and specifications.

use super::*;

#[test]
fn parses_gsts_setup_status_byte() {
    // Manual example Section 4-19: Voltage Mode (1) + Internal Sense (16) + Operate (32) = 49
    let st = Fluke5440bSetupStatus::parse("49\r\n").expect("parse 49");
    assert!(st.voltage_mode);
    assert!(!st.current_boost);
    assert!(!st.voltage_boost);
    assert!(!st.divider_on);
    assert!(st.internal_sense);
    assert!(st.operate);
    assert!(!st.internal_guard);
    assert!(!st.rear_output);

    let div_igrd = Fluke5440bSetupStatus::parse("89").expect("parse 89");
    assert!(div_igrd.voltage_mode);
    assert!(div_igrd.divider_on);
    assert!(div_igrd.internal_sense);
    assert!(div_igrd.internal_guard);
    assert!(!div_igrd.operate);
}

#[test]
fn parses_gspb_serial_poll_status_byte() {
    let sb = Fluke5440bSpsb::parse("16").expect("parse 16");
    assert!(sb.output_settled);
    assert!(!sb.error_condition);
    assert!(!sb.long_term_op);

    let err_sb = Fluke5440bSpsb::parse("96").expect("parse 96");
    assert!(err_sb.error_condition);
    assert!(err_sb.rqs);
}

#[test]
fn formats_sout_fixed_point_without_scientific_notation() {
    assert_eq!(format_sout_voltage(0.0), "0");
    assert_eq!(format_sout_voltage(-0.0), "0");
    assert_eq!(format_sout_voltage(10.0), "10");
    assert_eq!(format_sout_voltage(-10.123456), "-10.123456");
    assert_eq!(format_sout_voltage(1000.0), "1000");
    assert_eq!(format_sout_voltage(0.1), "0.1");
    assert_eq!(format_sout_voltage(0.000_001), "0.000001");
    assert!(!cmd_sout(10.0).contains('e'));
    assert!(!cmd_sout(1000.0).contains('E'));
}

#[test]
fn evaluates_table_1_3_dcv_uncertainty_and_zero_floor() {
    // 10 V at 90d relative: 2.0 ppm + 5 uV = 25 uV = 2.5 ppm
    let rel_10v = fluke5440b_uncertainty_ppm(10.0, Fluke5440bCalWindow::Days90, false, false)
        .expect("10V rel ppm");
    assert!((rel_10v - 2.5).abs() < 1e-6, "got {rel_10v}");

    // 10 V at 90d absolute (includes 1.5 ppm 732A traceability): 3.5 ppm + 5 uV = 40 uV = 4.0 ppm
    let abs_10v = fluke5440b_uncertainty_ppm(10.0, Fluke5440bCalWindow::Days90, false, true)
        .expect("10V abs ppm");
    assert!((abs_10v - 4.0).abs() < 1e-6, "got {abs_10v}");

    // 0 V returns None relative ppm, 5 uV absolute floor at 90d
    assert!(fluke5440b_uncertainty_ppm(0.0, Fluke5440bCalWindow::Days90, false, true).is_none());
    let zero_floor =
        fluke5440b_uncertainty_abs_volts(0.0, Fluke5440bCalWindow::Days90, false, true)
            .expect("0V floor");
    assert!((zero_floor - 5e-6).abs() < 1e-12);

    // 1000 V at 1Y relative: 6.0 ppm + 400 uV = 6.4 mV = 6.4 ppm
    let rel_1000v = fluke5440b_uncertainty_ppm(1000.0, Fluke5440bCalWindow::Year1, false, false)
        .expect("1000V rel ppm");
    assert!((rel_1000v - 6.4).abs() < 1e-6, "got {rel_1000v}");

    // Out-of-range voltage returns None
    assert!(
        fluke5440b_uncertainty_abs_volts(1200.0, Fluke5440bCalWindow::Days90, false, true)
            .is_none()
    );
}
