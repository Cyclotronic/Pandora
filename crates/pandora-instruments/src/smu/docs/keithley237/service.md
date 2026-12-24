# Keithley 237 High-Voltage SMU — Service & Diagnostics Reference

## Read-Only Health & Status Queries
- `U0X`: Model number and firmware revision (`237Axx`).
- `U1X`: Error status word (`ERS...` — checks Trigger Overrun, IDDC/IDDCO, **Interlock Open**, Illegal Range, Calibration/Standby flags).
- `U3X`: Machine status word (`MST...`).
- `U4X`: Active measurement parameters.
- `U5X`: Active compliance value (`ICP...` or `VCP...`).
- `U9X`: Warning status word (`WRS...`).

## Non-Destructive Self-Tests
- `J0X`: Restore factory power-up defaults (`F0,0`, `G1,0,0`, Standby).
- `J1X`: Internal memory self-test.
- `J2X`: Front-panel display test.

## Calibration & Safety Protection
- Calibration commands (`C<step>[,<value>]X`) are **blocked** by Pandora's `WriteGateMode::SmuCharacterization` transport gate to prevent accidental calibration constant corruption.
- Allow **1 hour warm-up** for rated 1-year accuracy (`18–28 °C`).
- Always verify triax cable insulation and test-fixture lid interlock closure before enabling `V1X` (`> 110 V` up to `1100 V`).
