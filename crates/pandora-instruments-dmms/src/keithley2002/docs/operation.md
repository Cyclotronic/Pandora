# Keithley Model 2002 8½-Digit Multimeter Operation Reference

Operator and range reference for the Keithley Model 2002 High Performance 8½-Digit Digital Multimeter, based on the Model 2002 User's Manual (`2002-900-01`) and Specifications (`SPEC-2002` Rev. I).

---

## 1. Measurement Functions & Ranges

| Function | SCPI Name | Ranges | Resolution (Max) | Notes |
| :--- | :--- | :--- | :--- | :--- |
| DC Voltage | `'VOLT:DC'` | `200 mV`, `2 V`, `20 V`, `200 V`, `1000 V` | 8½ digits (`1 nV` on `200 mV`) | `>100 GΩ` input Z on `200 mV..20 V`; `10 MΩ ±1%` on `200 V` / `1000 V`. |
| AC Voltage | `'VOLT:AC'` | `200 mV`, `2 V`, `20 V`, `200 V`, `750 V` | 6½ digits (RMS / Avg / Peak / LFRMS) | `1 MΩ ±2%` shunted by `<100 pF`; `750 V rms` / `1100 V peak` / `2×10^7 V·Hz`. |
| DC Current | `'CURR:DC'` | `200 µA`, `2 mA`, `20 mA`, `200 mA`, `2 A` | 7½ digits | `2 A / 250 V` front and rear accessible fuses. |
| AC Current | `'CURR:AC'` | `200 µA`, `2 mA`, `20 mA`, `200 mA`, `2 A` | 6½ digits | True RMS / average; `2 A / 250 V` fused. |
| 2-Wire Ohms | `'RES'` | `20 Ω`, `200 Ω`, `2 kΩ`, `20 kΩ`, `200 kΩ`, `2 MΩ`, `20 MΩ`, `200 MΩ`, `1 GΩ` | 8½ digits | Offset-compensated ohms (`OCOM`) supported up to `200 kΩ`. |
| 4-Wire Ohms | `'FRES'` | `20 Ω`, `200 Ω`, `2 kΩ`, `20 kΩ`, `200 kΩ`, `2 MΩ` | 8½ digits | Kelvin 4-wire sensing; `OCOM` supported up to `200 kΩ`. |
| Frequency | `'FREQ'` | `1 Hz` to `15 MHz` (ACV input) | 5 digits | Autoranging; AC-coupled. |
| Temperature | `'TEMP'` | RTD (`PT100`, `D100`, `F100`, `PT3916`, `SPRTD`, `USER`) & Thermocouple (`J,K,T,E,R,S,B,N`) | `0.001 °C` (RTD) | Supports 4-wire SPRTD ITS-90 subranges and Model 1801 differential TC. |

Autoranging thresholds: autoranges up at `105%` of nominal range and down at `10%` of range.

---

## 2. Maximum Input Limits & Safety Boundaries

| Terminals | Rated Maximum Input | Overload Recovery |
| :--- | :--- | :--- |
| `HI` to `LO` | `±1100 V` peak (`750 V rms` ACV, `2×10^7 V·Hz` above `20 V`) | `< 900 ms` |
| `HI Sense` to `LO` | `±350 V` peak (`250 V rms`) | `< 900 ms` |
| `LO Sense` to `LO` | `±150 V` peak (`100 V rms`) | `< 900 ms` |
| `I Input` to `LO` | `2 A`, `±250 V` (fused) | Fuse-protected |
| `HI` to Earth | `±1600 V` | `< 900 ms` |
| `LO` to Earth | `±500 V` | — |

---

## 3. Speed, Resolution, Autozero & Filtering

- **Integration Period (`NPLC`)**: `0.01` to `50` power line cycles (`DEFault` = `1`). Enhanced metrology accuracy specifications apply at `4..10 PLC` with `SYNChronous` autozero and a 10-reading repeat digital filter (`DFILT 10`).
- **Resolution (`DIGits`)**: `4` (3½ digits) through `9` (8½ digits).
- **Autozero**: `NORMal` or `SYNChronous`. Synchronous autozero performs reference/zero cycles synchronously with each measurement for lowest thermal drift.
- **Line Synchronization (`LSYNc`)**: Starts integration at the positive-going zero crossing of the power line (`50`, `60`, or `400 Hz`, auto-detected at power-up).
- **Digital Filter (`AVERage`)**: `MOVing` or `REPeat`, `1..100` readings.
- **Front / Rear Terminals**: Selected via the front-panel `INPUTS` switch; queryable remotely via `:SYSTem:FRSWitch?` (`1` = Front, `0` = Rear).

---

## 4. Hardware Options

| Option | `*OPT?` Field | Capabilities |
| :--- | :--- | :--- |
| Standard Memory | `0` (field 1) | `8 kB` volatile buffer, `1` non-volatile setup (`*SAV 0`). |
| `2002/MEM1` | `MEM1` (field 1) | `32 kB` non-volatile buffer, `5` non-volatile setups (`*SAV 0..4`). |
| `2002/MEM2` | `MEM2` (field 1) | `128 kB` non-volatile buffer, `10` non-volatile setups (`*SAV 0..9`). |
| `2001-SCAN` | `2001-SCAN` (field 2) | 10-channel internal multiplexer scanner card (`:ROUTe:CLOSe (@1..10)`). |
| `2001-TCSCAN` | `2001-TCSCAN` (field 2) | 9-channel thermocouple scanner card with cold-junction reference. |
| `Model 1801` | External preamp | Nanovolt preamp supporting low-level DCV and differential thermocouple (`DTCouple`) modes. |
