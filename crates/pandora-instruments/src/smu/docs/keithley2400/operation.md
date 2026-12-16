# Keithley 2400 SourceMeter — Operation Reference

## Overview & Capabilities
- **Channels**: 1 four-quadrant SourceMeter channel (Front/Rear selectable banana jacks + Guard).
- **Source/Measure Envelope**:
  - Voltage: `±210 V` (ranges: `200 mV`, `2 V`, `20 V`, `200 V`)
  - Current: `±1.05 A` (ranges: `1 µA` to `1 A`; `10 pA` resolution)
  - Power SOA: `22 W` continuous (`±21 V @ ±1.05 A` or `±210 V @ ±105 mA`).
- **Sensing**: 2-Wire local (`:SYST:RSEN OFF`) or 4-Wire Kelvin remote (`:SYST:RSEN ON`).
- **Guard**: Driven unity-gain guard terminal (`GUARD`) reduces cable/fixture leakage for high-impedance devices.
- **Integration**: `0.01` to `10` NPLC (`0.167 ms` to `166.7 ms` at 60 Hz).

## Safety & Compliance
- Always program compliance (`:SENS:CURR:PROT` when forcing V; `:SENS:VOLT:PROT` when forcing I) **before** enabling `:OUTP ON`.
- Above `100 V`, Pandora enforces explicit high-voltage operator unlock before transmitting any `:SOUR:VOLT` command.
- On Stop, Abort, or drop, Pandora unconditionally sends `:ABOR` and `:OUTP OFF`.
- Return to front-panel local control via IEEE-488 `GTL` (marks hardware state `LOCAL CONTROL (STATE UNKNOWN)` until re-polled).
