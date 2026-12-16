# Keithley Electrometers & Picoammeters (6517 / 6485 / 6487 / 487) — Operation Guide

## Supported Models
| Model | Built-in V-Source | Current Range / Resolution | Protocol | HV Interlock |
|---|---:|---:|---|---|
| **Keithley 6517 / 6517A / 6517B** | ±1000 V (10 mA @ 100 V, 1 mA @ 1 kV) | 20 pA – 20 mA (10 aA res) | SCPI | Yes (>40 V) |
| **Keithley 6485** | None (Measure-Only Picoammeter) | 2 nA – 20 mA (10 fA res) | SCPI | N/A |
| **Keithley 6487** | ±505 V (25 mA @ 50 V, 2.5 mA @ 500 V) | 2 nA – 20 mA (10 fA res) | SCPI | Yes (>40 V) |
| **Keithley 487** | ±505 V (25 mA @ 50 V, 2.5 mA @ 500 V) | 2 nA – 2 mA (10 fA res) | IEEE-488.1 DDC | Yes (>40 V) |

## Zero Check & Zero Correct Workflow
- Always enable **Zero Check** (`:SYST:ZCH ON` / `C1X`) before connecting or disconnecting DUT leads to protect the sensitive electrometer input amplifier.
- Acquire **Zero Correct** while Zero Check is ON, then disable Zero Check (`:SYST:ZCH OFF` / `C0X`) before taking measurements.
- For **6517B** high-resistance measurements (>10¹² Ω), use a shielded triax test fixture (e.g., 8009 resistivity chamber) and close the safety interlock before enabling >40 V.
- For **6485** (measure-only), pair with an external voltage source or use zero-bias leakage monitoring.
