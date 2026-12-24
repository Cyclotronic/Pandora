# Datron / Wavetek 1281 8½-Digit Standards Lab DMM Operation Reference

Operator and range reference for the Datron / Wavetek Model 1281 8½-Digit High-Performance Digital Multimeter.

---

## 1. Measurement Functions & Ranges

| Function | Command | Ranges | Max Resolution | Notes |
| :--- | :--- | :--- | :--- | :--- |
| DC Voltage | `DCV` | `100 mV`, `1 V`, `10 V`, `100 V`, `1000 V` | 8½ digits (`RESL8`) | 100% over-range on `100 mV..100 V`. |
| AC Voltage (Opt 10) | `ACV` | `100 mV`, `1 V`, `10 V`, `100 V`, `1000 V` | 6½ digits (`RESL6`, High-Res) | True-RMS; `ACCP`/`DCCP`; `FILT100`/`FILT40`/`FILT10`/`FILT1`; `2×10^7 V·Hz`. |
| Resistance (Opt 20) | `OHMS` | `10 Ω` .. `1 GΩ` | 8½ digits (`RESL8`) | `TWO_WR` or `FOUR_WR` Kelvin sensing. |
| True-Ohms (Opt 20) | `TRUE_OHMS` | `10 Ω`, `100 Ω`, `1 kΩ`, `10 kΩ` | 8½ digits (`RESL8`) | Thermal-EMF offset-compensated resistance. |
| DC Current (Opt 20+30) | `DCI` | `100 µA`, `1 mA`, `10 mA`, `100 mA`, `1 A` | 7½ digits (`RESL7`) | `1 A` fused input. |
| AC Current (Opt 10+20+30) | `ACI` | `100 µA`, `1 mA`, `10 mA`, `100 mA`, `1 A` | 6½ digits (`RESL6`) | True-RMS; `1 A` fused input. |

---

## 2. Advanced Features: High-Res ACV & Rear/Ratio Switching

- **High-Resolution ACV**: Disables fast mode (`FAST_OFF`) and selects 6½-digit integration (`RESL6`) with selectable AC/DC coupling (`ACCP` / `DCCP`) and analog low-pass filter bandwidth (`FILT100`, `FILT40`, `FILT10`, `FILT1`).
- **Front / Rear & Dual-Channel Ratio (`INPUT`)**:
  - `INPUT FRONT`: Front panel binding posts.
  - `INPUT CH_A` / `INPUT CH_B`: Rear Channel A or Rear Channel B.
  - `INPUT DIV_B`: Dual-channel ratio `A / B`.
  - `INPUT SUB_B`: Dual-channel difference `A - B`.
  - `INPUT DEVTN`: Normalized deviation `(A - B) / B`.
  - `INPUT OFF`: Isolates all input relays.
- **Guard**: `INT_GRD` (Internal Guard) or `EXT_GRD` (External Guard).
