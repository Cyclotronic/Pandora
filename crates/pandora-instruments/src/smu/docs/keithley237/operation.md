# Keithley 237 High-Voltage Source-Measure Unit — Operation Reference

## Overview & Capabilities
- **Channels**: 1 four-quadrant High-Voltage SMU channel with rear **3-lug Triax** Force HI, Sense HI, Driven Guard, and LO terminals.
- **Source / Measure Envelope**:
  - Voltage ranges: `±1.1000 V`, `±11.000 V`, `±110.00 V`, and **`±1100.0 V`** (Model 237 exclusive; requires `V1X` range enable).
  - Current ranges: `±1.0000 nA` (**`10 fA`** 5-digit resolution) through `±100.00 mA` across 9 decades.
  - **Two-Tier Power SOA (11 W max)**:
    - Up to `±110 V`: up to `±100 mA` compliance.
    - Above `±110 V` (`1100 V` range): strictly limited to `±10 mA` compliance.
- **Sensing & Driven Guard**:
  - **2-Wire Local (`O0X`)** vs **4-Wire Kelvin Remote (`O1X`)** correcting up to `2 V` lead drop per output lead (`≤ 1 kΩ` sense lead resistance).
  - **Driven Guard**: inner triax shield driven within `±2 mV` of Force HI (`±2 mA` max) to eliminate cable leakage and capacitance charging tails for sub-nA high-voltage insulation and semiconductor breakdown measurements.
- **Safety Interlock**:
  - Rear 3-pin miniature DIN **Interlock** (normally closed via test-fixture lid switch). Opening the interlock immediately forces the Keithley 237 into Standby (`N0X`).
  - Above `100 V`, Pandora enforces explicit software HV unlock in `WriteGateMode::SmuCharacterization` before allowing `V1X`, `B` > 100 V, `Q` > 100 V, or `L` > 100 V.

## Recommended VI-Tracer Wiring
- **2-Terminal HV Breakdown / Zener / Diode / Insulation**: Connect Force HI (triax center) to DUT HI, Force LO to DUT LO, and keep triax inner shield on Guard around the HI node inside an interlocked fixture.
- **3-Terminal Transistor HV Curves**: Pair the Keithley 237 (Drain/Collector HV sweep) with a second SMU channel (Gate/Base step) sharing a single star-point Emitter/Source LO reference.
- **4-Wire Kelvin**: Terminate Sense HI and Sense LO directly at the DUT leads; never leave Sense leads open when `O1X` is active.
