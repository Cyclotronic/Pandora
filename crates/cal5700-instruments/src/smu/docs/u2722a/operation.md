# Keysight / Agilent U2722A 3-Channel USB Modular SMU — Operation Reference

## Overview & Capabilities
- **Channels**: 3 independent four-quadrant SMU channels (`@1`, `@2`, `@3`) in a compact USB modular chassis — directly supports 3-terminal BJT, MOSFET, and JFET curve families with a single instrument.
- **Per-Channel Envelope**:
  - Voltage: `±20 V` (`R2V`, `R20V` ranges)
  - Current: `±120 mA` (`R1uA`, `R10uA`, `R100uA`, `R1mA`, `R10mA`, `R120mA`; `100 pA` resolution)
  - Power SOA: `2.4 W` per channel.
- **Sensing**: 2-Wire local or 4-Wire Kelvin remote sense per channel.
- **Integration**: `0.1` to `255` NPLC.
- **No High-Voltage Hazard**: Maximum output is `±20 V` (below SELV / 100 V HV threshold).

## Safety & Safe-State
- Always configure `SOUR:CURR:LIM` / `SOUR:VOLT:LIM` before `OUTP ON, (@<ch>)`.
- On Stop, Abort, or drop, Pandora sends `OUTP OFF, (@1:3)` to disable all 3 channels simultaneously.
