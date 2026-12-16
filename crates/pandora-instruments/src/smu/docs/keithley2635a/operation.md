# Keithley 2635A Low-Current System SourceMeter — Operation Reference

## Overview & Capabilities
- **Channels**: 1 ultra-low-current four-quadrant SMU channel (`smua`) with rear **Triax** Force HI, Sense HI, Force LO, Sense LO, and driven inner **Guard** shield.
- **Source/Measure Envelope**:
  - Voltage: `±202 V`
  - Current: `±1.515 A` DC (`10 A` pulsed at `≤ 5 V`)
  - Low-Current Resolution: **`1 fA`** (100 pA range) — ideal for MOSFET subthreshold leakage, reverse diode leakage, and high-resistance insulation characterization.
  - Power SOA: `30.3 W` continuous.
- **Mandatory Hardware Safety Interlock**:
  - Rear-panel Safety Interlock (pin 24 -> +5 V through test-fixture lid switch) **must be closed** to enable outputs above `±40 V` (the `200 V` source range).
  - Above `100 V`, Pandora also enforces explicit software HV unlock in the transport safety gate.

## Guarded Low-Current Practice
- Use triax cables with the inner shield connected to driven `GUARD` and outer shield to `LO` / chassis earth to eliminate cable leakage and settling tail currents below `1 nA`.
