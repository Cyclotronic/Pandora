# Keithley Model 2002 IEEE-488.2 / SCPI Command Reference

Remote programming reference for the Keithley Model 2002 Multimeter (`IEEE-488.2`, `SCPI-1991.0`, default GPIB primary address `16`), verified against the Model 2002 User's Manual (`2002-900-01` Section 3).

---

## 1. Bus Syntax & Common Commands

- Interface capabilities: `SH1, AH1, T5, TE0, L4, LE0, SR1, RL1, PP0, DC1, DT1, C0, E1`.
- Multiple commands may be chained with `;`. Root-level commands begin with `:`.
- Overflow readings return `+9.9E37` in ASCII format.
- Error queue: 10-entry FIFO (`:SYSTem:ERRor?`). Returns `0,"No error"` when empty and `350,"Queue Overflow"` if full. Negative codes are SCPI standard errors; positive codes are Keithley-specific errors.

| Command | Response / Parameters | Notes |
| :--- | :--- | :--- |
| `*IDN?` | `KEITHLEY INSTRUMENTS INC., MODEL 2002, <serial>, <main>/<disp>` | 4 comma-separated fields. |
| `*OPT?` | `<mem_opt>, <scanner_opt>` | e.g. `0, 0`, `MEM1, 0`, `MEM2, 2001-SCAN`. |
| `*RST` | None | Resets to SCPI defaults (idle trigger model, DCV). |
| `*CLS` | None | Clears status registers and error queue. |
| `*OPC` / `*OPC?` | `1` | Synchronizes overlapped `:INIT`, `:INIT:CONT ON`, and `*TRG`. |
| `*TST?` | `0` (pass) or non-zero (fail) | Runs internal built-in self-test. |
| `*SAV <n>` / `*RCL <n>` | `n = 0` (STD), `0..4` (MEM1), `0..9` (MEM2) | Stores/recalls non-volatile instrument setup. |

---

## 2. Sense, Format, Trigger & Display Subsystems

| Command | Parameters | Notes |
| :--- | :--- | :--- |
| `:SENS:FUNC '<name>'` | `'VOLT:DC'`, `'VOLT:AC'`, `'CURR:DC'`, `'CURR:AC'`, `'RES'`, `'FRES'`, `'FREQ'`, `'TEMP'` | Each function retains its own range, NPLC, digits, filter, and REL settings. |
| `:SENS:<fn>:RANG <n>` | `<range>` or `:RANG:AUTO ON\|OFF` | Manual fixed range or autorange. |
| `:SENS:<fn>:NPLC <n>` | `0.01` to `50` (`DEF` = `1`) | Integration period in power line cycles; coupled with `:APERture`. |
| `:SENS:<fn>:DIG <n>` | `4` (3½) to `9` (8½) | Display/transfer resolution. |
| `:SENS:<fn>:AVER:TCON <t>` | `MOV` \| `REP` | Digital filter mode; `:AVER:COUN 1..100`, `:AVER:STAT ON\|OFF`. |
| `:SENS:<RES\|FRES>:OCOM <b>` | `ON` \| `OFF` | Offset-compensated ohms (up to `200 kΩ`). |
| `:SENS:DATA:LAT?` / `:FRES?` | ASCII reading | Reads latest or next fresh reading. |
| `:READ?` | ASCII reading | Equivalent to `:ABOR; :INIT; :FETC?` when continuous initiation is off. |
| `:FORM:ELEM <list>` | `READ`, `UNIT`, `RNUM`, `TST`, `CHAN`, `LIM` | Selects ASCII output fields (use `READ` for clean numeric parsing). |
| `:INIT:CONT <b>` / `:ABOR` | `ON` \| `OFF` | Controls continuous initiation and returns trigger model to idle. |
| `:TRIG:SOUR <src>` | `IMM`, `EXT`, `TIM`, `MAN`, `BUS`, `TLIN` | Trigger layer control source. |
| `:DISP:ENAB <b>` | `ON` \| `OFF` | Enables/disables front-panel VFD display (blanking improves burst rate). |
| `:DISP:WIND<1\|2>:TEXT:DATA '<s>'` | Window 1: 20 chars; Window 2: 32 chars | Activate with `:DISP:WIND<1\|2>:TEXT:STAT ON`. |

---

## 3. System, Route & Trace Subsystems

| Command | Parameters / Response | Notes |
| :--- | :--- | :--- |
| `:SYST:PRES` | None | Restores front-panel-optimized preset defaults. |
| `:SYST:FRSW?` | `1` (Front) or `0` (Rear) | Queries physical FRONT/REAR `INPUTS` switch position. |
| `:SYST:LFR?` | `50`, `60`, or `400` | Queries auto-detected line frequency (Hz). |
| `:SYST:VERS?` | `1991.0` | Queries SCPI version. |
| `:SYST:AZER:TYPE <t>` | `NORM` \| `SYNC` | **Requires idle state (`:INIT:CONT OFF; :ABOR`)** before changing. |
| `:SYST:AZER:STAT <b>` | `ON` \| `OFF` | **Requires idle state (`:INIT:CONT OFF; :ABOR`)** before changing. |
| `:SYST:LSYN:STAT <b>` | `ON` \| `OFF` | Line-cycle synchronization. |
| `:SYST:AMET <m>` | `NORM`, `BURS`, `ASTR`, `SSTR` | Acquisition mode; `ASTR`/`SSTR` stream modes require `DCL`/`SDC` to exit. |
| `:ROUT:CLOS (@<ch>)` | `1..10` (`2001-SCAN`) / `1..9` (`2001-TCSCAN`) | Closes internal scanner channel. |
| `:ROUT:OPEN:ALL` | None | Opens all internal scanner channels. |
| `:TRAC:CLE` / `:TRAC:POIN <n>` / `:TRAC:DATA?` | Buffer points & readout | Controls internal reading buffer (8 kB / 32 kB / 128 kB depending on memory option). |

---

## 4. HP 3458A Emulation Mode Note

The Keithley 2002 includes an optional HP 3458A language emulation mode (`2002-900-01` Appendix H). This `keithley2002` driver targets native **SCPI-1991.0** language mode exclusively so all Model 2002 capabilities (`*OPT?`, `:SYST:FRSW?`, `:CAL:PROT:*`, scanner routing, and 8½-digit SCPI controls) remain directly accessible.
