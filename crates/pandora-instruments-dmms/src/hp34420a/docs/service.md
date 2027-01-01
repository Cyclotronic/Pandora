# HP / Agilent / Keysight 34420A — Service & BIPM/GUM Adjustment Reference

## BIPM / GUM Metrology Terminology
In accordance with BIPM VIM and GUM standards:
- **Calibration** refers strictly to performance verification and measurement comparison against reference standards (read-only on the UUT).
- **Adjustment** refers to any procedure that modifies internal instrument constants, zero/gain tables, or non-volatile calibration RAM.

## Adjustment Security & Write-Gate Policy
All HP/Agilent 34420A adjustment commands are strictly blocked in `ReadOnly` mode and require
explicit `WriteGateMode::ArmedForSession` authorization plus security unlock:
- Query security lock state: `CAL:SEC:STAT?` (`1` = secured/locked, `0` = unsecured/unlocked)
- Query adjustment counter: `CAL:COUN?`
- Query / update adjustment message string: `CAL:STR?` / `CAL:STR "<date/lab>"`
- Unlock adjustment security: `CAL:SEC:STAT OFF,<security_code>` (factory default: `HP034420`)
- Re-lock adjustment security: `CAL:SEC:STAT ON,<security_code>`

## Standard & Low-Level Adjustment Steps
1. **Standard Zero & Gain Adjustment**:
   - Apply low-thermal copper short (`0 V` / `0 Ω` 4-wire short) on `FRON1`, configure target range, issue `CAL:OUTP ZERO` (where applicable), `CAL:VAL 0`, and query `CAL?` (`+0` = pass).
   - Apply traceable positive full-scale reference (`100 mV`, `1 V`, `10 V`, `100 V` on CH1; `10 mV`..`10 V` on CH2; `1 Ω`..`1 MΩ` for 4W Ohms), issue `CAL:OUTP GAIN`, `CAL:VAL <exact_value>`, and query `CAL?`.
2. **Low-Level Pre-Adjustment (PCAL / Front-End Zero & Gain)**:
   - Intended for full front-end re-characterization after hardware repair. Always back up pre-adjustment verification data and record `CAL:COUN?` before unlocking.
   - Always re-lock security (`CAL:SEC:STAT ON,<code>`) and park the meter on `CH1 100 V DCV` upon completion.

## External Reference Links
- HP / Agilent 34420A Service & Manual Notes: https://xdevs.com/fix/hp34420a_u2/#manul
- Keithley Model 262 Precision Divider Reference: https://xdevs.com/fix/kei262/
