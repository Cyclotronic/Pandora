# Keithley 6430 — Communication & SCPI Reference

## Transport & Addressing
- **Interface**: IEEE-488.2 GPIB (default PAD `24`), RS-232.
- **Dialect**: Standard Keithley 2400/6430 SCPI.
- **Identification**: `*IDN?`

## Key SCPI Commands
```scpi
*RST
:SYST:RSEN ON                  ; Enable 4-wire Kelvin remote sense
:SOUR:FUNC VOLT                ; Force Voltage
:SOUR:VOLT:MODE FIXED
:SOUR:VOLT:LEV 1.000000
:SENS:FUNC "CURR"              ; Measure Current
:SENS:CURR:PROT 1.0E-3         ; Compliance limit 1 mA
:SENS:CURR:NPLC 1.0            ; Integration time
:OUTP ON                       ; Enable output
:READ?                         ; Trigger & read V,I,R,T,STAT
:OUTP OFF                      ; Disable output
```

## PreAmp & Guard Queries
- `:SENS:CURR:RANG:AUTO ON` — Auto-range down to 1 pA when Remote PreAmp is attached.
- `:SYST:GUAR OHMS` / `:SYST:GUAR CABL` — Select cable guard vs ohms guard mode.
- `:OUTP:SMOD GUAR` — Output-off guard state for high-impedance DUTs.
- `:SYST:ERR?` — Read SCPI error queue (`0,"No error"` when clean).
