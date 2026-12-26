use super::*;
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use std::time::Duration;

#[test]
fn parses_sdm3065x_and_sc_idn_and_rejects_other_models() {
    let id = parse_idn_reply("Siglent Technologies,SDM3065X,SDM36FAC000001,3.01.01.12R1")
        .expect("valid SDM3065X IDN");
    assert_eq!(id.manufacturer, "Siglent Technologies");
    assert_eq!(id.model, "SDM3065X");
    assert_eq!(id.serial, "SDM36FAC000001");
    assert_eq!(id.firmware, "3.01.01.12R1");

    let sc = parse_idn_reply("Siglent Technologies,SDM3065X-SC,SDM36FAC000002,3.01.01.12R1")
        .expect("valid SDM3065X-SC IDN");
    assert_eq!(sc.model, "SDM3065X-SC");

    assert!(parse_idn_reply("KEITHLEY INSTRUMENTS INC., MODEL 2001, 0812345, B17/A02").is_err());
    assert!(parse_idn_reply("Siglent Technologies,SDM3055,SDM35000001,1.01.01.25").is_err());
}

#[test]
fn snaps_nplc_to_documented_discrete_steps() {
    assert_eq!(snap_sdm3065x_nplc(0.001), 0.005);
    assert_eq!(snap_sdm3065x_nplc(0.005), 0.005);
    assert_eq!(snap_sdm3065x_nplc(0.04), 0.05);
    assert_eq!(snap_sdm3065x_nplc(0.4), 0.5);
    assert_eq!(snap_sdm3065x_nplc(1.0), 1.0);
    assert_eq!(snap_sdm3065x_nplc(10.0), 10.0);
    assert_eq!(snap_sdm3065x_nplc(50.0), 100.0);
    assert_eq!(snap_sdm3065x_nplc(200.0), 100.0);
}

#[test]
fn enforces_input_limits_and_covering_ranges() {
    assert!(validate_input_limits(SiglentSdm3065xFunction::DcVolts, 1000.0).is_ok());
    assert!(validate_input_limits(SiglentSdm3065xFunction::DcVolts, 1050.0).is_err());
    assert!(validate_input_limits(SiglentSdm3065xFunction::AcVolts, 750.0).is_ok());
    assert!(validate_input_limits(SiglentSdm3065xFunction::AcVolts, 800.0).is_err());
    assert!(validate_input_limits(SiglentSdm3065xFunction::DcCurrent, 10.0).is_ok());
    assert!(validate_input_limits(SiglentSdm3065xFunction::DcCurrent, 12.0).is_err());

    assert_eq!(
        covering_sdm3065x_range(SiglentSdm3065xFunction::DcVolts, 10.0),
        20.0
    );
    assert_eq!(
        covering_sdm3065x_range(SiglentSdm3065xFunction::AcVolts, 220.0),
        750.0
    );
    assert_eq!(
        covering_sdm3065x_range(SiglentSdm3065xFunction::Resistance4W, 10_000.0),
        20_000.0
    );
}

#[test]
fn computes_published_1y_dcv_and_acv_uncertainties() {
    // 10 V on 20 V DCV range, 1 Year: 0.0040% rdg + 0.0004% rng = 40 ppm + 4 ppm*(20/10) = 48 ppm
    let dcv = sdm3065x_uncertainty_for_value(
        SiglentSdm3065xFunction::DcVolts,
        10.0,
        None,
        SiglentSdm3065xCalWindow::Year1,
        None,
    )
    .expect("10 V DCV spec");
    assert_eq!(dcv.range, 20.0);
    let ppm = dcv.uncertainty_ppm.expect("finite ppm");
    assert!((ppm - 48.0).abs() < 1e-6, "expected 48 ppm, got {ppm}");

    // 1 V at 1 kHz on 2 V ACV range, 1 Year: 0.06% rdg + 0.03% rng = 600 ppm + 300 ppm*(2/1) = 1200 ppm
    let acv = sdm3065x_uncertainty_for_value(
        SiglentSdm3065xFunction::AcVolts,
        1.0,
        Some(1000.0),
        SiglentSdm3065xCalWindow::Year1,
        None,
    )
    .expect("1 V ACV spec");
    assert_eq!(acv.range, 2.0);
    let ac_ppm = acv.uncertainty_ppm.expect("finite ac ppm");
    assert!(
        (ac_ppm - 1200.0).abs() < 1e-6,
        "expected 1200 ppm, got {ac_ppm}"
    );
}

#[test]
fn parses_reading_and_overload_sentinel() {
    assert!((parse_reading_reply("+1.00001234E+01").unwrap() - 10.0001234).abs() < 1e-9);
    assert!(matches!(
        parse_reading_reply("+9.90000000E+37"),
        Err(SiglentSdm3065xError::Overload)
    ));
}

#[test]
fn end_to_end_simulated_sdm3065x_session() {
    let hub = TransportHub::new();
    let ep = EndpointConfig::Simulated {
        profile: "siglent_sdm3065x".to_string(),
        pad: 18,
    };
    let sess = hub
        .open_session_with_timeout(
            "Siglent SDM3065X",
            ep,
            WriteGateMode::VerificationOutput {
                allow_hv_above_100v: false,
            },
            Duration::from_secs(5),
        )
        .expect("open simulated SDM3065X session");
    let mut drv = SiglentSdm3065xDriver::new(sess);
    let st = drv.identify().expect("identify simulated SDM3065X");
    assert_eq!(st.identity.model, "SDM3065X");

    let cfg = SiglentSdm3065xMeasureConfig {
        function: SiglentSdm3065xFunction::DcVolts,
        range: Some(10.0),
        nplc: 10.0,
        autozero: SiglentSdm3065xAutozero::On,
        high_z_10g: false,
    };
    drv.configure_measurement(&cfg).expect("configure DCV");
    let r = drv.read_single().expect("read DCV");
    assert!(r.value.is_finite());
    assert_eq!(r.range, 20.0);

    let tst = drv.run_self_test().expect("self-test");
    assert!(tst.passed);
    drv.release_to_local().expect("release to local");
}
