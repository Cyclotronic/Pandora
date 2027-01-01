# Keithley Model 2001 — Communication & SCPI Reference

## Identification & Option Queries
- `*IDN?` -> `KEITHLEY INSTRUMENTS INC., MODEL 2001, <serial>, <main_fw>/<disp_fw>`
  - Pandora inspects `<main_fw>` for leading `'B'` to unlock Model 1801 Nanovolt Preamp controls.
- `*OPT?` -> `<memory_opt>, <slot_opt>` (e.g., `MEM2, 1801` or `MEM1, 0`)
- `:SYST:FRSW?` -> `1` (Front terminals) or `0` (Rear terminals)
- `:SYST:LFR?` -> `50`, `60`, or `400` Hz
- `:SYST:ERR?` -> FIFO error queue (`0,"No error"` when clear)

## Measurement & Preamp Commands
- `:INIT:CONT OFF; :ABOR` — required before changing `:SYST:AZER:TYPE` or `:SYST:AZER:STAT`
- `:SENS:FUNC 'VOLT:DC'` (or `'VOLT:AC'`, `'RES'`, `'FRES'`, `'CURR:DC'`, `'CURR:AC'`)
- `:SENS:<func>:RANG:AUTO OFF; :SENS:<func>:RANG <val>`
- `:SENS:<func>:NPLC <0.01..10.0>`
- `:SENS:<func>:DIG <4..8>`
- `:SENS:<RES|FRES>:OCOM ON|OFF` (up to `20 kΩ`)
- `:SENS:VOLT:DC:PRE:STAT ON|OFF` & `:SENS:VOLT:DC:PRE:FILT SLOW|MED|FAST` (Model 1801, B-firmware only)
- `:FORM:ELEM READ` followed by `:READ?` (overflow returns `+9.9E37`)
- `:DISP:WIND1:TEXT:DATA '<up to 20 chars>'; :DISP:WIND1:TEXT:STAT ON`
