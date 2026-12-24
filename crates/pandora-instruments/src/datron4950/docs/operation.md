# Datron / Wavetek 4950 — Operation Reference

The Datron / Wavetek Model 4950 is a portable Multifunction Transfer Standard designed to transfer primary laboratory traceability (DCV, ACV, DCI, ACI, and Resistance) directly to multifunction calibrators such as the Datron 4708/4808 and Fluke 5700A/5720A/5730A.

## Measurement Functions & Ranges
- **DC Voltage (`DCV`)**: `100 mV`, `1 V`, `10 V`, `100 V`, `1000 V` (up to `±1000 V` DC; best 30-day transfer stability `2.1 ppm` on `10 V`).
- **AC Voltage (`ACV`)**: `1 mV`, `10 mV`, `100 mV`, `1 V`, `10 V`, `100 V`, `1000 V` (`10 Hz`–`1 MHz`, `1000 V rms` / `2×10^7 V·Hz` ceiling; best 30-day transfer stability `14 ppm`).
- **Resistance (`OHMS`, `TRUE_OHMS`, `LOI_OHMS`, `HV_OHMS`)**: `1 Ω`–`100 MΩ` in decade steps; 4-wire True-Ohms thermal EMF compensation up to `10 kΩ` (best 30-day transfer stability `4.1 ppm`).
- **DC & AC Current (`DCI`, `ACI`)**: `100 µA`–`1 A` internal shunts; extendable to `10 A` DC/AC (`10 Hz`–`20 kHz`) with the companion **Model 4953** external 10 A precision shunt.

## Input Routing & Guard
- Front and rear input terminals are selectable via `INPUT FRONT`, `INPUT REAR`, and `INPUT OFF`.
- Internal (`INT_GRD`) or external (`EXT_GRD`) guard may be selected per measurement.
- Always park on `1000 V` DCV (`DCV 1000,RESL6,FAST_OFF,FILT_OFF`) between runs or after faults.
