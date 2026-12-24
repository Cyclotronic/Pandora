# Datron / Wavetek Model 1271 — Operation Reference

## Overview
The **Datron / Wavetek Model 1271** is a 5½-to-8½-digit automated systems digital multimeter
designed for standards laboratory and ATE reference verification. It shares the Datron 1271/1281
IEEE-488.2 command set while offering high-speed 5½-digit system measurements alongside full
8½-digit DCV and resistance metrology.

## Measurement Functions & Options
- **DC Voltage (`DCV`)**: Standard; `100 mV`, `1 V`, `10 V`, `100 V`, `1000 V` (100% over-range except `1000 V`), up to 8½ digits (`RESL8`).
- **True-RMS AC Voltage (`ACV`, Option 10)**: `100 mV` to `1000 V`, `1 Hz`–`1 MHz`, `2 × 10^7 V·Hz` ceiling; High-Resolution 6½-digit mode (`RESL6`, `FAST_OFF`), selectable AC/DC coupling (`ACCP`/`DCCP`), and selectable analog bandwidth filters (`FILT100`, `FILT40`, `FILT10`, `FILT1`).
- **Resistance (`OHMS`, `TRUE_OHMS`, `LOI_OHMS`, `HV_OHMS`, Option 20)**: `10 Ω` to `1 GΩ` (2-wire / 4-wire), True-Ohms thermal EMF offset compensation (`10 Ω` to `10 kΩ`), Low-Current Ohms, and High-Voltage Ohms.
- **DC & AC Current (`DCI`, `ACI`, Options 20 & 30 + Option 10 for ACI)**: `100 µA`, `1 mA`, `10 mA`, `100 mA`, `1 A` (1 A fused).
- **Front / Rear Input Switching (Option 40)**: Remote relay selection between `INPUT FRONT`, `INPUT REAR`, and `INPUT OFF` (isolated).

## Input Protection Ceilings
- **DC Voltage HI–LO**: `±1000 V` DC.
- **AC Voltage HI–LO**: `1000 V rms` (`1414 V peak`), `2 × 10^7 V·Hz`.
- **Current Terminals**: `1 A` DC / RMS fused.
- **Safe Park State**: Fixed `1000 V` DCV (`DCV 1000,RESL6,FAST_OFF,FILT_OFF`).

## Reference Links
- Datron / Wavetek 1271 / 1281 technical reference: `https://xdevs.com/fix/d1281/`
