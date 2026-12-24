# Keithley 6517 / 6485 / 6487 / 487 — Service & Diagnostics

## Safety & Input Protection
- **HV Interlock**: Models `6517/A/B`, `6487`, and `487` enforce a hardware safety interlock when sourcing >40 V. Verify the rear-panel interlock plug is closed before launching HV sweeps.
- **Overload Recovery**: If `OVERFLOW` (`9.9E37`) is returned on a low-current range, verify `Zero Check` is OFF and enable auto-ranging or select a higher current range.
- **487 Legacy Notes**: The Keithley 487 uses pre-SCPI DDC syntax (`X`-terminated) and does not respond to `*IDN?`. Use `U0X` in the manual I/O console to verify bus communication.

## Emergency Safe-State Sequence
- **6517 Series**: `:OUTP OFF`, `:SOUR:VOLT 0`, `:SYST:ZCH ON`, `DCL`, `*RST`
- **6487**: `:SOUR:VOLT:STAT OFF`, `:SOUR:VOLT 0`, `:SYST:ZCH ON`, `DCL`, `*RST`
- **6485**: `:SYST:ZCH ON`, `DCL`, `*RST`
- **487**: `O0X`, `C1X`, `DCL`, `J0X`
