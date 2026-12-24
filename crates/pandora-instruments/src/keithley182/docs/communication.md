# Keithley Model 182 / 182-M — IEEE-488.1 Communication Reference

The Model 182 uses Keithley's legacy IEEE-488.1 Device-Dependent Command (DDC) protocol
(not SCPI). Every command string is queued and executed when terminated with `X`.

## Common DDC Commands
- **Range**: `R0X` (Auto), `R1X` (3 mV), `R2X` (30 mV), `R3X` (300 mV), `R4X` (3 V), `R5X` (30 V).
- **Resolution**: `B0X` (5½ digits), `B1X` (6½ digits).
- **Integration Rate**: `S0X` (3 ms), `S1X` (1 PLC), `S2X` (100 ms low-noise).
- **Analog Filter**: `O0X` (Off), `O1X` (On).
- **Digital Filter**: `P0X` (Off), `P1X` (Fast), `P2X` (Medium), `P3X` (Slow).
- **Zero / REL Null**: `Z0X` (Off), `Z1X` (On — stores current reading as zero offset).
- **Trigger Mode**: `T0X` (Continuous on Talk), `T1X` (One-shot on Talk), `T4X` (One-shot on `X`).
- **Front-Panel VFD**: `A0X` (Normal display), `A1,'<text>'X` (Custom message, up to 16 chars).

## Status & Diagnostics Queries
- `U0X`: Machine status word (identifies Model 182).
- `U1X`: 12-bit error status word (`000000000000` = no errors).
- `U2X`: Firmware revision string.
- `U11X`: Stored adjustment constants readout.
- `U14X`: Stored calibration message string.
