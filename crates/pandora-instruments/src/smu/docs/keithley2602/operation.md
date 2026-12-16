# Keithley 2602 Dual-Channel System SourceMeter — Operation Reference

## Overview & Capabilities
- **Channels**: 2 independent four-quadrant SMU channels (`smua`, `smub`) ideal for 3-terminal transistor characterization (e.g. `smua` Collector/Drain sweep + `smub` Base/Gate step) in a single instrument.
- **Per-Channel Envelope**:
  - Voltage: `±40.4 V`
  - Current: `±3.03 A` DC (up to `10 A` pulsed at `≤ 5 V`)
  - Power SOA: `40.4 W` per channel (`100 fA` current resolution).
- **Sensing**: 2-Wire local (`smua.SENSE_LOCAL`) or 4-Wire Kelvin remote (`smua.SENSE_REMOTE`), plus Guard terminal.
- **Integration**: `0.001` to `25` NPLC.
- **Digital I/O**: Rear DB-25 `digio` includes an Output Enable (`OE`) line for test-fixture lid interlocks (note: `OE` is a fixture enable, not a high-voltage safety interlock).

## Safety & Safe-State
- Always configure `limiti` / `limitv` before `smu*.source.output = smu*.OUTPUT_ON`.
- On Stop, Abort, or drop, Pandora immediately turns OFF both `smua` and `smub`.
