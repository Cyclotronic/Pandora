# Keithley Model 182 / 182-M — Service & Adjustment Reference

Per BIPM / GUM metrology terminology:
- **Calibration** denotes verification and measurement against a traceable standard without altering internal instrument constants.
- **Adjustment** denotes modifying internal calibration constants in NVRAM (`V<val>X`, `C1...X`, `L1X`).

## Adjustment Safety Gates
- All adjustment write commands are blocked in `WriteGateMode::ReadOnly` and `VerificationOutput`, and require `WriteGateMode::CalibrationUnlocked`.
- Always back up existing constants (`U11X`, `U14X`) before initiating an adjustment sequence.
- Verify the rear-panel calibration switch state and maintain `<= 40 V` peak HI-LO input at all times.

## Supported Adjustment Tiers
1. **Standard Digital Adjustment**: Low-thermal zero short, direct full-scale gain at `300 mV`, `3 V`, and `30 V`, followed by `L1X` NVRAM commit.
2. **Low-Level Comprehensive Adjustment (PCAL)**: Per-range zero shorts (`3 mV` through `30 V`), divider-assisted / ratiometric `3 mV` and `30 mV` gain with `+V / -V` thermal EMF polarity reversal, direct `300 mV` / `3 V` / `30 V` gain, and `L1X` NVRAM commit.
