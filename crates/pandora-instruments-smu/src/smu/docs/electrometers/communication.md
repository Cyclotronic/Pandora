# Keithley 6517 / 6485 / 6487 / 487 — Communication Reference

## SCPI Models (6517 / 6517A / 6517B / 6485 / 6487)
- **Default GPIB PAD**: `27` (6517 series) or `14` (6485 / 6487).
- **Identification**: `*IDN?`

```scpi
; Keithley 6517A/B example
*RST
:SYST:ZCH OFF
:SENS:FUNC 'CURR'
:SENS:CURR:NPLC 1.0
:SOUR:VOLT 10.0
:SOUR:VOLT:MCON ON             ; Connect V-source LO to meter common
:OUTP ON
:READ?
:OUTP OFF
```

```scpi
; Keithley 6487 example
*RST
:SYST:ZCH OFF
:SENS:CURR:NPLC 1.0
:SOUR:VOLT:RANG 50
:SOUR:VOLT:ILIM 2.5E-3
:SOUR:VOLT 10.0
:SOUR:VOLT:STAT ON
:READ?
:SOUR:VOLT:STAT OFF
```

## Legacy IEEE-488.1 DDC Model (Keithley 487)
- **Default GPIB PAD**: `22`.
- **Identification / Status**: `U0X`
- **Zero Check OFF**: `C0X` (`C1X` = Zero Check ON)
- **Voltage Source Setup**: `V<volts>,0,1X` (level, autorange, current limit)
- **Operate / Standby**: `O1X` (Output ON), `O0X` (Output OFF)
- **Reading Format**: `G1X` (reading without prefix)
- **Reset**: `L0X` / `J0X`
