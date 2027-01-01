# Keithley 2602 Dual-Channel System SourceMeter — Communication Reference

## Interfaces & Addressing
- **GPIB (IEEE-488.2)** default primary address: `26` (`GPIB0::26::INSTR`); also supports LAN (`TCPIP0::192.0.2.26::INSTR`) and RS-232.
- **Dialect**: Keithley TSP (embedded Lua scripting engine).

## Core VI-Tracer TSP/Lua Commands
| Operation | TSP Command (`smua` / `smub`) |
| :--- | :--- |
| Reset Channel | `smua.reset()` / `smub.reset()` |
| Sense Mode | `smua.sense = smua.SENSE_REMOTE` (or `SENSE_LOCAL`) |
| Integration | `smua.measure.nplc = 1.0` |
| Force V / I-Limit | `smua.source.func = smua.OUTPUT_DCVOLTS`, `smua.source.limiti = 0.1`, `smua.source.levelv = 5.0` |
| Force I / V-Limit | `smua.source.func = smua.OUTPUT_DCAMPS`, `smua.source.limitv = 10.0`, `smua.source.leveli = 1e-3` |
| Output Enable | `smua.source.output = smua.OUTPUT_ON` |
| Simultaneous I/V | `print(smua.measure.iv())` -> returns `I <tab> V` |
| Compliance Query | `print(smua.source.compliance)` -> `true` / `false` |
| Emergency Off | `smua.source.output = smua.OUTPUT_OFF`, `smub.source.output = smub.OUTPUT_OFF` |
