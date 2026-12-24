# Keithley Model 2001 (+ Model 1801 Preamp) — Service & Adjustment Reference

## BIPM / GUM Terminology
- **Calibration**: Verification and measurement of instrument error against a traceable standard without modifying internal constants.
- **Adjustment**: Modification of internal calibration constants or non-volatile EEPROM tables.

## Pre-Adjustment Safety Requirements
1. Always verify and adjust the host **Keithley 2001** mainframe before adjusting the **Model 1801 Nanovolt Preamp**.
2. Always back up existing non-volatile constants via `:CAL:PROT:DATA?` prior to any protected adjustment step.
3. Confirm B-series main firmware (`*IDN?` main firmware starts with `B`) and allow a 15-minute thermal warmup of the 1801 preamp at `23 °C ± 1 °C`.
4. Use a low-thermal short (e.g., Keithley 8610) for zero adjustment and a calibrated low-voltage divider / nanovolt reference for `20 µV`, `200 µV`, and `2 mV` gain points.

## Protected Adjustment Commands (WriteGate `CalibrationAdjustment` Required)
- `:CAL:PROT:SWIT?` — Check recessed front-panel CAL switch lock state (`1` = unlocked)
- `:CAL:PROT:DATE?` / `:CAL:PROT:NDUE?` — Query stored adjustment and due dates
- `:CAL:PROT:DATA?` — Read non-volatile adjustment constants (read-only backup)
- `:CAL:UNPR:ACC` — Unprotected AC self-adjustment
- `:CAL:PROT:PRE:ZERO` — Model 1801 low-thermal short zero adjustment
- `:CAL:PROT:PRE:V20U <v>` / `:V200U <v>` / `:V2M <v>` — Model 1801 full-scale gain adjustment steps
- `:CAL:PROT:SAVE` — Commit updated constants to non-volatile memory
- `:CAL:PROT:LOCK` — Lock out protected adjustment subsystem
