# Keithley 2635A Low-Current System SourceMeter — Communication Reference

## Interfaces & Addressing
- **GPIB (IEEE-488.2)** default primary address: `26` (`GPIB0::26::INSTR`); also supports LAN (`TCPIP0::192.0.2.27::INSTR`) and RS-232.
- **Dialect**: Keithley TSP (Lua).

## Core VI-Tracer TSP/Lua Commands
| Operation | TSP Command |
| :--- | :--- |
| Reset | `smua.reset()` |
| Sense Mode | `smua.sense = smua.SENSE_REMOTE` (4W Triax Kelvin) or `SENSE_LOCAL` |
| Low-Current Autorange | `smua.measure.autorangei = smua.AUTORANGE_ON`, `smua.measure.lowrangei = 1e-9` |
| Integration | `smua.measure.nplc = 1.0` (increase to `5..10` NPLC for sub-pA floor) |
| Force V / I-Limit | `smua.source.func = smua.OUTPUT_DCVOLTS`, `smua.source.limiti = 1e-3`, `smua.source.levelv = 10.0` |
| Output Enable | `smua.source.output = smua.OUTPUT_ON` |
| Simultaneous I/V | `print(smua.measure.iv())` -> `I <tab> V` |
| Interlock Query | `print(smua.source.highc)` / `print(status.measurement.instrument.smua.condition)` |
| Emergency Off | `smua.source.output = smua.OUTPUT_OFF` |
