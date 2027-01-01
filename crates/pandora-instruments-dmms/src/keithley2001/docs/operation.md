# Keithley Model 2001 (+ Model 1801 Nanovolt Preamp) — Operation Reference

## Instrument Overview
- **Model**: Keithley Model 2001 7½-Digit High Performance Digital Multimeter
- **Default GPIB Address**: Primary address `16` (`GPIB0::16::INSTR`)
- **Measurement Ranges**:
  - **DCV**: `200 mV`, `2 V`, `20 V`, `200 V`, `1000 V` (`±1100 V` peak ceiling)
  - **ACV (True RMS)**: `200 mV`, `2 V`, `20 V`, `200 V`, `750 V` (`2 × 10^7 V·Hz` above `20 V`)
  - **2W Ohms (`RES`)**: `20 Ω` through `1 GΩ`
  - **4W Ohms (`FRES`)**: `20 Ω` through `2 MΩ` (Offset-Compensated Ohms up to `20 kΩ`)
  - **DCI / ACI**: `200 µA`, `2 mA`, `20 mA`, `200 mA`, `2 A` (fused)
- **Integration & Resolution**: `0.01` to `10.0` PLC, `3½` to `7½` digits (`:DIG 4..8`), repeat/moving digital filter (`1..100`).

## Keithley Model 1801 Nanovolt Preamp Option
- **Firmware Requirement**: Supported **only** on Keithley 2001 meters with **B-series main firmware** (e.g., `B15`, `B17`). Meters reporting **A-series firmware** (e.g., `A08`, `A10`) do not support the Model 1801 preamp; Pandora automatically locks out 1801 preamp controls and adjustment commands when A-series firmware is detected.
- **Extended Preamp Ranges**:
  - **DCV**: `20 µV` (`1 pV` resolution, `~0.6 nV p-p` noise with Slow filter), `200 µV`, `2 mV` (`1 GΩ` input impedance)
  - **ACV (Low-Frequency RMS)**: `500 µV` (`1 Hz` to `100 Hz`)
  - **4W Ohms**: `2 mΩ`, `20 mΩ`, `200 mΩ`, `2 Ω`, `20 Ω`, `200 Ω`
- **Filter Speeds**: `Slow` (lowest noise), `Medium`, `Fast`.
- **Warmup**: Allow at least 15 minutes of thermal stabilization at `23 °C ± 1 °C` before nanovolt calibration or adjustment.

## References
- Keithley Model 2001 Operator's Manual (`2001-900-00`), Calibration Manual (`2001-905-00`), Specifications (`SPEC-2001`)
- Keithley Model 1801 Nanovolt Preamp Instruction Manual
- Public nanovolt preamp reference notes: `https://xdevs.com/review/ema10/`
