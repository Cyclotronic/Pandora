# HP / Agilent / Keysight 34420A — Communication & SCPI Reference

## Identification & Bus Setup
- Standard IEEE-488.2 / SCPI-1994.0 command set over GPIB (IEEE-488) or RS-232.
- `*IDN?` returns `HEWLETT-PACKARD,34420A,<serial>,<rev>` (or `AGILENT TECHNOLOGIES,34420A,...` / `KEYSIGHT TECHNOLOGIES,34420A,...`).
- Overflow sentinel is `±9.9E37` (detected and reported as an overload error).

## Core SCPI Command Reference
- **Channel & Function Configuration**:
  - `CONF:VOLT:DC <range>,MIN,(@FRON1)` — Channel 1 DCV (`1e-3`..`100`)
  - `CONF:VOLT:DC <range>,MIN,(@FRON2)` — Channel 2 DCV (`10e-3`..`10`)
  - `CONF:VOLT:DC:RAT <range>,MIN` — Channel 1 / Channel 2 Ratio
  - `CONF:VOLT:DC:DIFF <range>,MIN` — Channel 1 - Channel 2 Difference
  - `CONF:RES <range>,MIN` / `CONF:FRES <range>,MIN` — 2-Wire / 4-Wire Resistance
  - `ROUT:TERM FRON1|FRON2` — Active input channel routing
- **Integration, Filter & Autozero**:
  - `SENS:VOLT:DC:NPLC {0.02|0.2|1|2|10|20|100|200}` (and `SENS:RES:NPLC`, `SENS:FRES:NPLC`)
  - `SENS:ZERO:AUTO {ON|OFF|ONCE}`
  - `INP:FILT:STAT {ON|OFF}`
  - `INP:FILT:TYPE {ANAL|DIG|BOTH}`
  - `INP:FILT:DIG:RESP {SLOW|MED|FAST}`
- **Resistance Special Modes**:
  - `SENS:FRES:OCOMP {ON|OFF}` — Offset-Compensated 4W Ohms
  - `SENS:FRES:POW:LIM:STAT {ON|OFF}` — Low-Power 4W Ohms
  - `SENS:FRES:VLIM:STAT {ON|OFF}` and `SENS:FRES:VLIM:VAL {0.02|0.1|0.5}` — Voltage-Limited Dry-Circuit Ohms
- **Zero-Point Nulling**:
  - `CALC:FUNC NULL`
  - `CALC:NULL:OFFS <offset_si>` / `CALC:NULL:OFFS?`
  - `CALC:STAT {ON|OFF}`
- **Display & Diagnostics**:
  - `DISP {ON|OFF}`, `DISP:TEXT "<text>"` (up to 12 chars), `DISP:TEXT:CLE`
  - `SYST:ERR?`, `*TST?`, `SYST:VERS?`
