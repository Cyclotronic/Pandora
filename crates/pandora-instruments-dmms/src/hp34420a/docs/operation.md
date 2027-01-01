# HP / Agilent / Keysight 34420A — Operation Reference

## Overview
The HP / Agilent / Keysight **34420A** is a 7½-digit NanoVolt / Micro-Ohm Meter combining a
low-noise dual-channel DC nanovolt front end with a precision low-power / dry-circuit
resistance measurement engine.

## Measurement Functions & Ranges
- **Channel 1 DC Voltage (`FRON1`)**: `1 mV`, `10 mV`, `100 mV`, `1 V`, `10 V`, `100 V`
  - Resolution down to `100 pV` on the `1 mV` range at `200 NPLC`.
  - Input protection ceiling: `±150 V` peak (normal mode).
- **Channel 2 DC Voltage (`FRON2`)**: `10 mV`, `100 mV`, `1 V`, `10 V`
  - Note: `1 mV` and `100 V` ranges are **not** available on Channel 2.
  - Input protection ceiling: `±12 V` peak.
- **Channel 1 / Channel 2 Ratio (`VOLT:DC:RAT`)** and **Difference (`VOLT:DC:DIFF`)**:
  - Measures `CH1 / CH2` or `CH1 - CH2` using the low-thermal LEMO front-panel connector.
- **2-Wire & 4-Wire Resistance (`RES`, `FRES`)**: `1 Ω`, `10 Ω`, `100 Ω`, `1 kΩ`, `10 kΩ`, `100 kΩ`, `1 MΩ`
  - Supports **Offset-Compensated Ohms (`FRES:OCOMP ON`)** to reject thermal EMFs.
  - Supports **Low-Power 4W Ohms (`FRES:POW:LIM:STAT ON`)** (`1 Ω` to `100 kΩ`) to minimize self-heating.
  - Supports **Voltage-Limited / Dry-Circuit 4W Ohms (`FRES:VLIM:STAT ON`)** (`1 Ω` to `1 kΩ`) with selectable `20 mV`, `100 mV`, or `500 mV` open-circuit clamp.

## Thermal EMF Mitigation & Zero-Point Nulling (< 100 mV)
- Always use low-thermal copper-tellurium LEMO cabling and allow thermal stabilization before sub-100 mV measurements.
- **Zero-Point Nulling**: Apply a low-thermal copper short across the input, acquire the residual thermal EMF offset, and enable `CALC:FUNC NULL; CALC:STAT ON; CALC:NULL:OFFS <val>`.
- **Polarity Reversal**: When measuring with an external precision divider (e.g., Keithley Model 262 or DIY divider), measure both `+V` and `-V` polarities and compute:
  - `V_corrected = (+V - (-V)) / 2`
  - `V_thermal_emf = (+V + (-V)) / 2`

## Public Technical References
- HP / Agilent 34420A Reference & Manuals: https://xdevs.com/fix/hp34420a_u2/#manul
- Keithley Model 262 Precision Divider Reference: https://xdevs.com/fix/kei262/
- Keithley 2182 / 2182A Nanovoltmeter Reference: https://xdevs.com/fix/kei2182/#manual
- Keithley 182 Sensitive Digital Voltmeter Reference: https://xdevs.com/review/k182m/
