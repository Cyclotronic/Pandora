# Keysight / Agilent U2722A — Communication Reference

## Interfaces & Addressing
- **USB 2.0 (USBTMC-USB488)** via Host VISA resource string, e.g. `USB0::0x0957::0x4118::MY00000001::0::INSTR`.
- **Dialect**: Standard SCPI with channel-list suffix `(@1)`, `(@2)`, `(@3)`, or `(@1:3)`.

## Core VI-Tracer SCPI Commands
| Operation | SCPI Command |
| :--- | :--- |
| Reset | `*RST` |
| Voltage Range | `SOUR:VOLT:RANG R20V, (@1)` (or `R2V`) |
| Current Compliance | `SOUR:CURR:LIM 0.12, (@1)` |
| Force Voltage | `SOUR:VOLT 5.0, (@1)` |
| Current Range & Force | `SOUR:CURR:RANG R120mA, (@2)`, `SOUR:VOLT:LIM 10.0, (@2)`, `SOUR:CURR 1e-3, (@2)` |
| Integration | `SENS:CURR:NPLC 1.0, (@1)` |
| Output Enable | `OUTP ON, (@1)` (or `(@1:3)`) |
| Measure Current / Voltage | `MEAS:CURR? (@1)` / `MEAS:VOLT? (@1)` |
| Emergency Off | `OUTP OFF, (@1:3)` |
| Error Queue | `SYST:ERR?` |
