# Keithley Model 2182 / 2182A — Service & Adjustment (BIPM / GUM)

## Terminology
Following BIPM VIM / GUM conventions:
- **Calibration** denotes read-only verification and measurement against a reference standard.
- **Adjustment** denotes modifying internal non-volatile zero/gain constants (`:CAL:PROT:...`). All adjustment commands are strictly gated behind `WriteGateMode::CalibrationUnlocked`.

## Mandatory Pre-Adjustment Backup
Before unlocking adjustment, always archive the existing non-volatile constants via `:CAL:PROT:DATA?` and verify status via `:CAL:PROT:SWIT?`, `:CAL:PROT:COUNT?`, `:CAL:PROT:DATE?`, and `:CAL:PROT:NDUE?`.

## Standard Comprehensive DC Adjustment
1. Unlock with `:CAL:PROT:CODE '<security_code>'` and `:CAL:PROT:INIT`.
2. `:CAL:PROT:DC:STEP1` — Low-thermal copper short across CH1 & CH2 (4 min soak).
3. `:CAL:PROT:DC:STEP2` — Open / capped shielded input (1 min settle).
4. `:CAL:PROT:DC:STEP3 <+10 V>` — Precision `+10 V` DC reference.
5. `:CAL:PROT:DC:STEP4 <-10 V>` — Precision `-10 V` DC reference.
6. Set `:CAL:PROT:DATE YYYY,MM,DD`, `:CAL:PROT:NDUE YYYY,MM,DD`, commit with `:CAL:PROT:SAVE`, and lock with `:CAL:PROT:LOCK`.

## Low-Level PCAL Adjustment
Power on the instrument while holding the front-panel `STEP` key per the calibration manual, unlock protected adjustment, and run `:CAL:PROT:PCAL:STEP0 <+10 V>`, `:CAL:PROT:PCAL:STEP1 0`, and `:CAL:PROT:PCAL:STEP2 <+1 V>`, followed by Standard DC Steps 1–4, dates, `:CAL:PROT:SAVE`, and `:CAL:PROT:LOCK`.
